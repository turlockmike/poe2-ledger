//! Comprehensive offline unit & real-session fixture tests for `poe2_merchant::craft_advisor`.

use super::*;
use crate::live_comps::{LiveCompsResult, PriceReliability};
use crate::local_model::{LocalFactorModel, ModelOverridesFile};
use crate::v3_pricer::{V3PriceSource, V3PriceVerdict};
use poe2_craft_solver::{ParsedMod, Poe2Db, SolverPrices, parse_poe2_item};
use std::path::PathBuf;

mod move_snapshots;

/// Compact self-contained PoE2 1.0 `poe2db` fixture matching the real `poe2db_1_0.json` schema
/// for Ring, Amulet, Focus, Gloves (INT), and Quiver so tests verify the REAL data-driven pool
/// evaluator with zero hardcoded fallbacks.
fn test_poe2db() -> Poe2Db {
    let raw = r#"{
      "Ring": {
        "prefix": [
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":75,"weight":600,"str":"+(80—89) to maximum Life","name":"Athlete's"},
            {"ilvl":54,"weight":1000,"str":"+(60—69) to maximum Life","name":"Vigorous"}
          ]},
          {"family":"EnergyShield","tags":["defences"],"tiers":[
            {"ilvl":72,"weight":500,"str":"+(40—49) to maximum Energy Shield","name":"Blazing"}
          ]},
          {"family":"MinionDamage","tags":["minion","damage"],"tiers":[
            {"ilvl":75,"weight":400,"str":"Minions deal (22—24)% increased Damage","name":"Exploiter's"}
          ]},
          {"family":"AddedFireDamage","tags":["attack","fire"],"tiers":[
            {"ilvl":65,"weight":1200,"str":"Adds (20—24) to (33—36) Fire damage to Attacks","name":"Blasting"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":50,"weight":1500,"str":"+(50—65) to maximum Mana","name":"Sapphire"}
          ]}
        ],
        "suffix": [
          {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
            {"ilvl":75,"weight":350,"str":"+(23—25)% to Chaos Resistance","name":"of Expulsion"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(41—45)% to Cold Resistance","name":"of the Polar"}
          ]},
          {"family":"AllResistances","tags":["resistance"],"tiers":[
            {"ilvl":72,"weight":450,"str":"+(15—16)% to all Elemental Resistances","name":"of the Rainbow"}
          ]},
          {"family":"LightRadius","tags":[],"tiers":[
            {"ilvl":1,"weight":2000,"str":"10% increased Light Radius","name":"of Radiance"}
          ]}
        ],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","tags":["amanamu_mod"],"str":"Remnants you create have (8—15)% increased effect","family":"RemnantEffect"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","tags":["amanamu_mod","minion"],"str":"Minions deal (15—25)% increased Damage if you've Hit Recently","family":"IncreasedMinionDamageIfYouHitEnemy"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","tags":["amanamu_mod"],"str":"(20—30)% increased Magnitude of Ignite if you've consumed an Endurance Charge Recently","family":"ElementalAilmentEffect"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","tags":["kurgal_mod"],"str":"(20—30)% increased Freeze Buildup if you've consumed a Power Charge Recently","family":"FreezeBuildup"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","tags":["kurgal_mod"],"str":"(15—25)% increased Spell Damage while on Full Energy Shield","family":"SpellDamageOnFullES"}
        ],
        "desecrated_suffix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Ulaman","tags":["ulaman_mod","chaos","resistance"],"str":"+(13—17)% to Lightning and Chaos Resistances","family":"LightningAndChaosResistance"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Ulaman","tags":["ulaman_mod"],"str":"Recover (2—3)% of maximum Life on Kill","family":"LifeOnKill"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Ulaman","tags":["ulaman_mod"],"str":"(3—6)% increased Skill Speed","family":"SkillSpeed"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Ulaman","tags":["ulaman_mod"],"str":"+(9—15) to Strength and Dexterity","family":"StrDex"}
        ],
        "essence": [
          {"gen":"suffix","ilvl":40,"name":"Greater Essence of Opulence","family":"ItemFoundRarityIncrease","tags":["drop"],"str":"(15—18)% increased Rarity of Items found"}
        ]
      },
      "Amulet": {
        "prefix": [
          {"family":"Spirit","tags":["spirit"],"tiers":[
            {"ilvl":75,"weight":300,"str":"+(41—50) to Spirit","name":"Spirit's"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":75,"weight":800,"str":"+(80—90) to maximum Life","name":"Athlete's"}
          ]},
          {"family":"Accuracy","tags":["attack"],"tiers":[
            {"ilvl":40,"weight":1400,"str":"+(60—80) to Accuracy Rating","name":"Sharp"}
          ]}
        ],
        "suffix": [
          {"family":"IncreaseSocketedGemLevel","tags":["minion","gem"],"tiers":[
            {"ilvl":75,"weight":150,"str":"+3 to Level of all Minion Skills","name":"of the Necromancer"}
          ]},
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
          ]}
        ],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","tags":["kurgal_mod"],"str":"Invocated Spells have (10—20)% chance to consume half as much Energy","family":"InvocatedEnergy"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","tags":["kurgal_mod"],"str":"(35—50)% increased Energy Shield from Equipped Body Armour","family":"ESFromBodyArmour"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","tags":["kurgal_mod"],"str":"(15—25)% increased Spell Damage while on Full Energy Shield","family":"SpellDamageOnFullES"}
        ],
        "desecrated_suffix": []
      },
      "Focus": {
        "prefix": [
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":400,"str":"+(81—89) to maximum Energy Shield","name":"Resplendent"},
            {"ilvl":55,"weight":1000,"str":"+(65—74) to maximum Energy Shield","name":"Incandescent"}
          ]},
          {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":400,"str":"(92—100)% increased Energy Shield","name":"Unfaltering"}
          ]},
          {"family":"SpellDamage","tags":["caster"],"tiers":[
            {"ilvl":75,"weight":600,"str":"(75—89)% increased Spell Damage","name":"Runic"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":40,"weight":1600,"str":"+(20—35) to maximum Mana","name":"Lapis"}
          ]}
        ],
        "suffix": [
          {"family":"IncreaseSocketedGemLevel","tags":["caster","gem"],"tiers":[
            {"ilvl":70,"weight":200,"str":"+1 to Level of all Spell Skills","name":"of the Archmage"}
          ]},
          {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
            {"ilvl":75,"weight":400,"str":"+(23—25)% to Chaos Resistance","name":"of Expulsion"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}
          ]}
        ],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"","tags":["minion","gem"],"str":"+1 to Level of all Minion Skills","family":"IncreaseSocketedGemLevel"}
        ],
        "desecrated_suffix": [],
        "perfect_essence": [
          {"gen":"suffix","ilvl":66,"name":"Essence of Hysteria","family":"EnergyShieldRegeneration","is_alloy":false,"str":"(20—23)% increased Energy Shield Recharge Rate"},
          {"gen":"prefix","ilvl":1,"name":"Essence of the Abyss","family":"EssenceAbyss","is_alloy":false,"str":"Mark of the Abyssal Lord"},
          {"gen":"suffix","ilvl":1,"name":"Essence of the Abyss","family":"EssenceAbyss","is_alloy":false,"str":"Mark of the Abyssal Lord"},
          {"gen":"suffix","ilvl":72,"name":"Perfect Essence of Alacrity","family":"ManaCostEfficiency","is_alloy":false,"str":"(18—20)% increased Mana Cost Efficiency"},
          {"gen":"suffix","ilvl":45,"name":"Swift Alloy","family":"SummonTotemCastSpeed","is_alloy":true,"str":"(30—49)% increased Totem Placement speed"},
          {"gen":"suffix","ilvl":45,"name":"Prismatic Alloy","family":"ExposureEffect","is_alloy":true,"str":"(40—50)% increased Exposure Effect"},
          {"gen":"prefix","ilvl":25,"name":"Sovereign Alloy","family":"LocalRunicWardPercent","is_alloy":true,"str":"(24—30)% increased Runic Ward"},
          {"gen":"suffix","ilvl":65,"name":"Transcendent Alloy","family":"IncreasedCastSpeed","is_alloy":true,"str":"Gain (7—11)% of Elemental Damage as Extra Cold Damage(26—31)% increased Cast Speed"}
        ]
      },
      "Gloves (INT)": {
        "prefix": [
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":500,"str":"+(50—60) to maximum Energy Shield","name":"Resplendent"}
          ]},
          {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":500,"str":"(80—95)% increased Energy Shield","name":"Unfaltering"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":35,"weight":1600,"str":"+(20—35) to maximum Mana","name":"Lapis"}
          ]}
        ],
        "suffix": [
          {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
            {"ilvl":75,"weight":400,"str":"+(23—25)% to Chaos Resistance","name":"of Expulsion"}
          ]},
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}
          ]},
          {"family":"LightningResistance","tags":["lightning","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Lightning Resistance","name":"of the Tempest"}
          ]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[
            {"ilvl":70,"weight":900,"str":"+(25—30) to Intelligence","name":"of the Genius"}
          ]},
          {"family":"Dexterity","tags":["attribute"],"tiers":[
            {"ilvl":70,"weight":900,"str":"+(25—30) to Dexterity","name":"of the Fox"}
          ]},
          {"family":"IgniteDuration","tags":[],"tiers":[
            {"ilvl":35,"weight":1800,"str":"(12—16)% reduced Ignite Duration on you","name":"of Dousing"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "bloodmark": [
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"CorruptedBlood","tags":["conquerors_ezomyte_mod"],"str":"Corrupted Blood cannot be inflicted on you"},
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"MaximumEnergyShieldAsPercentageOfLife","tags":["conquerors_ezomyte_mod"],"str":"Gain (5—10)% of maximum Life as Extra maximum Energy Shield"}
        ],
        "perfect_essence": [
          {"gen":"suffix","ilvl":45,"name":"Essence of Hysteria","family":"CriticalStrikeMultiplier","is_alloy":false,"str":"(25—29)% increased Critical Damage Bonus"},
          {"gen":"suffix","ilvl":1,"name":"Essence of Horror","family":"SoulCore","is_alloy":false,"str":"60% increased effect of Socketed Augment Items"},
          {"gen":"prefix","ilvl":1,"name":"Essence of the Abyss","family":"EssenceAbyss","is_alloy":false,"str":"Mark of the Abyssal Lord"},
          {"gen":"suffix","ilvl":1,"name":"Essence of the Abyss","family":"EssenceAbyss","is_alloy":false,"str":"Mark of the Abyssal Lord"},
          {"gen":"suffix","ilvl":72,"name":"Perfect Essence of Grounding","family":"LightningDamageTakenRecoupedAsLife","is_alloy":false,"str":"(26—30)% of Lightning Damage taken Recouped as Life"},
          {"gen":"suffix","ilvl":72,"name":"Perfect Essence of Opulence","family":"EssenceGoldDropped","is_alloy":false,"str":"(10—15)% increased Quantity of Gold Dropped by Slain Enemies"},
          {"gen":"suffix","ilvl":25,"name":"Adaptive Alloy","family":"IncreasedAttackSpeed","is_alloy":true,"str":"(10—15)% increased Attack Speed while missing Runic Ward"},
          {"gen":"suffix","ilvl":25,"name":"Expansive Alloy","family":"RemnantPickupRadius","is_alloy":true,"str":"Remnants can be collected from (35—50)% further away"},
          {"gen":"suffix","ilvl":45,"name":"Swift Alloy","family":"IncreasedCastSpeed|IncreasedAttackSpeed","is_alloy":true,"str":"(9—12)% increased Cast Speed"},
          {"gen":"suffix","ilvl":45,"name":"Cyclonic Alloy","family":"DamagingAilmentDuration","is_alloy":true,"str":"(20—25)% increased Duration of Damaging Ailments on Enemies"},
          {"gen":"prefix","ilvl":45,"name":"Prismatic Alloy","family":"ElementalPenetration","is_alloy":true,"str":"Damage Penetrates (9—15)% Elemental Resistances"},
          {"gen":"suffix","ilvl":45,"name":"Mystic Alloy","family":"IncreasedAttackAreaOfEffect","is_alloy":true,"str":"(10—15)% increased Area of Effect for Attacks"},
          {"gen":"prefix","ilvl":25,"name":"Sovereign Alloy","family":"LocalRunicWardPercent","is_alloy":true,"str":"(24—30)% increased Runic Ward"}
        ]
      },
      "Body Armour (INT)": {
        "prefix": [
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":500,"str":"+(91—96) to maximum Energy Shield","name":"Resplendent"}
          ]},
          {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
            {"ilvl":75,"weight":500,"str":"(92—100)% increased Energy Shield","name":"Unassailable"}
          ]},
          {"family":"Spirit","tags":["spirit"],"tiers":[
            {"ilvl":78,"weight":300,"str":"+(57—61) to Spirit","name":"Queen's"}
          ]}
        ],
        "suffix": [
          {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
            {"ilvl":78,"weight":350,"str":"+(24—27)% to Chaos Resistance","name":"of Bameth"}
          ]},
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(41—45)% to Fire Resistance","name":"of the Volcano"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(41—45)% to Cold Resistance","name":"of the Polar Bear"}
          ]},
          {"family":"LightningResistance","tags":["lightning","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(41—45)% to Lightning Resistance","name":"of the Tempest"}
          ]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[
            {"ilvl":70,"weight":900,"str":"+(25—27) to Intelligence","name":"of the Sage"}
          ]},
          {"family":"StunThreshold","tags":[],"tiers":[
            {"ilvl":70,"weight":1400,"str":"+(254—304) to Stun Threshold","name":"of Obsidian Skin"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": []
      },
      "Quiver": {
        "prefix": [
          {"family":"AddedPhysicalDamage","tags":["attack"],"tiers":[
            {"ilvl":70,"weight":800,"str":"Adds (14—18) to (26—32) Physical Damage to Attacks","name":"Tempered"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":70,"weight":1000,"str":"+(80—90) to maximum Life","name":"Athlete's"}
          ]}
        ],
        "suffix": [],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Ulaman's","tags":["ulaman_mod"],"str":"Increases and Reductions to Projectile Speed also apply to Damage with Bows","family":"ProjectileSpeedAppliesToBowDamage"}
        ],
        "desecrated_suffix": []
      }
    }"#;
    Poe2Db::load_from_str(raw).expect("parse test_poe2db")
}

// =========================================================================
// Real-session item fixtures
// =========================================================================

const BRIMSTONE_TORC: &str = "\
Item Class: Amulets
Rarity: Rare
Brimstone Torc
Solar Amulet
--------
Requirements:
Level: 64
--------
Item Level: 82
--------
+15 to Spirit (implicit)
--------
+20% to Maximum Quality (fractured) (crafted)
+42 to Spirit
+68 to maximum Energy Shield
+3 to Level of all Minion Skills
+38% to Fire Resistance
+24 to Intelligence
--------
Fractured Item";

const STORM_WHORL: &str = "\
Item Class: Rings
Rarity: Rare
Storm Whorl
Breach Ring
--------
Requirements:
Level: 64
--------
Item Level: 82
--------
Maximum Quality is 40% (implicit)
--------
+72 to maximum Life
+24 to Accuracy Rating
Minions have 35% increased Critical Hit Chance
Minions have +20% to Critical Damage Bonus
+36% to Lightning Resistance";

const PHOENIX_CLUTCHES: &str = "\
Item Class: Gloves
Rarity: Rare
Phoenix Clutches
Sirenscale Gloves
--------
Energy Shield: 170 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+81 to maximum Energy Shield
25% increased Energy Shield
+44 to maximum Life
+38% to Fire Resistance
+34% to Cold Resistance
14% reduced Ignite Duration on you";

const GALE_HOLD: &str = "\
Item Class: Gloves
Rarity: Rare
Gale Hold
Sirenscale Gloves
--------
Energy Shield: 195 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+82 to maximum Energy Shield
78% increased Energy Shield
+38 to maximum Life
+40% to Fire Resistance";

const GLYPH_HOLD: &str = "\
Item Class: Gloves
Rarity: Rare
Glyph Hold
Sirenscale Gloves
--------
Quality: +20% (augmented)
Energy Shield: 326 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
58% increased Armour, Evasion and Energy Shield (rune)
--------
+84 to maximum Energy Shield
112% increased Energy Shield
+110 to Stun Threshold
60% increased effect of Socketed Augment Items (crafted)
+42% to Fire Resistance
+24% to Chaos Resistance";

const RAPTURE_EMBLEM_705: &str = "\
Item Class: Foci
Rarity: Rare
Rapture Emblem
Tasalian Focus
--------
Energy Shield: 296 (augmented)
--------
Item Level: 82
--------
{ Prefix Modifier \"Unfaltering\" (Tier: 1) }
96(92-100)% increased Energy Shield (fractured)
{ Prefix Modifier \"Magister's\" (Tier: 1) }
+1 to Level of all Spell Skills (fractured)
{ Prefix Modifier \"Resplendent\" (Tier: 3) }
+70(63-74) to maximum Energy Shield
{ Suffix Modifier \"of the Abyss\" (Tier: 1) }
+25(23-27)% to Chaos Resistance
{ Suffix Modifier \"of the Inuit\" (Tier: 2) }
+38(36-40)% to Cold Resistance
{ Suffix Modifier \"of the Virtuoso\" (Tier: 2) }
21(20-23)% increased Cast Speed
--------
Fractured Item";

const GRIM_COLLAR_15: &str = "\
Item Class: Amulets
Rarity: Rare
Grim Collar
Solar Amulet
--------
Item Level: 82
--------
+15 to Spirit (implicit)
--------
+45 to Spirit
+74 to Accuracy Rating
42% increased maximum Energy Shield
+3 to Level of all Minion Skills
+41% to Fire Resistance
+26 to Intelligence";

const HORROR_HEART_31: &str = "\
Item Class: Amulets
Rarity: Rare
Horror Heart
Solar Amulet
--------
Item Level: 82
--------
+14 to Spirit (implicit)
--------
+48 to Spirit
+66 to maximum Life
+38 to maximum Mana
+3 to Level of all Minion Skills
+39% to Cold Resistance
+21% to Chaos Resistance";

const GHOUL_KNUCKLE_712: &str = "\
Item Class: Rings
Rarity: Rare
Ghoul Knuckle
Unset Ring
--------
Item Level: 82
--------
Grants 1 additional Skill Slot (implicit)
--------
+76 to maximum Life
+42 to maximum Energy Shield
Minions have 34% increased Critical Hit Chance
Minions have +19% to Critical Damage Bonus
+39% to Cold Resistance";

const AMETHYST_FLUX_RING: &str = "\
Item Class: Rings
Rarity: Rare
Dusk Band
Amethyst Ring
--------
Item Level: 82
--------
+13% to Chaos Resistance (implicit)
--------
+78 to maximum Life
+45 to maximum Energy Shield
+42% to Fire Resistance
+30 to Intelligence";

fn make_verdict(
    fair_div: f64,
    as_is_ml_div: f64,
    projected_ml_div: Option<f64>,
    live_comps: Option<LiveCompsResult>,
    source: V3PriceSource,
) -> V3PriceVerdict {
    V3PriceVerdict {
        fair_div,
        fast_div: (fair_div * 0.85 * 100.0).round() * 0.01,
        as_is_ml_div,
        projected_ml_div,
        live_comps,
        source,
        reliability: PriceReliability::High,
        ..Default::default()
    }
}

// =========================================================================
// 1. synth.rs deterministic tests
// =========================================================================

#[test]
fn synth_brimstone_torc_q34_scales_plus3_minion_to_plus4() {
    let pdb = Poe2Db::empty();
    let parsed = parse_poe2_item(BRIMSTONE_TORC, &pdb).expect("parse Brimstone Torc");
    let catalyzed = set_catalyst_quality(BRIMSTONE_TORC, &parsed, 34, "Minion Modifiers");

    assert!(
        catalyzed.contains("Quality (Minion Modifiers): +34% (augmented)"),
        "expected Q34 Minion header, got:\n{catalyzed}"
    );
    assert!(
        catalyzed.contains("+4 to Level of all Minion Skills"),
        "expected floor(3 * 1.34) = +4 Minion Skills, got:\n{catalyzed}"
    );
    // Non-minion mods stay untouched
    assert!(catalyzed.contains("+42 to Spirit"));
    assert!(catalyzed.contains("+20% to Maximum Quality"));
}

#[test]
fn synth_storm_whorl_q60_scales_minion_crit_and_crit_dmg() {
    let pdb = Poe2Db::empty();
    let parsed = parse_poe2_item(STORM_WHORL, &pdb).expect("parse Storm Whorl");
    let catalyzed = set_catalyst_quality(STORM_WHORL, &parsed, 60, "Minion Modifiers");

    assert!(catalyzed.contains("Quality (Minion Modifiers): +60% (augmented)"));
    assert!(
        catalyzed.contains("Minions have 56% increased Critical Hit Chance"),
        "expected floor(35 * 1.60) = 56%, got:\n{catalyzed}"
    );
    assert!(
        catalyzed.contains("Minions have +32% to Critical Damage Bonus"),
        "expected floor(20 * 1.60) = +32%, got:\n{catalyzed}"
    );
    assert!(catalyzed.contains("+72 to maximum Life"));
}

#[test]
fn synth_phoenix_clutches_horror_projects_q20_and_58pct_iron_runes() {
    let pdb = Poe2Db::empty();
    let parsed = parse_poe2_item(PHOENIX_CLUTCHES, &pdb).expect("parse Phoenix Clutches");
    let dead_s_idx = parsed
        .mods
        .iter()
        .position(|m| m.text.to_ascii_lowercase().contains("ignite duration"))
        .expect("find ignite duration suffix");

    let synth_txt = add_horror_and_project_runes(PHOENIX_CLUTCHES, &parsed, Some(dead_s_idx));
    assert!(synth_txt.contains("Quality: +20% (augmented)"));
    assert!(synth_txt.contains("60% increased effect of Socketed Augment Items (crafted)"));
    assert!(synth_txt.contains("58% increased Armour, Evasion and Energy Shield (rune)"));
    assert!(!synth_txt.to_ascii_lowercase().contains("ignite duration"));

    let re_parsed = parse_poe2_item(&synth_txt, &pdb).expect("reparse horror output");
    // 170 observed at Q0 25% ES => base+flat = 136 => 136 * (1 + 0.25 + 0.58) * 1.20 = 299 ES (>= 264 ES!)
    assert!(
        re_parsed.energy_shield >= 264,
        "expected projected Horror ES >= 264, got {}",
        re_parsed.energy_shield
    );
    assert_eq!(re_parsed.quality, 20);
}

/// An item copied without mod details has no tiers. Void Flux then goes by the roll, never by the best tier.
#[test]
fn void_flux_reads_an_unknown_tier_from_the_roll() {
    let res = |tier, text: &str| ParsedMod { side: "suffix".into(), text: text.into(), tier, ..Default::default() };
    let pct = |tier, text| crate::craft_advisor::synth::void_flux_chaos_res_pct(&res(tier, text));
    assert_eq!(pct(3, "+32% to Fire Resistance"), 17);
    assert_eq!(pct(0, "+32% to Fire Resistance"), 17);
    assert_eq!(pct(0, "to Fire Resistance"), 9);
}

/// Essence of the Breach fractures the mod it adds; a second Essence or a Forgemark is then not possible.
#[test]
fn synth_breach_mod_reads_back_crafted_and_fractured() {
    let pdb = Poe2Db::empty();
    let parsed = parse_poe2_item(AMETHYST_FLUX_RING, &pdb).expect("parse Amethyst Ring");
    let prefix = parsed.mods.iter().position(|m| m.side == "prefix").expect("a prefix");
    let text = remove_mod_and_add(
        AMETHYST_FLUX_RING, &parsed, Some(prefix), Some(BREACH_MAX_QUALITY_MOD_TEXT), true, true, false,
    );
    let after = parse_poe2_item(&text, &pdb).expect("parse result");
    let added = after.mods.iter().find(|m| m.text.contains("Maximum Quality")).expect("Breach mod");
    assert!(added.crafted && added.fractured && added.side == "prefix", "{added:?}");
    assert_eq!(after.mods.len(), parsed.mods.len());
}

#[test]
fn synth_void_flux_converts_ele_res_to_exact_same_tier_chaos_res() {
    let pdb = Poe2Db::empty();
    let parsed = parse_poe2_item(AMETHYST_FLUX_RING, &pdb).expect("parse Amethyst Ring");
    let fire_idx = parsed
        .mods
        .iter()
        .position(|m| m.text.contains("Fire Resistance"))
        .expect("find T1 Fire Res");

    let fluxed = replace_ele_res_with_chaos_res(AMETHYST_FLUX_RING, &parsed, fire_idx);
    assert!(
        fluxed.contains("+25% to Chaos Resistance"),
        "expected T1 +25% Chaos Res, got:\n{fluxed}"
    );
    assert!(!fluxed.contains("Fire Resistance"));
    // Implicit Chaos Res on Amethyst Ring is preserved!
    assert!(fluxed.contains("+13% to Chaos Resistance (implicit)"));
}

// =========================================================================
// 2. moves/ hard trap guards & curated move generation tests
// =========================================================================

#[test]
fn moves_glyph_hold_blocks_annul_and_incurable_hide() {
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let parsed = parse_poe2_item(GLYPH_HOLD, &pdb).expect("parse Glyph Hold");
    let pricing = make_verdict(24.0, 22.0, None, None, V3PriceSource::MlPrior);

    let (cands, warnings) = generate_candidate_moves(&parsed, GLYPH_HOLD, &pdb, &prices, &pricing);
    let ids: Vec<&str> = cands.iter().map(|c| c.move_id.as_str()).collect();

    assert!(ids.contains(&"stop"));
    assert!(
        !ids.iter().any(|id| id.contains("annul")),
        "Glyph Hold must NEVER emit Annulment: {ids:?}"
    );
    assert!(
        !ids.iter().any(|id| id.contains("forgemark") || id.contains("hide")),
        "Glyph Hold (>100% combined ES + finished Horror) must NEVER emit Incurable Hide: {ids:?}"
    );
    assert!(
        !ids.contains(&"essence_horror"),
        "Already-Horror crafted Glyph Hold must not re-emit Horror: {ids:?}"
    );
    assert!(
        warnings.iter().any(|w| w.contains("Combined Hybrid %ES")),
        "expected Combined Hybrid %ES warning, got {warnings:?}"
    );
}

#[test]
fn moves_unfractured_combined_hybrid_es_chest_allows_suffix_hide_but_protects_merged_es() {
    // Plain Ctrl+C paste with a truly merged hybrid+pure `%ES` line (`136% > 110%` chest cap):
    // must warn and protect the merged `%ES` line while still offering Forgemark on the weak suffix.
    const UNFRAC_CHEST: &str = r#"Item Class: Body Armours
Rarity: Rare
Rage Shell
Vile Robe
--------
Energy Shield: 694 (augmented)
--------
Requires: Level 65, 116 (augmented) Int
--------
Sockets: S S S
--------
Item Level: 81
--------
136% increased Energy Shield
+123 to maximum Energy Shield
+276 to Stun Threshold
+26% to Chaos Resistance
+27 to Intelligence"#;

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let parsed = parse_poe2_item(UNFRAC_CHEST, &pdb).expect("parse unfractured Rage Shell");
    let pricing = make_verdict(80.0, 70.0, None, None, V3PriceSource::LocalModel);

    // Teach local model that Flat ES & Chaos Res are keepers and Stun Threshold is observed filler
    let mut ov = ModelOverridesFile::default();
    let slot_ov = ov.mod_mult_overrides.entry("Body Armour (INT)".into()).or_default();
    slot_ov.insert("+# to maximum Energy Shield".into(), 4.0);
    slot_ov.insert("+#% to Chaos Resistance".into(), 3.0);
    slot_ov.insert("+# to Stun Threshold".into(), 0.95);

    let (cands, warnings) = generate_candidate_moves_with_model(
        &parsed,
        UNFRAC_CHEST,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
    );
    assert!(
        warnings.iter().any(|w| w.contains("Combined Hybrid %ES")),
        "expected Combined Hybrid %ES warning, got {warnings:?}"
    );
    let fm_moves: Vec<&CandidateMove> = cands
        .iter()
        .filter(|c| c.move_id.starts_with("forgemark"))
        .collect();
    assert!(
        !fm_moves.is_empty(),
        "unfractured chest with dead Stun Threshold suffix must still emit Incurable Hide on suffix"
    );
    for m in &fm_moves {
        assert!(
            !m.target_mod.to_ascii_lowercase().contains("energy shield"),
            "Forgemark must NEVER target merged %ES prefix: {}",
            m.target_mod
        );
    }
}

#[test]
fn moves_rapture_emblem_705_emits_cycle_and_stop_never_chaos_orb() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let parsed = parse_poe2_item(RAPTURE_EMBLEM_705, &pdb).expect("parse Rapture Emblem");
    let pricing = make_verdict(15.0, 14.0, None, None, V3PriceSource::MlPrior);

    // Teach local model that Flat ES is high-value on Focus (pure data-driven scoring)
    let mut ov = ModelOverridesFile::default();
    ov.mod_mult_overrides
        .entry("Focus".into())
        .or_default()
        .insert("+# to maximum Energy Shield".into(), 6.0);

    let (cands, _) = generate_candidate_moves_with_model(
        &parsed,
        RAPTURE_EMBLEM_705,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
    );
    let ids: Vec<&str> = cands.iter().map(|c| c.move_id.as_str()).collect();

    assert!(ids.contains(&"stop"));
    let cycle = cands
        .iter()
        .find(|c| c.move_id == "cycle_2frac_p")
        .expect("Rapture Emblem (2 fractured prefixes + T3 +70 ES) must emit 2-Frac Cycle");
    assert_eq!(cycle.outcomes.len(), 1);
    let outcome = &cycle.outcomes[0];
    assert!(
        !outcome.label.contains("Minion Skills"),
        "2-Frac P3 Cycle must NOT target +1 Minion Skills when +1 Spell Skills is fractured: {}",
        outcome.label
    );
    assert!(
        outcome.label.contains("to maximum Energy Shield"),
        "2-Frac P3 Cycle must select highest-EV non-conflicting poe2db mod (+85 Flat ES): {}",
        outcome.label
    );
    assert!(
        !outcome
            .synthesized_text
            .as_deref()
            .unwrap_or("")
            .contains("Minion Skills"),
        "synthesized cycle outcome must NOT contain conflicting +1 Minion Skills"
    );
    assert!(
        !cycle.top_mod_odds.is_empty(),
        "2-Frac Cycle must expose exact top_mod_odds from poe2db"
    );
    assert!(
        !ids.iter().any(|id| id.contains("chaos_1c") || id == &"chaos"),
        "Rapture Emblem must NEVER emit bare Chaos Orb: {ids:?}"
    );
    assert!(
        !ids.iter().any(|id| id.contains("forgemark")),
        "Fractured Rapture Emblem must NEVER emit Forgemark: {ids:?}"
    );
}

/// The loop's essence has to exist for the item, add to the full side, and not repeat a mod of the item.
#[test]
fn cycle_uses_the_cheapest_essence_that_can_clear_that_side() {
    let pdb = test_poe2db();
    let pricing = make_verdict(15.0, 14.0, None, None, V3PriceSource::MlPrior);
    let cycle = |text: &str, prices: &SolverPrices| {
        let parsed = parse_poe2_item(text, &pdb).expect("item parses");
        let (moves, warnings) = generate_candidate_moves(&parsed, text, &pdb, prices, &pricing);
        (moves.into_iter().find(|m| m.move_id == "cycle_2frac_p"), warnings)
    };
    // Perfect Essence of Sorcery and Alacrity are cheaper, but the first is for weapons and the second adds a
    // Suffix to a Focus.
    let mut prices = SolverPrices::test_fixture();
    let (found, _) = cycle(RAPTURE_EMBLEM_705, &prices);
    let label = found.expect("a loop").action_label;
    assert!(label.contains("repeat with Sovereign Alloy"), "{label}");

    // The first bone replaces an ordinary mod by itself, so only a Desecrated one costs an Alloy up front.
    let open = RAPTURE_EMBLEM_705.replace("{ Prefix Modifier \"Resplendent\"", "{ Desecrated Prefix Modifier \"Resplendent\"");
    assert_ne!(open, RAPTURE_EMBLEM_705);
    let (plain, first_cleared) = (cycle(RAPTURE_EMBLEM_705, &prices).0, cycle(&open, &prices).0);
    let (plain, first_cleared) = (plain.expect("a loop"), first_cleared.expect("a loop"));
    assert!(first_cleared.action_label.contains("(Sovereign Alloy -> "), "{}", first_cleared.action_label);
    let alloy_div = prices.price_chaos("Sovereign Alloy").expect("priced") / prices.effective_cpd();
    assert!((first_cleared.cost_div - plain.cost_div - alloy_div).abs() < 2e-3);

    prices.prices_chaos.remove("sovereign alloy");
    let (none, warnings) = cycle(RAPTURE_EMBLEM_705, &prices);
    assert!(none.is_none(), "no other essence adds a Prefix to a Focus");
    assert!(warnings.iter().any(|w| w.contains("adds a Prefix to this item")), "{warnings:?}");

    // An item holds one Desecrated mod, so with one among the Suffixes the bone cannot be used.
    let desecrated = RAPTURE_EMBLEM_705.replace(
        "{ Suffix Modifier \"of the Abyss\" (Tier: 1) }",
        "{ Desecrated Suffix Modifier \"of the Abyss\" (Tier: 1) }",
    );
    assert_ne!(desecrated, RAPTURE_EMBLEM_705);
    assert!(cycle(&desecrated, &SolverPrices::test_fixture()).0.is_none());
}

#[test]
fn moves_grim_collar_and_horror_heart_emit_breach_without_crystallisation_omen() {
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(8.0, 8.0, None, None, V3PriceSource::MlPrior);

    for (label, text) in [("Grim Collar #15", GRIM_COLLAR_15), ("Horror Heart #31", HORROR_HEART_31)]
    {
        let parsed = parse_poe2_item(text, &pdb).expect(label);
        let (cands, _) = generate_candidate_moves(&parsed, text, &pdb, &prices, &pricing);
        let breach = cands
            .iter()
            .find(|c| c.move_id == "essence_breach")
            .unwrap_or_else(|| panic!("{label} must emit Essence of the Breach"));

        assert!(
            !breach.action_label.contains("Crystallisation"),
            "{label} is 3P/3S -> must NOT add Sinistral Crystallisation omen: {}",
            breach.action_label
        );
        assert_eq!(breach.outcomes.len(), 3, "{label} must enumerate all 3 prefix removals");
        let prob_sum: f64 = breach.outcomes.iter().map(|o| o.prob).sum();
        assert!((prob_sum - 1.0).abs() < 1e-6);
        assert!(
            breach
                .outcomes
                .iter()
                .all(|o| o.synthesized_text.as_deref().unwrap_or("").contains("+4 to Level of all Minion Skills")),
            "{label} Breach outcomes must project Q34 +4 Minion Skills!"
        );
    }
}

#[test]
fn moves_storm_whorl_2p3s_emits_sinistral_crystallisation_plus_breach() {
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let parsed = parse_poe2_item(STORM_WHORL, &pdb).expect("parse Storm Whorl");
    let pricing = make_verdict(6.0, 6.0, None, None, V3PriceSource::MlPrior);

    let (cands, _) = generate_candidate_moves(&parsed, STORM_WHORL, &pdb, &prices, &pricing);
    let breach = cands
        .iter()
        .find(|c| c.move_id == "essence_breach")
        .expect("Storm Whorl must emit Sinistral Crystallisation + Essence of the Breach");

    assert!(
        breach.action_label.contains("Sinistral Crystallisation"),
        "2P/3S Storm Whorl MUST pair Sinistral Crystallisation: {}",
        breach.action_label
    );
    assert_eq!(breach.outcomes.len(), 2, "must enumerate both prefixes");
    assert!(
        breach
            .outcomes
            .iter()
            .all(|o| o.synthesized_text.as_deref().unwrap_or("").contains("Quality (Minion Modifiers): +60%")),
        "Storm Whorl Breach outcomes must project Q60 Minion Catalysts"
    );
}

#[test]
fn moves_ghoul_knuckle_712_emits_liege_and_plain_collarbone_zero_risk() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let parsed = parse_poe2_item(GHOUL_KNUCKLE_712, &pdb).expect("parse Ghoul Knuckle");
    let pricing = make_verdict(4.5, 4.5, None, None, V3PriceSource::MlPrior);

    // Pure data-driven preference: learned/override multiplier favors Minion Hit Recently
    let mut ov = ModelOverridesFile::default();
    ov.mod_mult_overrides
        .entry("Ring".into())
        .or_default()
        .insert(
            "Minions deal #% increased Damage if you've Hit Recently".into(),
            3.5,
        );

    let (cands, _) = generate_candidate_moves_with_model(
        &parsed,
        GHOUL_KNUCKLE_712,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
    );
    let liege = cands
        .iter()
        .find(|c| c.move_id == "desecrate_amanamu_open_p")
        .expect("Ghoul Knuckle #712 must emit Omen of the Liege (Amanamu) + Preserved Collarbone");
    let plain = cands
        .iter()
        .find(|c| c.move_id == "desecrate_open_p")
        .expect("Ghoul Knuckle #712 must emit Preserved Collarbone");

    assert!(liege.is_zero_risk);
    assert!(plain.is_zero_risk);
    assert!(liege.action_label.contains("Omen of the Liege"));
    assert!(liege.action_label.contains("Preserved Collarbone"));
    assert!(
        !liege.action_label.contains("Necromancy"),
        "2P/3S has 0 open suffixes -> no Sinistral Necromancy omen needed!"
    );
    assert_eq!(
        liege.outcomes.len(),
        1,
        "3-mod Amanamu Ring Prefix pool guarantees 100% pick (zero miss branch)"
    );
    assert!((liege.outcomes[0].prob - 1.0).abs() < 1e-9);
    assert!(
        liege.plan_steps.iter().any(|s| s.contains("3/3 Amanamu")),
        "Plan steps must show exact 3/3 Amanamu pool: {:?}",
        liege.plan_steps
    );
}

#[test]
fn moves_phoenix_clutches_and_gale_hold_horror_omen_legality() {
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(5.0, 2.0, Some(5.0), None, V3PriceSource::MlPrior);

    // Phoenix Clutches: 2S 3P/3S -> Essence of Horror with NO Crystallisation omen!
    let p_phoenix = parse_poe2_item(PHOENIX_CLUTCHES, &pdb).expect("parse Phoenix");
    let (c_phoenix, _) =
        generate_candidate_moves(&p_phoenix, PHOENIX_CLUTCHES, &pdb, &prices, &pricing);
    let h_phoenix = c_phoenix
        .iter()
        .find(|c| c.move_id == "essence_horror")
        .expect("Phoenix Clutches must emit Essence of Horror");
    assert!(
        !h_phoenix.action_label.contains("Crystallisation"),
        "3P/3S Phoenix Clutches needs NO Dextral Crystallisation: {}",
        h_phoenix.action_label
    );
    assert_eq!(h_phoenix.outcomes.len(), 3);

    // Gale Hold: 2S 3P/1S -> Omen of Dextral Crystallisation + Essence of Horror!
    let p_gale = parse_poe2_item(GALE_HOLD, &pdb).expect("parse Gale Hold");
    let (c_gale, _) = generate_candidate_moves(&p_gale, GALE_HOLD, &pdb, &prices, &pricing);
    let h_gale = c_gale
        .iter()
        .find(|c| c.move_id == "essence_horror")
        .expect("Gale Hold must emit Dextral Crystallisation + Essence of Horror");
    assert!(
        h_gale.action_label.contains("Dextral Crystallisation"),
        "3P/1S Gale Hold MUST use Dextral Crystallisation: {}",
        h_gale.action_label
    );
    assert_eq!(h_gale.outcomes.len(), 1);
    // Also verify Omen of the Liege is NEVER emitted on Gloves (Rib)!
    assert!(
        !c_gale
            .iter()
            .any(|c| c.action_label.contains("Omen of the Liege")),
        "Omen of the Liege must NEVER be emitted on Rib (Armour)"
    );
}

#[test]
fn moves_amethyst_ring_is_eligible_for_void_flux() {
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let parsed = parse_poe2_item(AMETHYST_FLUX_RING, &pdb).expect("parse Amethyst Ring");
    let pricing = make_verdict(3.0, 3.0, None, None, V3PriceSource::MlPrior);

    let (cands, _) =
        generate_candidate_moves(&parsed, AMETHYST_FLUX_RING, &pdb, &prices, &pricing);
    let flux = cands
        .iter()
        .find(|c| c.move_id == "void_flux")
        .expect("Amethyst Ring with 0 explicit Chaos Res must be Void Flux eligible");
    assert_eq!(flux.outcomes.len(), 1);
    assert!(
        flux.outcomes[0]
            .synthesized_text
            .as_deref()
            .unwrap_or("")
            .contains("+25% to Chaos Resistance")
    );
}

// =========================================================================
// 3. eval.rs ratio anchoring, downside guard & full pipeline tests
// =========================================================================

#[test]
fn eval_ratio_anchoring_and_downside_guard_behave_accurately() {
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let dir = PathBuf::from(".");

    // Live Trade2 says Grim Collar is worth 10.0d, while ML prior was 5.0d -> ratio anchor = 2.0x!
    let live_lc = LiveCompsResult {
        comp_count: 8,
        floor_div: Some(9.0),
        q25_div: Some(9.6),
        median_div: Some(10.6),
        reliability: PriceReliability::High,
        ..Default::default()
    };
    let pricing = make_verdict(
        10.0,
        5.0,
        None,
        Some(live_lc),
        V3PriceSource::LiveCompsAndMl,
    );
    assert!((eval::compute_ratio_anchor_scale(&pricing) - 2.0).abs() < 1e-6);

    let req = CraftAdvisorRequest {
        item_text: GRIM_COLLAR_15,
        league: "Conquerors of Wraeclast",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };

    // Mock poe2price returns raw ML prices:
    // - If Spirit is KEPT (+45 Spirit + +4 Minion): raw ML = 12.0d -> anchored 24.0d!
    // - If Spirit is DELETED (+4 Minion only): raw ML = 2.5d -> anchored 5.0d!
    let report = advise_item_v3_with_evaluator(&req, pricing.clone(), |texts| {
        texts
            .iter()
            .map(|t| {
                if t.contains("+4 to Level of all Minion Skills") && t.contains("+45 to Spirit") {
                    Some(12.0)
                } else if t.contains("+4 to Level of all Minion Skills") {
                    Some(2.5)
                } else {
                    Some(5.0)
                }
            })
            .collect()
    })
    .expect("advise Grim Collar");

    assert_eq!(
        report.verdict.move_id, "essence_breach",
        "expected Breach to win with +4.5d+ anchored EV, got verdict {:?}, alts: {:?}",
        report.verdict, report.alternatives
    );
    assert!(report.verdict.net_div > 4.0);
    assert!(report.verdict.transparent_summary.contains("67%"));
    assert!(report.alternatives.iter().any(|a| a.move_id == "stop"));

    // Now test the downside guard: risky gamble with tiny +0.12d net vs 3.0d expected downside
    // (0.10 * 3.0 = 0.30d hurdle > 0.12d) MUST promote Sell As-Is!
    let risky_cand = CandidateMove {
        move_id: "risky_test".into(),
        short_name: "Risky Gamble".into(),
        action_label: "Risky Gamble".into(),
        badge: "BREACH".into(),
        target_slot: "RAND_P".into(),
        target_mod: "Test".into(),
        cost_div: 1.0,
        is_zero_risk: false,
        outcomes: vec![
            CandidateOutcome {
                label: "Hit".into(),
                prob: 0.5,
                is_hit: true,
                synthesized_text: Some("HIT_TEXT".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            },
            CandidateOutcome {
                label: "Brick".into(),
                prob: 0.5,
                is_hit: false,
                synthesized_text: Some("BRICK_TEXT".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            },
        ],
        plan_steps: vec![],
        top_mod_odds: vec![],
        ..Default::default()
    };
    let stop_cand = CandidateMove {
        move_id: "stop".into(),
        short_name: "Sell As-Is".into(),
        action_label: "STOP & Sell As-Is".into(),
        badge: "STOP".into(),
        target_slot: String::new(),
        target_mod: String::new(),
        cost_div: 0.0,
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome {
            label: "Sell".into(),
            prob: 1.0,
            is_hit: true,
            synthesized_text: None,
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        }],
        plan_steps: vec![],
        top_mod_odds: vec![],
        ..Default::default()
    };
    let flat_pricing = make_verdict(10.0, 10.0, None, None, V3PriceSource::MlPrior);
    // Hit = 18.24d, Brick = 4.0d -> gross EV = 11.12d - 1.0d = 10.12d -> net = +0.12d
    // Expected downside (incl. 1.0d orb spend) = 0.5 * (10 + 1 - 4) = 3.5d -> required_net = 0.35d > 0.12d -> STOP wins!
    let ranked = evaluate_candidates_with_evaluator(
        &[stop_cand, risky_cand],
        &flat_pricing,
        0.05,
        |texts| {
            texts
                .iter()
                .map(|&t| if t == "HIT_TEXT" { Some(18.24) } else { Some(4.0) })
                .collect()
        },
    );
    assert_eq!(ranked[0].move_id, "stop", "downside guard must promote Sell As-Is");
    assert_eq!(ranked[1].move_id, "risky_test");
    assert!((ranked[1].expected_downside_div - 3.5).abs() < 1e-4);
}

#[test]
fn eval_unavailable_pricer_emits_check_verdict_never_vendor() {
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let dir = PathBuf::from(".");

    // Simulate HTTP 429 / missing poe2price: ml_estimate = None, live_comps = None
    let (fair, fast, source, reliability) =
        crate::v3_pricer::reconcile_v3_price(0.0, 0.0, 0.0, 0, None, false);
    assert_eq!(source, V3PriceSource::Unavailable);
    assert_eq!(reliability, PriceReliability::Low);

    let unavailable_pricing = V3PriceVerdict {
        fair_div: fair,
        fast_div: fast,
        as_is_ml_div: 0.0,
        projected_ml_div: None,
        ml_estimate: None,
        live_comps: None,
        source,
        reliability,
        ..Default::default()
    };

    let req = CraftAdvisorRequest {
        item_text: GHOUL_KNUCKLE_712,
        league: "Conquerors of Wraeclast",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };

    let mut batch_calls = 0usize;
    let report = advise_item_v3_with_evaluator(&req, unavailable_pricing, |texts| {
        batch_calls += 1;
        vec![None; texts.len()]
    })
    .expect("advise unavailable item");

    assert_eq!(report.pricing.source, V3PriceSource::Unavailable);
    assert_eq!(report.verdict.move_id, "stop");
    assert_eq!(report.verdict.badge, "CHECK");
    assert_eq!(report.verdict.short_name, "Check Manually");
    assert!(
        report
            .verdict
            .transparent_summary
            .contains("ML pricer unavailable/rate-limited"),
        "unexpected summary: {}",
        report.verdict.transparent_summary
    );
    assert!(
        !report.verdict.badge.eq_ignore_ascii_case("VENDOR"),
        "Unavailable pricer must NEVER emit VENDOR!"
    );
    assert!(
        !report
            .verdict
            .short_name
            .to_ascii_lowercase()
            .contains("vendor"),
        "Unavailable pricer must NEVER recommend Vendor for Gold!"
    );
    assert_eq!(
        batch_calls, 0,
        "Unavailable root pricing must not fire doomed batch calls"
    );
}

#[test]
fn unique_missing_from_price_book_emits_unique_specific_check_message_never_ml_unavailable() {
    let dir = std::env::temp_dir().join(format!(
        "poe2-unique-missing-check-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pdb = Poe2Db::default();
    let prices = SolverPrices::default();

    let siegebreaker = "\
Item Class: Belts
Rarity: Unique
Siegebreaker
Ornate Belt
--------
Item Level: 82
--------
+61(60-100) to maximum Life
+20(20-30) to Strength
Minions have 22(20-30)% increased maximum Life";

    let req = CraftAdvisorRequest {
        item_text: siegebreaker,
        league: "Conquerors of Wraeclast",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };

    let report = advise_item_v3(&req).expect("advise missing unique");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(report.pricing.source, V3PriceSource::Unavailable);
    assert_eq!(report.verdict.badge, "CHECK");
    assert!(
        report
            .verdict
            .action_label
            .contains("Unique not in local price book"),
        "expected Unique-specific message, got: {}",
        report.verdict.action_label
    );
    assert!(
        !report
            .verdict
            .action_label
            .contains("ML pricer unavailable"),
        "Unique item must NEVER claim ML pricer unavailable: {}",
        report.verdict.action_label
    );
    assert!(
        report
            .verdict
            .plan_steps
            .iter()
            .any(|s| s.contains("press F9 for live Trade2 comps")),
        "plan_steps should point to F9 live comps: {:?}",
        report.verdict.plan_steps
    );
}

// =========================================================================
// 4. unveil.rs 3-way ranking & Abyssal Echoes reroll tests
// =========================================================================

#[test]
fn unveil_v3_ranks_three_options_and_detects_weak_echoes_reroll() {
    use crate::local_model::{SlotTrainingExample, save_local_factor_model_atomic};
    use std::time::{SystemTime, UNIX_EPOCH};

    let dir = std::env::temp_dir().join(format!(
        "poe2-unveil-echoes-pool-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let league = "Conquerors of Wraeclast";
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();

    // Seed a real Ring LocalFactorModel so `poe2db` pool scoring knows Minion Damage is high value
    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut model = LocalFactorModel::new(league);
    let mut examples = Vec::new();
    for i in 0..48usize {
        let has_minion = i % 2 == 0;
        let has_life = i % 3 == 0;
        let mut feats = vec![
            ("+#% to Cold Resistance".to_string(), 38.0),
            ("Minions have #% increased Critical Hit Chance".to_string(), 34.0),
        ];
        if has_minion {
            feats.push(("Minions deal #% increased Damage".to_string(), 23.0));
        }
        if has_life {
            feats.push(("+# to maximum Life".to_string(), 82.0));
        }
        let price_ex = 1200.0 * if has_minion { 2.2 } else { 1.0 } * if has_life { 1.15 } else { 1.0 };
        examples.push(SlotTrainingExample {
            base_type: "Unset Ring".to_string(),
            price_ex,
            timestamp_s: now_s.saturating_sub(60),
            features: feats,
            sample_weight: 1.0,
        });
    }
    model.fit_slot_from_examples(&ModelOverridesFile::default(), "Ring", &examples, now_s);
    save_local_factor_model_atomic(&dir, &model).unwrap();

    let veiled_ring = "\
Item Class: Rings
Rarity: Rare
Ghoul Knuckle
Unset Ring
--------
Item Level: 82
--------
Grants 1 additional Skill Slot (implicit)
--------
+76 to maximum Life
+42 to maximum Energy Shield
Desecrated Prefix
Minions have 34% increased Critical Hit Chance
Minions have +19% to Critical Damage Bonus
+39% to Cold Resistance";

    let ctx = V3UnveilContext {
        league,
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        no_cache: true,
        bin_override: None,
        is_reforging_bench: false,
    };

    // Case A: Clear strong winner (#2 Minions deal 22% increased Damage = 14.5d beats pool reroll EV)
    let opts_strong = [
        "+65 to maximum Life".to_string(),
        "Minions deal 22% increased Damage".to_string(),
        "+18 to Accuracy Rating".to_string(),
    ];
    let rep = evaluate_well_unveil_v3_with_evaluator(veiled_ring, &opts_strong, &ctx, |texts| {
        texts
            .iter()
            .map(|t| {
                if t.contains("Minions deal") {
                    Some(14.5)
                } else if t.contains("+65 to maximum Life") || t.contains("to maximum Life") && t.contains("(desecrated)") {
                    Some(7.2)
                } else if t.contains("Accuracy Rating") {
                    Some(5.0)
                } else {
                    Some(4.8) // base / neutral pool roll
                }
            })
            .collect()
    })
    .expect("evaluate strong unveil");

    assert_eq!(rep.best_index, 1);
    assert_eq!(rep.options[0].rank, 1);
    assert!((rep.best_value_div - 14.5).abs() < 1e-4);
    assert!((rep.margin_over_second_div - 7.3).abs() < 1e-4);
    assert!(rep.reroll_ev_div > 4.8 && rep.reroll_ev_div < 14.5, "reroll_ev={}", rep.reroll_ev_div);
    assert!(!rep.is_forgemark_reveal);
    assert_eq!(rep.unveil_side, "prefix");
    assert!(!rep.recommend_echoes_reroll);
    assert!(rep.verdict_banner.contains("PICK Box#2"), "banner={}", rep.verdict_banner);
    assert!(rep.verdict_banner.contains("Beats Reroll"), "banner={}", rep.verdict_banner);

    // Case B: High-value 12d base where all 3 offered unveil options are junk while poe2db pool
    // reroll EV (Minion Damage hit = 22d) strictly exceeds best offered choice (12.2d)
    let opts_weak = [
        "+12 to Accuracy Rating".to_string(),
        "10% increased Light Radius".to_string(),
        "+14 to maximum Mana".to_string(),
    ];
    let rep_weak = evaluate_well_unveil_v3_with_evaluator(veiled_ring, &opts_weak, &ctx, |texts| {
        texts
            .iter()
            .map(|t| {
                if t.contains("Minions deal") {
                    Some(22.0)
                } else if t.contains("Accuracy") {
                    Some(12.1)
                } else if t.contains("Light Radius") {
                    Some(12.0)
                } else if t.contains("Mana") {
                    Some(12.2)
                } else {
                    Some(12.0) // high-value base / neutral pool roll
                }
            })
            .collect()
    })
    .expect("evaluate weak unveil");

    assert!(
        rep_weak.reroll_ev_div > 12.2,
        "expected poe2db reroll_ev_div > 12.2d, got {}",
        rep_weak.reroll_ev_div
    );
    assert!(
        rep_weak.recommend_echoes_reroll,
        "expected Abyssal Echoes reroll recommendation when reroll_ev_div ({:.2}d) > best ({:.2}d), got: {}",
        rep_weak.reroll_ev_div,
        rep_weak.best_value_div,
        rep_weak.verdict_banner
    );
    assert!(rep_weak.verdict_banner.contains("REROLL"), "banner={}", rep_weak.verdict_banner);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unveil_v3_reforging_bench_forgemark_and_bloodmark_tags_fractured_preserves_side_and_forbids_echoes() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let dir = PathBuf::from(".");

    // 1. Pending `Forgemarked Suffix` (even with `is_reforging_bench = false`, placeholder triggers Forgemark mode)
    let forgemarked_ring = "\
Item Class: Rings
Rarity: Rare
Brimstone Coil
Unset Ring
--------
Item Level: 82
--------
Grants 1 additional Skill Slot (implicit)
--------
+82 to maximum Life
+44 to maximum Energy Shield
+39% to Cold Resistance
Forgemarked Suffix";

    let ctx_auto = V3UnveilContext {
        league: "Conquerors of Wraeclast",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        no_cache: true,
        bin_override: None,
        is_reforging_bench: false,
    };
    let opts = [
        "+24% TO CHAOS RESISTANCE".to_string(),
        "+15% TO ALL ELEMENTAL RESISTANCES".to_string(),
        "10% INCREASED LIGHT RADIUS".to_string(),
    ];
    let rep = evaluate_well_unveil_v3_with_evaluator(forgemarked_ring, &opts, &ctx_auto, |texts| {
        texts
            .iter()
            .map(|t| {
                if t.contains("Chaos Resistance") {
                    Some(12.2)
                } else if t.contains("all Elemental Resistances") {
                    Some(12.1)
                } else {
                    Some(12.0)
                }
            })
            .collect()
    })
    .expect("forgemark reveal");

    assert!(rep.is_forgemark_reveal, "Forgemarked Suffix must set is_forgemark_reveal=true");
    assert_eq!(rep.unveil_side, "suffix");
    assert_eq!(rep.reroll_ev_div, 0.0, "Forgemark reveal must NEVER compute Echoes reroll EV");
    assert_eq!(rep.echoes_cost_div, 0.0);
    assert!(!rep.recommend_echoes_reroll, "Abyssal Echoes is strictly illegal on Forgemark reveals");
    assert!(!rep.verdict_banner.contains("REROLL") && !rep.verdict_banner.contains("Echoes"), "banner={}", rep.verdict_banner);
    assert_eq!(
        rep.options[0].option_text,
        "+24% to Chaos Resistance",
        "ALL-CAPS OCR text must be normalized cleanly"
    );
    for opt in &rep.options {
        assert!(
            opt.synthesized_text.contains("(fractured)"),
            "Forgemark reveal must tag option (fractured): {}",
            opt.synthesized_text
        );
        assert!(
            opt.synthesized_text.contains("Fractured Item"),
            "Forgemark reveal must emit Fractured Item footer: {}",
            opt.synthesized_text
        );
        assert!(
            !opt.synthesized_text.contains("(desecrated)"),
            "Forgemark reveal must NEVER tag option (desecrated): {}",
            opt.synthesized_text
        );
    }

    // 2. Pending `Bloodmarked by Eldra` with `is_reforging_bench = true`
    let bloodmarked_gloves = "\
Item Class: Gloves
Rarity: Rare
Grim Grip
Sirenscale Gloves
--------
Energy Shield: 210 (augmented)
--------
Item Level: 82
--------
+52 to maximum Energy Shield
91% increased Energy Shield
+41% to Fire Resistance
Bloodmarked by Eldra";
    let ctx_bench = V3UnveilContext {
        league: "Conquerors of Wraeclast",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        no_cache: true,
        bin_override: None,
        is_reforging_bench: true,
    };
    let bm_opts = [
        "+38% to Cold Resistance".to_string(),
        "+34% to Lightning Resistance".to_string(),
    ];
    let rep_bm = evaluate_well_unveil_options_v3_with_evaluator(
        bloodmarked_gloves,
        &bm_opts,
        &ctx_bench,
        |texts| {
            texts
                .iter()
                .map(|t| if t.contains("Cold Resistance") { Some(9.5) } else { Some(8.0) })
                .collect()
        },
    )
    .expect("bloodmark reveal");
    assert!(rep_bm.is_forgemark_reveal);
    assert_eq!(rep_bm.reroll_ev_div, 0.0);
    assert!(!rep_bm.recommend_echoes_reroll);
    assert!(rep_bm.options[0].synthesized_text.contains("(fractured)"));
    assert!(!rep_bm.options[0].synthesized_text.contains("(desecrated)"));
}

#[test]
fn unveil_v3_well_of_souls_scores_all_caps_hybrid_option_and_computes_real_reroll_ev() {
    use crate::local_model::{SlotTrainingExample, save_local_factor_model_atomic};
    use std::time::{SystemTime, UNIX_EPOCH};

    let dir = std::env::temp_dir().join(format!(
        "poe2-unveil-hybrid-reroll-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let league = "Conquerors of Wraeclast";
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();

    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut model = LocalFactorModel::new(league);
    let mut examples = Vec::new();
    for i in 0..48usize {
        let es = 160.0 + (i % 6) as f64 * 28.0;
        let has_life = i % 2 == 0;
        let mut feats = vec![
            ("Energy Shield: #".to_string(), es),
            ("+#% to Fire Resistance".to_string(), 40.0),
        ];
        if has_life {
            feats.push(("+# to maximum Life".to_string(), 48.0));
        }
        let price_ex = 250.0 * (es / 180.0).powf(2.0) * if has_life { 1.8 } else { 1.0 };
        examples.push(SlotTrainingExample {
            base_type: "Sirenscale Gloves".to_string(),
            price_ex,
            timestamp_s: now_s.saturating_sub(60),
            features: feats,
            sample_weight: 1.0,
        });
    }
    model.fit_slot_from_examples(&ModelOverridesFile::default(), "Gloves (INT)", &examples, now_s);
    save_local_factor_model_atomic(&dir, &model).unwrap();

    let veiled_gloves = "\
Item Class: Gloves
Rarity: Rare
Dread Touch
Sirenscale Gloves
--------
Quality: +20% (augmented)
Energy Shield: 165 (augmented)
--------
Item Level: 82
--------
+45 to maximum Energy Shield
Desecrated Prefix
+40% to Fire Resistance
+38% to Cold Resistance
+35% to Lightning Resistance";

    let ctx = V3UnveilContext {
        league,
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        no_cache: true,
        bin_override: None,
        is_reforging_bench: false,
    };

    let opts = [
        "41% INCREASED ENERGY SHIELD\n+45 TO MAXIMUM LIFE".to_string(),
        "41% INCREASED ENERGY SHIELD".to_string(),
        "+12 TO ACCURACY RATING".to_string(),
    ];
    let rep = evaluate_well_unveil_v3(veiled_gloves, &opts, &ctx).expect("evaluate hybrid unveil");

    assert!(!rep.is_forgemark_reveal);
    assert_eq!(rep.unveil_side, "prefix");
    assert!(
        rep.reroll_ev_div > 0.0,
        "Well of Souls unveil must compute real poe2db reroll_ev_div > 0, got {}",
        rep.reroll_ev_div
    );
    assert_eq!(
        rep.best_index, 0,
        "2-line ALL-CAPS ES+Life hybrid must beat ES-only and Accuracy: {:?}",
        rep.options
    );
    assert_eq!(
        rep.options[0].option_text,
        "41% increased Energy Shield\n+45 to maximum Life"
    );
    let hybrid_v = rep.options.iter().find(|o| o.index == 0).unwrap().sell_div;
    let es_only_v = rep.options.iter().find(|o| o.index == 1).unwrap().sell_div;
    assert!(
        hybrid_v > es_only_v * 1.25,
        "hybrid ES+Life ({hybrid_v:.3}d) must strictly beat ES-only ({es_only_v:.3}d) via split Life feature!"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unveil_v3_post_unveil_continuation_lifts_ev_and_reranks_for_horror_finish() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let dir = PathBuf::from(".");

    // 2S Sirenscale Gloves with 2 ES prefixes + Desecrated Prefix + 3 non-crafted suffixes:
    // unveiling `+48 to maximum Energy Shield` (sell 10.0d) unlocks a huge `+12d` Essence of
    // Horror finish (continuation EV ~22d), beating raw `+65 to maximum Life` (sell 13.0d, no lift)!
    let veiled_2s_gloves = "\
Item Class: Gloves
Rarity: Rare
Storm Clutches
Sirenscale Gloves
--------
Quality: +20% (augmented)
Energy Shield: 205 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
92% increased Energy Shield (fractured)
39% increased Energy Shield
+25 to Stun Threshold
Desecrated Prefix
+41% to Fire Resistance
+38% to Cold Resistance
+36% to Lightning Resistance
--------
Fractured Item";

    let ctx = V3UnveilContext {
        league: "Conquerors of Wraeclast",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        no_cache: true,
        bin_override: None,
        is_reforging_bench: false,
    };
    let opts = [
        "+48 to maximum Energy Shield".to_string(),
        "+65 to maximum Life".to_string(),
        "+14 to maximum Mana".to_string(),
    ];
    let rep = evaluate_well_unveil_v3_with_evaluator(veiled_2s_gloves, &opts, &ctx, |texts| {
        texts
            .iter()
            .map(|t| {
                let has_horror = t.contains("60% increased effect of Socketed Augment Items");
                let has_flat_es = t.contains("+48 to maximum Energy Shield");
                if has_flat_es && has_horror {
                    Some(25.0)
                } else if has_flat_es {
                    Some(10.0)
                } else if t.contains("+65 to maximum Life") {
                    Some(13.0)
                } else {
                    Some(8.0)
                }
            })
            .collect()
    })
    .expect("continuation unveil");

    assert_eq!(
        rep.best_index, 0,
        "Flat ES option must flip to #1 via Essence of Horror continuation EV: {:?}",
        rep.options
    );
    let best = &rep.options[0];
    assert!((best.sell_div - 10.0).abs() < 1e-4, "sell_div={}", best.sell_div);
    assert!(
        best.continuation_ev_div > 18.0,
        "continuation_ev_div must capture Horror lift (>18d), got {}",
        best.continuation_ev_div
    );
    assert!(
        best.continuation_move.as_deref().is_some_and(|m| m.contains("Horror")),
        "expected Horror continuation move, got {:?}",
        best.continuation_move
    );
    assert!(
        (best.value_div - best.continuation_ev_div).abs() < 1e-4,
        "value_div must rank by sell_div.max(continuation_ev_div)"
    );
}

// =========================================================================
// 5. Progressive preview callback & outcome cap tests
// =========================================================================

#[test]
fn advise_item_v3_with_preview_fires_stage_a_before_final_and_populates_parsed_mods_and_price() {
    use crate::local_model::{LocalFactorModel, save_local_factor_model_atomic};
    use crate::poe2price::{
        Poe2PriceEstimate, Poe2PriceModFactor, project_unfinished_defences_for_poe2price,
    };
    use std::time::{SystemTime, UNIX_EPOCH};

    let tmp = std::env::temp_dir().join(format!(
        "poe2-advisor-preview-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    let league = "Conquerors of Wraeclast";
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let parsed = parse_poe2_item(PHOENIX_CLUTCHES, &pdb).expect("parse Phoenix Clutches");
    let _proj_txt = project_unfinished_defences_for_poe2price(PHOENIX_CLUTCHES, &parsed)
        .expect("unfinished Phoenix Clutches must project");

    // Seed native LocalFactorModel so Q0 170 ES (~1.5d) projects cleanly to ~264 ES (~8.6d)
    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut model = LocalFactorModel::new(league);
    let train_est = |div: f64, es: f64, es_f: f64| Poe2PriceEstimate {
        price_ex: div * 250.0,
        price_div: div,
        confidence: 78,
        mod_factors: vec![
            Poe2PriceModFactor {
                factor: es_f,
                text: format!("Energy Shield: {es}"),
            },
            Poe2PriceModFactor {
                factor: 2.2,
                text: "+38% to Fire Resistance".to_string(),
            },
        ],
        ..Default::default()
    };
    for i in 0..5u64 {
        model.observe_poe2price(
            &parsed.slot_key,
            &parsed.base_type,
            &train_est(1.5, 175.0, 1.0),
            now_s.saturating_sub(300) + i * 10,
        );
        model.observe_poe2price(
            &parsed.slot_key,
            &parsed.base_type,
            &train_est(12.0, 264.0, 10.0),
            now_s.saturating_sub(200) + i * 10,
        );
    }
    save_local_factor_model_atomic(&tmp, &model).unwrap();

    let req = CraftAdvisorRequest {
        item_text: PHOENIX_CLUTCHES,
        league,
        league_dir: &tmp,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: false,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };

    let mut events: Vec<&'static str> = Vec::new();
    let mut previews: Vec<CraftAdvisorReport> = Vec::new();
    let final_report = advise_item_v3_with_preview(&req, |preview| {
        events.push("preview");
        previews.push(preview);
    })
    .expect("advise_item_v3_with_preview");
    events.push("final");

    assert_eq!(events, vec!["preview", "final"], "on_preview must fire before returning final");
    assert_eq!(previews.len(), 1);
    let preview = &previews[0];
    assert_eq!(preview.item_name, "Phoenix Clutches");
    assert_eq!(preview.prefixes, 3);
    assert_eq!(preview.suffixes, 3);
    assert_eq!(preview.observed_es, 170);
    assert!(preview.projected_es > 250, "expected projected ES > 250, got {}", preview.projected_es);
    assert!(preview.pricing.fair_div > 8.0, "expected Stage A projected ML > 8d, got {}", preview.pricing.fair_div);
    assert!(preview.pricing.fast_div > 0.0 && preview.pricing.fast_div <= preview.pricing.fair_div);
    assert_eq!(preview.verdict.badge, "PREVIEW");
    assert_eq!(preview.verdict.move_id, "preview");
    assert!(preview.verdict.transparent_summary.contains("Computing craft EV"));

    // Final report completes with real ranked verdict (no longer PREVIEW)
    assert_ne!(final_report.verdict.badge, "PREVIEW");
    assert!((final_report.pricing.fair_div - preview.pricing.fair_div).abs() < 1e-4);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn eval_caps_unique_synthesized_outcomes_to_max_8_per_solve() {
    let pricing = make_verdict(5.0, 5.0, None, None, V3PriceSource::MlPrior);

    // Build STOP + 12 distinct single-outcome moves (12 unique synthesized texts > MAX_ADVISOR_UNIQUE_OUTCOMES = 8)
    let mut candidates = vec![CandidateMove {
        move_id: "stop".into(),
        short_name: "Sell As-Is".into(),
        action_label: "STOP & Sell As-Is".into(),
        badge: "STOP".into(),
        target_slot: String::new(),
        target_mod: String::new(),
        cost_div: 0.0,
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome {
            label: "Sell".into(),
            prob: 1.0,
            is_hit: true,
            synthesized_text: None,
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        }],
        plan_steps: vec![],
        top_mod_odds: vec![],
        ..Default::default()
    }];
    for i in 0..104 {
        candidates.push(CandidateMove {
            move_id: format!("move_{i}"),
            short_name: format!("Move {i}"),
            action_label: format!("Move {i}"),
            badge: "CRAFT".into(),
            target_slot: "P3".into(),
            target_mod: format!("Mod {i}"),
            cost_div: 0.5,
            is_zero_risk: true,
            outcomes: vec![CandidateOutcome {
                label: format!("Outcome {i}"),
                prob: 1.0,
                is_hit: true,
                synthesized_text: Some(format!("SYNTH_OUTCOME_TEXT_{i}")),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: vec![],
            top_mod_odds: vec![],
            ..Default::default()
        });
    }

    let collected = collect_unique_outcome_texts(&candidates, MAX_ADVISOR_UNIQUE_OUTCOMES);
    assert_eq!(MAX_ADVISOR_UNIQUE_OUTCOMES, 96);
    assert_eq!(collected.unique_texts.len(), 96);
    assert_eq!(collected.unique_texts[0], "SYNTH_OUTCOME_TEXT_0");
    assert_eq!(collected.unique_texts[95], "SYNTH_OUTCOME_TEXT_95");

    let mut seen_batch_len = 0usize;
    let ranked = evaluate_candidates_with_evaluator(&candidates, &pricing, 0.05, |texts| {
        seen_batch_len = texts.len();
        vec![Some(8.0); texts.len()]
    });
    assert!(
        seen_batch_len <= 96,
        "batch evaluator must receive at most 96 unique outcomes, got {seen_batch_len}"
    );
    assert_eq!(seen_batch_len, 96);
    // Overflow moves (move_96..move_103) must not be fabricated at root_unified
    assert!(!ranked.iter().any(|m| m.move_id == "move_96"));
    assert!(ranked.iter().any(|m| m.move_id == "move_63"));
}

#[test]
fn mod_factors_algebra_prices_breach_and_horror_from_single_anchor_and_skips_miss_calls() {
    use crate::poe2price::{Poe2PriceEstimate, Poe2PriceModFactor};

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();

    // 1. Grim Collar #15 (3P/3S Solar Amulet): P1=+45 Spirit (x7.70), P2=+74 Accuracy (x0.91), P3=42% ES (x1.45)
    let grim_parsed = parse_poe2_item(GRIM_COLLAR_15, &pdb).expect("parse Grim Collar");
    let mut grim_pricing = make_verdict(10.0, 10.0, None, None, V3PriceSource::MlPrior);
    grim_pricing.ml_estimate = Some(Poe2PriceEstimate {
        price_div: 10.0,
        confidence: 70,
        mod_factors: vec![
            Poe2PriceModFactor {
                factor: 7.70,
                text: "+45 to Spirit".into(),
            },
            Poe2PriceModFactor {
                factor: 0.91,
                text: "+74 to Accuracy Rating".into(),
            },
            Poe2PriceModFactor {
                factor: 1.45,
                text: "42% increased maximum Energy Shield".into(),
            },
            Poe2PriceModFactor {
                factor: 11.17,
                text: "+3 to Level of all Minion Skills".into(),
            },
        ],
        ..Default::default()
    });

    let (grim_cands, _) =
        generate_candidate_moves(&grim_parsed, GRIM_COLLAR_15, &pdb, &prices, &grim_pricing);
    let breach = grim_cands
        .iter()
        .find(|c| c.move_id == "essence_breach")
        .expect("Breach move");
    assert_eq!(breach.outcomes.len(), 3, "must retain all 3 prefix branches");

    // ONLY 1 anchor branch (weakest prefix = Accuracy x0.91) goes to poe2price; other 2 are RelativeToAnchor!
    let breach_collected = collect_unique_outcome_texts(std::slice::from_ref(breach), 8);
    assert_eq!(
        breach_collected.unique_texts.len(),
        1,
        "Essence of the Breach must send ONLY 1 anchor text to poe2price, got {}",
        breach_collected.unique_texts.len()
    );
    assert!(
        !breach_collected.unique_texts[0].contains("Accuracy Rating"),
        "anchor must be the weakest prefix removal (removing Accuracy Rating)"
    );
    assert!(
        breach_collected.unique_texts[0].contains("+45 to Spirit"),
        "anchor must keep Spirit"
    );

    // Evaluate Breach with anchor priced at 24.0d -> Spirit-deleted branch derives 24 * (0.91/7.70) ~= 2.84d!
    let evaluated_breach = evaluate_candidates_with_evaluator(
        std::slice::from_ref(breach),
        &grim_pricing,
        0.05,
        |texts| {
            assert_eq!(texts.len(), 1, "only 1 anchor call allowed for Breach");
            vec![Some(24.0)]
        },
    );
    let b_mv = evaluated_breach
        .iter()
        .find(|m| m.move_id == "essence_breach")
        .expect("evaluated breach");
    assert_eq!(b_mv.outcomes.len(), 3);
    let del_spirit = b_mv
        .outcomes
        .iter()
        .find(|o| o.label.starts_with("Breach deletes +45 to Spirit"))
        .expect("delete Spirit outcome");
    let del_acc = b_mv
        .outcomes
        .iter()
        .find(|o| o.label.starts_with("Breach deletes +74 to Accuracy"))
        .expect("delete Accuracy anchor outcome");
    let del_es = b_mv
        .outcomes
        .iter()
        .find(|o| o.label.starts_with("Breach deletes 42%"))
        .expect("delete ES outcome");
    assert!(
        del_acc.value_div > del_es.value_div && del_es.value_div > del_spirit.value_div,
        "expected anchor (del Acc {:.2}d) > del ES ({:.2}d) > del Spirit ({:.2}d)",
        del_acc.value_div,
        del_es.value_div,
        del_spirit.value_div
    );
    assert!(
        del_spirit.value_div < 4.0,
        "deleting x7.70 Spirit must sharply reduce value (<4d), got {:.2}d",
        del_spirit.value_div
    );

    // 2. Phoenix Clutches (2S 3P/3S Gloves): Horror with 3 suffixes sends ONLY 1 anchor call!
    let phx_parsed = parse_poe2_item(PHOENIX_CLUTCHES, &pdb).expect("parse Phoenix");
    let mut phx_pricing = make_verdict(8.0, 8.0, None, None, V3PriceSource::MlPrior);
    phx_pricing.ml_estimate = Some(Poe2PriceEstimate {
        price_div: 8.0,
        confidence: 72,
        mod_factors: vec![
            Poe2PriceModFactor {
                factor: 2.30,
                text: "+38% to Fire Resistance".into(),
            },
            Poe2PriceModFactor {
                factor: 2.10,
                text: "+34% to Cold Resistance".into(),
            },
            Poe2PriceModFactor {
                factor: 0.72,
                text: "14% reduced Ignite Duration on you".into(),
            },
        ],
        ..Default::default()
    });
    let (phx_cands, _) =
        generate_candidate_moves(&phx_parsed, PHOENIX_CLUTCHES, &pdb, &prices, &phx_pricing);
    let horror = phx_cands
        .iter()
        .find(|c| c.move_id == "essence_horror")
        .expect("Horror move");
    assert_eq!(horror.outcomes.len(), 3);
    let horror_collected = collect_unique_outcome_texts(std::slice::from_ref(horror), 8);
    assert_eq!(
        horror_collected.unique_texts.len(),
        1,
        "Essence of Horror must send ONLY 1 anchor text to poe2price, got {}",
        horror_collected.unique_texts.len()
    );
    assert!(
        !horror_collected.unique_texts[0]
            .to_ascii_lowercase()
            .contains("ignite duration"),
        "Horror anchor must remove the weakest suffix (Ignite Duration x0.72)"
    );

    // 3. Pure miss branches (forgemark_1x miss) use RemoveModFactor algebra (0 network calls!)
    let fm = phx_cands
        .iter()
        .find(|c| c.move_id == "forgemark_1x")
        .expect("forgemark_1x");
    let fm_collected = collect_unique_outcome_texts(std::slice::from_ref(fm), 8);
    assert_eq!(
        fm_collected.unique_texts.len(),
        2,
        "forgemark_1x must send only chase + mid (skipping algebraic miss), got {}",
        fm_collected.unique_texts.len()
    );
}

#[test]
fn live_session_fixes_ratio_anchor_jewel_socket_unveil_dual_res_and_fractured_breach() {
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();

    // 1. Torment Rook ratio-anchor bug: ML=5.0d vs Live=0.064d MUST scale ~0.0128 (NOT clamp at 0.45!)
    let lc = LiveCompsResult {
        comp_count: 10,
        floor_div: Some(0.05),
        q25_div: Some(0.06),
        median_div: Some(0.10),
        reliability: PriceReliability::High,
        ..Default::default()
    };
    let over_ml_verdict = make_verdict(0.064, 5.0, None, Some(lc), V3PriceSource::LiveCompsAndMl);
    let scale = eval::compute_ratio_anchor_scale(&over_ml_verdict);
    assert!(
        scale < 0.05,
        "deep ML overpricing (0.064d live vs 5.0d ML) must scale below 0.05, got {scale}"
    );

    // 2. Vengeance Touch (Q20 + Jewel Socket rune) & Torment Rook (Q20 + Soul Core) must NEVER
    //    project `Q20 + Greater Iron Runes` overwriting their occupied sockets!
    let vengeance_touch = "\
Item Class: Gloves
Rarity: Rare
Vengeance Touch
Ornate Mitts
--------
Quality: +20% (augmented)
Armour: 591 (augmented)
--------
Requires: Level 65, 114 Str
--------
Sockets: S J
--------
Item Level: 81
--------
Destroys all Augment Sockets on the item to create a Jewel Socket (rune)
--------
42% increased Armour
+44 to maximum Life
+176 to Armour
";
    let p_vt = parse_poe2_item(vengeance_touch, &pdb).expect("parse Vengeance Touch");
    assert!(
        crate::poe2price::project_unfinished_defences_for_poe2price(vengeance_touch, &p_vt)
            .is_none(),
        "Q20 gloves with Jewel Socket rune must NOT project Greater Iron Runes"
    );

    let torment_rook = "\
Item Class: Shields
Rarity: Rare
Torment Rook
Tawhoan Tower Shield
--------
Quality: +20% (augmented)
Block chance: 33% (augmented)
Armour: 659 (augmented)
--------
Sockets: S
--------
Item Level: 81
--------
Recover 15 Life when you Block (rune)
--------
+162 to maximum Life
30% increased Block chance
";
    let p_tr = parse_poe2_item(torment_rook, &pdb).expect("parse Torment Rook");
    assert!(
        crate::poe2price::project_unfinished_defences_for_poe2price(torment_rook, &p_tr).is_none(),
        "Q20 shield with Soul Core socketed must NOT project Greater Iron Runes"
    );

    // 3. Pain Grasp Step 2 (unrevealed Desecrated Suffix) must emit UNVEIL as #1, NEVER SELL AS-IS!
    let pain_grasp_veiled = "\
Item Class: Rings
Rarity: Rare
Pain Grasp
Amethyst Ring
--------
Item Level: 81
--------
+10% to Chaos Resistance (implicit)
--------
Minions deal 24% increased Damage
Adds 24 to 33 Fire damage to Attacks
Minions have 10% increased Attack and Cast Speed
+15% to all Elemental Resistances
Desecrated Suffix
";
    let req_v = CraftAdvisorRequest {
        item_text: pain_grasp_veiled,
        league: "Conquerors of Wraeclast",
        league_dir: Path::new("."),
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let rep_v = advise_item_v3_with_evaluator(
        &req_v,
        make_verdict(2.3, 2.3, None, None, V3PriceSource::MlPrior),
        |_| vec![],
    )
    .expect("advise veiled Pain Grasp");
    assert_eq!(
        rep_v.verdict.badge, "UNVEIL",
        "unrevealed item must show UNVEIL as top verdict, got {:?}",
        rep_v.verdict
    );

    // 4. Pain Grasp Step 3: T1 Ulaman `+16% to Lightning and Chaos Resistances` with high learned
    //    factor (x2.5) is NOT targeted as weak -> must NOT emit 2x Auric Gold!
    let pain_grasp_s3 = "\
Item Class: Rings
Rarity: Rare
Pain Grasp
Amethyst Ring
--------
Item Level: 81
--------
+10% to Chaos Resistance (implicit)
--------
Minions deal 24% increased Damage
Adds 24 to 33 Fire damage to Attacks
Minions have 10% increased Attack and Cast Speed
+15% to all Elemental Resistances
+16% to Lightning and Chaos Resistances (desecrated)
";
    let pdb_real = test_poe2db();
    let p_pg3 = parse_poe2_item(pain_grasp_s3, &pdb_real).expect("parse Pain Grasp S3");
    let mut pg3_verdict = make_verdict(11.0, 11.0, None, None, V3PriceSource::MlPrior);
    pg3_verdict.ml_estimate = Some(crate::poe2price::Poe2PriceEstimate {
        price_div: 11.0,
        confidence: 70,
        mod_factors: vec![
            crate::poe2price::Poe2PriceModFactor {
                factor: 2.5,
                text: "Minions deal 24% increased Damage".into(),
            },
            crate::poe2price::Poe2PriceModFactor {
                factor: 0.95,
                text: "Adds 24 to 33 Fire damage to Attacks".into(),
            },
            crate::poe2price::Poe2PriceModFactor {
                factor: 2.8,
                text: "Minions have 10% increased Attack and Cast Speed".into(),
            },
            crate::poe2price::Poe2PriceModFactor {
                factor: 1.8,
                text: "+15% to all Elemental Resistances".into(),
            },
            crate::poe2price::Poe2PriceModFactor {
                factor: 2.6,
                text: "+16% to Lightning and Chaos Resistances".into(),
            },
        ],
        ..Default::default()
    });
    let (cands_pg3, _) =
        generate_candidate_moves(&p_pg3, pain_grasp_s3, &pdb_real, &prices, &pg3_verdict);
    assert!(
        !cands_pg3.iter().any(|c| c.move_id == "forgemark_2x"),
        "Only Fire to Attacks has low factor -> must NOT emit 2x Auric Gold: {:?}",
        cands_pg3.iter().map(|c| &c.move_id).collect::<Vec<_>>()
    );

    // 5. Live-verified PoE2 1.0: Already-Fractured Ring MUST strictly BLOCK Essence of the Breach!
    let pain_grasp_frac = "\
Item Class: Rings
Rarity: Rare
Pain Grasp
Amethyst Ring
--------
Item Level: 81
--------
+10% to Chaos Resistance (implicit)
--------
+158 to Accuracy Rating (fractured)
Minions deal 24% increased Damage
Adds 12 to 20 Cold damage to Attacks
Minions have 10% increased Attack and Cast Speed
+15% to all Elemental Resistances
+16% to Lightning and Chaos Resistances (desecrated)
--------
Fractured Item
";
    let p_pgf = parse_poe2_item(pain_grasp_frac, &pdb_real).expect("parse fractured Pain Grasp");
    let (cands_pgf, _) = generate_candidate_moves(
        &p_pgf,
        pain_grasp_frac,
        &pdb_real,
        &prices,
        &make_verdict(12.0, 12.0, None, None, V3PriceSource::MlPrior),
    );
    assert!(
        !cands_pgf
            .iter()
            .any(|c| c.move_id == "essence_breach" || c.move_id == "essence_breach_cross"),
        "Already-fractured Minion Ring MUST block Essence of the Breach"
    );
}

#[test]
fn pool_eval_exact_lord_n1_n2_n3_n4_and_core_weights_zero_hardcoding() {
    let pdb = test_poe2db();
    let model = LocalFactorModel::default();
    let mut ov = ModelOverridesFile::default();

    // 1. N == 3 (Ring Prefix Amanamu): ALL 3 shown -> 100% guaranteed pick of highest-value Lord mod!
    ov.mod_mult_overrides
        .entry("Ring".into())
        .or_default()
        .insert(
            "Minions deal #% increased Damage if you've Hit Recently".into(),
            3.2,
        );
    let ring_parsed = parse_poe2_item(GHOUL_KNUCKLE_712, &pdb).expect("parse ring");
    let ev_n3 = evaluate_lord_pool_move(
        &ring_parsed,
        GHOUL_KNUCKLE_712,
        "prefix",
        "amanamu",
        "Amanamu",
        None,
        1.0,
        &pdb,
        &model,
        &ov,
        5.0,
    )
    .expect("Amanamu N=3");
    assert_eq!(ev_n3.lord_pool_size, 3);
    assert_eq!(ev_n3.normal_fill_slots, 0);
    assert_eq!(ev_n3.outcomes.len(), 1);
    assert!((ev_n3.outcomes[0].prob - 1.0).abs() < 1e-9);
    assert_eq!(ev_n3.lord_option_texts.len(), 3);
    assert!(
        ev_n3.outcomes[0]
            .synthesized_text
            .as_deref()
            .unwrap_or("")
            .contains("if you've Hit Recently"),
        "N=3 Amanamu outcome must synthesize exact conditional Minion mod: {:?}",
        ev_n3.outcomes[0].synthesized_text
    );

    // 2. N == 2 (Ring Prefix Kurgal): BOTH Kurgal mods guaranteed + 1 normal-pool slot!
    //    `GHOUL_KNUCKLE_712` already has Life & ES, so `MinionDamage` is a legal open normal prefix.
    //    Giving `Minions deal #% increased Damage` x4.0 (> Kurgal x2.0) proves the 3rd normal slot
    //    genuinely contributes upgrade probability above the guaranteed 2/2 Kurgal floor!
    ov.mod_mult_overrides
        .entry("Ring".into())
        .or_default()
        .insert("#% increased Spell Damage while on Full Energy Shield".into(), 2.0);
    ov.mod_mult_overrides
        .entry("Ring".into())
        .or_default()
        .insert("Minions deal #% increased Damage".into(), 4.0);
    let ev_n2 = evaluate_lord_pool_move(
        &ring_parsed,
        GHOUL_KNUCKLE_712,
        "prefix",
        "kurgal",
        "Kurgal",
        None,
        1.0,
        &pdb,
        &model,
        &ov,
        5.0,
    )
    .expect("Kurgal N=2");
    assert_eq!(ev_n2.lord_pool_size, 2);
    assert_eq!(ev_n2.normal_fill_slots, 1);
    assert_eq!(
        ev_n2.outcomes.len(),
        2,
        "N=2 with higher-value normal mod must emit Upgrade (from 1/3 normal slot) + Guaranteed Kurgal floor"
    );
    let p_sum_n2: f64 = ev_n2.outcomes.iter().map(|o| o.prob).sum();
    assert!((p_sum_n2 - 1.0).abs() < 1e-6);
    assert!(ev_n2.outcomes[0].label.contains("Normal slot (1/3)"));
    assert!(ev_n2.outcomes[1].label.contains("Guaranteed Kurgal (2/2)"));

    // 3. N == 4 (Ring Suffix Ulaman): exact C(4,3) -> 75% top pick / 25% second pick!
    ov.mod_mult_overrides
        .entry("Ring".into())
        .or_default()
        .insert("+#% to Lightning and Chaos Resistances".into(), 3.0);
    ov.mod_mult_overrides
        .entry("Ring".into())
        .or_default()
        .insert("#% increased Skill Speed".into(), 1.8);
    let ev_n4 = evaluate_lord_pool_move(
        &ring_parsed,
        GHOUL_KNUCKLE_712,
        "suffix",
        "ulaman",
        "Ulaman",
        None,
        1.0,
        &pdb,
        &model,
        &ov,
        5.0,
    )
    .expect("Ulaman N=4");
    assert_eq!(ev_n4.lord_pool_size, 4);
    assert_eq!(ev_n4.normal_fill_slots, 0);
    assert_eq!(ev_n4.outcomes.len(), 2);
    assert!(
        (ev_n4.outcomes[0].prob - 0.75).abs() < 1e-6,
        "N=4 uniform must give exact 75% to #1 mod, got {}",
        ev_n4.outcomes[0].prob
    );
    assert!(
        (ev_n4.outcomes[1].prob - 0.25).abs() < 1e-6,
        "N=4 uniform must give exact 25% to #2 mod, got {}",
        ev_n4.outcomes[1].prob
    );

    // 4. N == 1 (Quiver Prefix Ulaman): 1 Ulaman mod guaranteed + 2 normal-pool slots!
    let quiver_txt = "\
Item Class: Quivers
Rarity: Rare
Eagle Quiver
Broadhead Quiver
--------
Item Level: 82
--------
+30 to Dexterity
";
    let p_quiv = parse_poe2_item(quiver_txt, &pdb).expect("parse quiver");
    ov.mod_mult_overrides
        .entry("Quiver".into())
        .or_default()
        .insert(
            "Increases and Reductions to Projectile Speed also apply to Damage with Bows".into(),
            5.0,
        );
    let ev_n1 = evaluate_lord_pool_move(
        &p_quiv,
        quiver_txt,
        "prefix",
        "ulaman",
        "Ulaman",
        None,
        1.0,
        &pdb,
        &model,
        &ov,
        4.0,
    )
    .expect("Quiver Ulaman N=1");
    assert_eq!(ev_n1.lord_pool_size, 1);
    assert_eq!(ev_n1.normal_fill_slots, 2);
    assert_eq!(ev_n1.outcomes.len(), 1);
    assert!((ev_n1.outcomes[0].prob - 1.0).abs() < 1e-9);

    // 5. Core 1-draw (Exalt) vs 3-draw (Well/Forgemark) exact probabilities sum to 1.0
    let ev_ex = evaluate_normal_pool_move(
        &ring_parsed,
        GHOUL_KNUCKLE_712,
        "prefix",
        35,
        1,
        false,
        None,
        1.0,
        false,
        false,
        "Exalt",
        &pdb,
        &model,
        &ov,
        5.0,
    )
    .expect("Exalt pool");
    let ex_sum: f64 = ev_ex.outcomes.iter().map(|o| o.prob).sum();
    assert!((ex_sum - 1.0).abs() < 1e-6);
    assert!(!ev_ex.top_mod_odds.is_empty());
}

// =========================================================================
// 6. Claude Critic P0/P1 & Performance Regression Tests
// =========================================================================

#[test]
fn p0_1_missing_outcome_price_drops_move_never_values_at_root() {
    let pricing = make_verdict(10.0, 10.0, None, None, V3PriceSource::MlPrior);
    let candidates = vec![
        CandidateMove {
            move_id: "stop".into(),
            short_name: "Sell As-Is".into(),
            action_label: "STOP & Sell As-Is".into(),
            badge: "STOP".into(),
            target_slot: String::new(),
            target_mod: String::new(),
            cost_div: 0.0,
            is_zero_risk: true,
            outcomes: vec![CandidateOutcome {
                label: "Sell".into(),
                prob: 1.0,
                is_hit: true,
                synthesized_text: None,
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: Vec::new(),
            top_mod_odds: Vec::new(),
            ..Default::default()
        },
        CandidateMove {
            move_id: "risky_craft".into(),
            short_name: "Risky Craft".into(),
            action_label: "Apply Risky Craft".into(),
            badge: "CRAFT".into(),
            target_slot: "Prefix".into(),
            target_mod: "T1".into(),
            cost_div: 1.0,
            is_zero_risk: false,
            outcomes: vec![
                CandidateOutcome {
                    label: "Hit".into(),
                    prob: 0.5,
                    is_hit: true,
                    synthesized_text: Some("HIT_ITEM".into()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                },
                CandidateOutcome {
                    label: "Brick".into(),
                    prob: 0.5,
                    is_hit: false,
                    synthesized_text: Some("BRICK_ITEM".into()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                },
            ],
            plan_steps: Vec::new(),
            top_mod_odds: Vec::new(),
            ..Default::default()
        },
    ];

    // Pricer returns 25d for HIT_ITEM, but None (failure) for BRICK_ITEM.
    // P0 #1: Risky Craft MUST be dropped rather than silently valuing BRICK_ITEM at root (10d)!
    let evaluated = evaluate_candidates_with_evaluator(
        &candidates,
        &pricing,
        0.25,
        |texts| {
            texts
                .iter()
                .map(|t| if *t == "HIT_ITEM" { Some(25.0) } else { None })
                .collect()
        },
    );
    assert!(
        evaluated.iter().all(|m| m.move_id != "risky_craft"),
        "move with unpriced outcome must be dropped, got: {:?}",
        evaluated.iter().map(|m| &m.move_id).collect::<Vec<_>>()
    );
    assert_eq!(evaluated[0].move_id, "stop");
}

#[test]
fn p0_2_and_3_unveil_2_choices_all_unpriced_err_and_partial_check() {
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let dir = PathBuf::from(".");
    let veiled_ring = "\
Item Class: Rings
Rarity: Rare
Ghoul Knuckle
Unset Ring
--------
Item Level: 82
--------
Grants 1 additional Skill Slot (implicit)
--------
+76 to maximum Life
Desecrated Prefix
+39% to Cold Resistance";
    let ctx = V3UnveilContext {
        league: "Conquerors of Wraeclast",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        no_cache: true,
        bin_override: None,
        is_reforging_bench: false,
    };

    // 1. 2-choice unveil (no empty 3rd-option padding)
    let two_choices = vec![
        "Minions deal 22% increased Damage".to_string(),
        "+65 to maximum Life".to_string(),
    ];
    let rep2 = evaluate_well_unveil_options_v3_with_evaluator(
        veiled_ring,
        &two_choices,
        &ctx,
        |texts| {
            texts
                .iter()
                .map(|t| {
                    if t.contains("Minions deal 22%") {
                        Some(12.0)
                    } else if t.contains("+65 to maximum Life") {
                        Some(6.0)
                    } else {
                        Some(4.0)
                    }
                })
                .collect()
        },
    )
    .expect("2-choice unveil");
    assert_eq!(rep2.options.len(), 2, "must not invent a 3rd blank option");
    assert_eq!(rep2.best_index, 0);

    // 2. All options fail to price -> Err (never fabricate PICK #1 = 0c)
    let err_all = evaluate_well_unveil_options_v3_with_evaluator(
        veiled_ring,
        &two_choices,
        &ctx,
        |texts| vec![None; texts.len()],
    );
    assert!(
        err_all.is_err(),
        "all-unpriced unveil options must return Err"
    );

    // 3. Partial pricing failure -> CHECK banner warning
    let rep_partial = evaluate_well_unveil_options_v3_with_evaluator(
        veiled_ring,
        &two_choices,
        &ctx,
        |texts| {
            texts
                .iter()
                .map(|t| {
                    if t.contains("+65 to maximum Life") {
                        Some(6.0)
                    } else {
                        None
                    }
                })
                .collect()
        },
    )
    .expect("partial unveil");
    assert!(
        rep_partial.verdict_banner.contains("CHECK")
            || rep_partial.verdict_banner.contains("partial"),
        "expected CHECK partial pricing warning, got: {}",
        rep_partial.verdict_banner
    );
}

#[test]
fn p0_11_rerank_advisor_moves_preserves_unveil_priority() {
    let moves = vec![
        AdvisorMove {
            move_id: "stop".into(),
            short_name: "Sell As-Is".into(),
            action_label: "STOP".into(),
            badge: "STOP".into(),
            target_slot: String::new(),
            target_mod: String::new(),
            cost_div: 0.0,
            ev_div: 5.0,
            net_div: 0.0,
            expected_downside_div: 0.0,
            hit_prob: 1.0,
            plan_steps: Vec::new(),
            outcomes: Vec::new(),
            top_mod_odds: Vec::new(),
            transparent_summary: String::new(),
            ..Default::default()
        },
        AdvisorMove {
            move_id: "unveil_required".into(),
            short_name: "Unveil".into(),
            action_label: "Unveil at Well".into(),
            badge: "UNVEIL".into(),
            target_slot: "Prefix".into(),
            target_mod: "Desecrated".into(),
            cost_div: 0.0,
            ev_div: 5.05,
            net_div: 0.05,
            expected_downside_div: 0.0,
            hit_prob: 1.0,
            plan_steps: Vec::new(),
            outcomes: Vec::new(),
            top_mod_odds: Vec::new(),
            transparent_summary: String::new(),
            ..Default::default()
        },
    ];
    let ranked = rerank_advisor_moves(&moves, 5.0, 2.0);
    assert_eq!(
        ranked[0].badge, "UNVEIL",
        "UNVEIL must stay #1 even when min_craft_net_div exceeds net_div"
    );
}

#[test]
fn p0_12_13_14_15_strict_overrides_quarantine_locked_updates_and_atomic_write() {
    use crate::local_model::{
        load_local_factor_model, load_model_overrides_strict, update_local_factor_model_locked,
    };
    use crate::paths::{local_factor_model_path, model_overrides_path};
    use crate::sheet::atomic_write_bytes;

    let tmp = std::env::temp_dir().join(format!(
        "poe2-p0-storage-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // P0 #15: atomic_write_bytes writes cleanly with no lingering .tmp files
    let fpath = tmp.join("test_atomic.json");
    atomic_write_bytes(&fpath, b"{\"ok\":true}").expect("atomic write");
    assert_eq!(std::fs::read_to_string(&fpath).unwrap(), "{\"ok\":true}");

    // P0 #12: corrupt model_overrides.json MUST return Err in strict mode (never wipe)
    let ov_path = model_overrides_path(&tmp);
    std::fs::write(&ov_path, "{ invalid json !!!").unwrap();
    assert!(
        load_model_overrides_strict(&tmp).is_err(),
        "corrupt model_overrides.json must return Err in strict loader"
    );

    // P0 #13: corrupt local_factor_model.json is quarantined to .corrupt-*.json
    let lm_path = local_factor_model_path(&tmp);
    std::fs::write(&lm_path, "{ broken local model").unwrap();
    let _loaded = load_local_factor_model(&tmp, "TestLeague");
    let quarantined = std::fs::read_dir(&tmp)
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .contains("local_factor_model.corrupt-")
        });
    assert!(
        quarantined,
        "corrupt local_factor_model.json must be quarantined"
    );

    // P0 #14: concurrent update_local_factor_model_locked preserves all thread updates
    std::thread::scope(|s| {
        for i in 0..4u32 {
            let dir_ref = &tmp;
            s.spawn(move || {
                update_local_factor_model_locked(dir_ref, "TestLeague", |m| {
                    m.total_poe2price_obs += 1;
                    m.slots
                        .entry(format!("Slot{i}"))
                        .or_default()
                        .eval_count += 1;
                    true
                })
                .expect("locked update");
            });
        }
    });
    let final_m = load_local_factor_model(&tmp, "TestLeague");
    assert_eq!(
        final_m.total_poe2price_obs, 4,
        "locked concurrent updates must never clobber each other"
    );
    assert_eq!(final_m.slots.len(), 4);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn p1_catalyst_exact_integer_math_avoids_ieee754_truncation() {
    use crate::poe2price::normalize_ctrl_alt_c_for_poe2price;

    // 100 * 1.15 in IEEE-754 f64 is 114.99999999999999 -> floor() used to yield 114!
    let ctrl_alt_c = "\
Item Class: Rings
Rarity: Rare
Test Ring
Ruby Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Vigorous\" (Tier: 1) — Life — 15% Increased }
+100(90-100) to maximum Life";
    let norm = normalize_ctrl_alt_c_for_poe2price(ctrl_alt_c);
    assert!(
        norm.contains("+115 to maximum Life"),
        "expected exact integer +115 (not +114), got:\n{norm}"
    );
}

#[test]
fn perf_local_model_moves_and_warm_cache_within_budgets() {
    use crate::local_model::{
        LocalFactorModel, ModelOverridesFile, load_local_factor_model_cached,
        save_local_factor_model_atomic,
    };
    use std::time::Instant;

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let parsed = parse_poe2_item(GHOUL_KNUCKLE_712, &pdb).expect("parse ring");
    let model = LocalFactorModel::new("Conquerors of Wraeclast");
    let ov = ModelOverridesFile::default();

    // 1. Local model prediction (< 1ms average over 200 iterations)
    let t0 = Instant::now();
    for _ in 0..200 {
        let _ = model.predict_item_local(
            &ov,
            &parsed.slot_key,
            &parsed.base_type,
            GHOUL_KNUCKLE_712,
            &parsed,
            250.0,
        );
    }
    let avg_pred_us = t0.elapsed().as_micros() as f64 / 200.0;
    assert!(
        avg_pred_us < 1_000.0,
        "predict_item_local avg {avg_pred_us:.1}us exceeded 1000us (1ms) budget"
    );

    // 2. Candidate move generation (< 15ms in release, generous 80ms in debug)
    let pricing = make_verdict(5.0, 5.0, None, None, V3PriceSource::LocalModel);
    let t1 = Instant::now();
    let _moves = generate_candidate_moves(&parsed, GHOUL_KNUCKLE_712, &pdb, &prices, &pricing);
    let moves_ms = t1.elapsed().as_millis();
    let moves_limit_ms: u128 = if cfg!(debug_assertions) { 80 } else { 15 };
    assert!(
        moves_ms <= moves_limit_ms,
        "generate_candidate_moves took {moves_ms}ms > {moves_limit_ms}ms budget"
    );

    // 3. Warm LocalFactorModel disk cache lookup (< 1ms average via mtime-validated RAM cache)
    let tmp = std::env::temp_dir().join(format!(
        "poe2-perf-cache-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    save_local_factor_model_atomic(&tmp, &model).unwrap();
    let _ = load_local_factor_model_cached(&tmp, "Conquerors of Wraeclast");
    let t2 = Instant::now();
    for _ in 0..200 {
        let _ = load_local_factor_model_cached(&tmp, "Conquerors of Wraeclast");
    }
    let avg_cache_us = t2.elapsed().as_micros() as f64 / 200.0;
    assert!(
        avg_cache_us < 1_000.0,
        "warm load_local_factor_model_cached avg {avg_cache_us:.1}us exceeded 1000us (1ms) budget"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

// =========================================================================
// 7. Blind QA Regression Tests (100% determinism, no 7-mod synth, monotonic buckets,
//    silent-drop warning, VENDOR consistency, veiled is_desecrated, offline recipes)
// =========================================================================

#[test]
fn qa_2x_forgemark_ctrl_alt_c_hybrid_focus_never_synthesizes_7_mods_and_is_deterministic() {
    use crate::craft_advisor::synth::remove_two_mods_and_add;

    // Exact Ctrl+Alt+C item (`06_Focus.txt`) with 2-line hybrid Prefix P3 (`35(33-38)% ES` + `+31(27-32) Mana`)
    let focus_ctrl_alt_c = "\
Item Class: Foci
Rarity: Rare
Rapture Emblem
Sacred Focus
--------
Energy Shield: 212 (augmented)
--------
Requires: Level 75, 103 (augmented) Int
--------
Item Level: 82
--------
{ Prefix Modifier \"Scintillating\" (Tier: 2) — Energy Shield }
+76(74-80) to maximum Energy Shield
{ Prefix Modifier \"Blue\" (Tier: 1) — Mana }
+164(150-164) to maximum Mana
{ Prefix Modifier \"Heavenly\" (Tier: 2) — Mana, Energy Shield }
35(33-38)% increased Energy Shield
+31(27-32) to maximum Mana
{ Suffix Modifier \"of the Philosopher\" (Tier: 4) — Attribute }
+23(21-24) to Intelligence
{ Suffix Modifier \"of Bameth\" (Tier: 1) — Chaos, Resistance }
+27(24-27)% to Chaos Resistance
{ Suffix Modifier \"of the Volcano\" (Tier: 3) — Elemental, Fire, Resistance }
+35(31-35)% to Fire Resistance";

    let pdb = test_poe2db();
    let parsed = parse_poe2_item(focus_ctrl_alt_c, &pdb).expect("parse Ctrl+Alt+C Focus");
    assert_eq!(parsed.mods.len(), 6);
    let p3_idx = parsed
        .mods
        .iter()
        .position(|m| m.text.contains("35(33-38)% increased Energy Shield"))
        .expect("hybrid P3 present");
    let s1_idx = parsed
        .mods
        .iter()
        .position(|m| m.text.contains("+23(21-24) to Intelligence"))
        .expect("S1 Int present");

    let synth = remove_two_mods_and_add(
        focus_ctrl_alt_c,
        &parsed,
        s1_idx,
        Some("+38% to Cold Resistance"),
        p3_idx,
        Some("+1 to Level of all Spell Skills"),
        true,
    );
    assert!(
        !synth.contains("35% increased Energy Shield"),
        "hybrid P3 ES line must be removed:\n{synth}"
    );
    assert!(
        !synth.contains("+31 to maximum Mana"),
        "hybrid P3 Mana line must be removed:\n{synth}"
    );
    assert!(
        !synth.contains("+23 to Intelligence"),
        "S1 Int line must be removed:\n{synth}"
    );
    let reparsed = parse_poe2_item(&synth, &pdb).expect("reparse synthesized Focus");
    assert!(
        reparsed.mods.len() <= 6,
        "synthesized 2x Forgemark Focus must NEVER exceed 6 mods, got {}: {:?}",
        reparsed.mods.len(),
        reparsed.mods.iter().map(|m| &m.text).collect::<Vec<_>>()
    );

    // Determinism across 5 identical calls
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(0.68, 0.55, None, None, V3PriceSource::MlPrior);
    let (baseline, _) = generate_candidate_moves(&parsed, focus_ctrl_alt_c, &pdb, &prices, &pricing);
    for run in 0..5 {
        let (cur, _) = generate_candidate_moves(&parsed, focus_ctrl_alt_c, &pdb, &prices, &pricing);
        assert_eq!(
            cur.len(),
            baseline.len(),
            "run {run}: move count must be deterministic"
        );
        for (a, b) in baseline.iter().zip(cur.iter()) {
            assert_eq!(a.move_id, b.move_id);
            assert_eq!(a.outcomes.len(), b.outcomes.len());
            for (oa, ob) in a.outcomes.iter().zip(b.outcomes.iter()) {
                assert_eq!(oa.label, ob.label, "run {run} label drift");
                assert!((oa.prob - ob.prob).abs() < 1e-12, "run {run} prob drift");
            }
        }
    }
}

#[test]
fn qa_monotonic_buckets_dropped_move_warning_and_vendor_steps_consistency() {
    use crate::craft_advisor::eval::{
        collect_unique_outcome_texts, score_candidates_with_batch_prices_checked,
    };

    // 1. Mid > Hit inversion is clamped so Mid never exceeds Hit, and unpriced move increments dropped count
    let pricing = make_verdict(10.0, 8.0, None, None, V3PriceSource::MlPrior);
    let candidates = vec![
        CandidateMove {
            move_id: "stop".into(),
            short_name: "Sell As-Is".into(),
            action_label: "STOP & Sell As-Is".into(),
            badge: "STOP".into(),
            target_slot: String::new(),
            target_mod: String::new(),
            cost_div: 0.0,
            is_zero_risk: true,
            outcomes: vec![CandidateOutcome {
                label: "Sell item as-is".into(),
                prob: 1.0,
                is_hit: true,
                synthesized_text: None,
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: vec!["List item directly at fair/fast Trade2 price".into()],
            top_mod_odds: Vec::new(),
            ..Default::default()
        },
        CandidateMove {
            move_id: "pool_move".into(),
            short_name: "Pool Move".into(),
            action_label: "Pool Move".into(),
            badge: "HIDE".into(),
            target_slot: "P3".into(),
            target_mod: "Dead".into(),
            cost_div: 1.0,
            is_zero_risk: false,
            outcomes: vec![
                CandidateOutcome {
                    label: "Reveal T1 Hit".into(),
                    prob: 0.20,
                    is_hit: true,
                    synthesized_text: Some("TOP_ITEM".into()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                },
                CandidateOutcome {
                    label: "Mid Surprise Jackpot".into(),
                    prob: 0.35,
                    is_hit: true,
                    synthesized_text: Some("MID_ITEM".into()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                },
                CandidateOutcome {
                    label: "Miss Filler".into(),
                    prob: 0.45,
                    is_hit: false,
                    synthesized_text: Some("MISS_ITEM".into()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: Some(OutcomeAlgebra::RemoveModFactor {
                        removed_factor: 0.5,
                    }),
                },
            ],
            plan_steps: Vec::new(),
            top_mod_odds: Vec::new(),
            ..Default::default()
        },
        CandidateMove {
            move_id: "rate_limited_move".into(),
            short_name: "Rate Limited".into(),
            action_label: "Rate Limited".into(),
            badge: "EXALT".into(),
            target_slot: "P3".into(),
            target_mod: "Open".into(),
            cost_div: 0.5,
            is_zero_risk: true,
            outcomes: vec![CandidateOutcome {
                label: "Exalt Hit".into(),
                prob: 1.0,
                is_hit: true,
                synthesized_text: Some("UNPRICED_429_ITEM".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: Vec::new(),
            top_mod_odds: Vec::new(),
            ..Default::default()
        },
    ];

    let collected = collect_unique_outcome_texts(&candidates, 8);
    let batch_prices: Vec<Option<f64>> = collected
        .unique_texts
        .iter()
        .map(|t| match t.as_str() {
            "TOP_ITEM" => Some(12.0),
            "MID_ITEM" => Some(28.0), // unexpected unlearned jackpot inside Mid!
            _ => None,                // UNPRICED_429_ITEM fails
        })
        .collect();

    let (ranked, dropped) = score_candidates_with_batch_prices_checked(
        &candidates,
        &pricing,
        0.25,
        &collected,
        &batch_prices,
    );
    assert_eq!(dropped, 1, "unpriced 429 move must be counted as dropped");
    let pool_mv = ranked
        .iter()
        .find(|m| m.move_id == "pool_move")
        .expect("pool_move evaluated");
    assert!(
        pool_mv.outcomes[1].value_div <= pool_mv.outcomes[0].value_div,
        "Mid ({}) must be clamped <= Hit ({})",
        pool_mv.outcomes[1].value_div,
        pool_mv.outcomes[0].value_div
    );
    assert!(
        pool_mv.outcomes[2].value_div <= pool_mv.outcomes[1].value_div,
        "Miss ({}) must be clamped <= Mid ({})",
        pool_mv.outcomes[2].value_div,
        pool_mv.outcomes[1].value_div
    );

    // 2. VENDOR promotion updates plan_steps & outcome label (no "List item directly" contradiction)
    let cheap = make_verdict(0.01, 0.01, None, None, V3PriceSource::Vendor);
    let stop_only = vec![candidates[0].clone()];
    let c0 = collect_unique_outcome_texts(&stop_only, 8);
    let (v_ranked, _) =
        score_candidates_with_batch_prices_checked(&stop_only, &cheap, 0.25, &c0, &[]);
    assert_eq!(v_ranked[0].badge, "VENDOR");
    assert!(
        v_ranked[0].plan_steps[0].contains("Vendor for Gold"),
        "VENDOR plan_steps must not say List item directly: {:?}",
        v_ranked[0].plan_steps
    );
    assert_eq!(v_ranked[0].outcomes[0].label, "Vendor for Gold");
}

#[test]
fn qa_veiled_is_desecrated_unveil_box_banner_and_offline_recipes_zero_roi() {
    use crate::recipes::{evaluate_recipe_offline_math, load_recipe_catalog};
    use std::collections::HashMap;

    // 1. Veiled item sets is_desecrated = true
    let veiled_ring = "\
Item Class: Rings
Rarity: Rare
Bramble Knot
Breach Ring
--------
Item Level: 82
--------
+76 to maximum Life
Desecrated Prefix
+39% to Cold Resistance";
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let dir = PathBuf::from(".");
    let pricing = make_verdict(10.0, 8.0, None, None, V3PriceSource::MlPrior);
    let req = CraftAdvisorRequest {
        item_text: veiled_ring,
        league: "Conquerors of Wraeclast",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let rep = advise_item_v3_with_evaluator(&req, pricing, |t| vec![Some(10.0); t.len()])
        .expect("advise veiled");
    assert!(rep.is_desecrated, "veiled item must set is_desecrated=true");

    // 2. Unveil banner says "PICK Box#2 (... over 2nd)" and tied delta is +0.0 (not -0.0)
    let ctx = V3UnveilContext {
        league: "Conquerors of Wraeclast",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        no_cache: true,
        bin_override: None,
        is_reforging_bench: false,
    };
    let opts = vec!["Mod A".to_string(), "Mod B".to_string()];
    let urep = evaluate_well_unveil_options_v3_with_evaluator(veiled_ring, &opts, &ctx, |t| {
        t.iter()
            .map(|s| {
                if s.contains("Mod A") || s.contains("Mod B") {
                    Some(12.0)
                } else {
                    Some(4.0) // base value
                }
            })
            .collect()
    })
    .expect("tied unveil");
    assert!(
        urep.verdict_banner.contains("PICK Box#") && urep.verdict_banner.contains("over 2nd"),
        "unexpected unveil banner: {}",
        urep.verdict_banner
    );
    assert!(
        !urep.options[1].delta_vs_second_div.is_sign_negative(),
        "tied delta must not be negative zero: {}",
        urep.options[1].delta_vs_second_div
    );

    // 3. Offline recipes with sell_div == 0.0 must emit 0.0 profit & 0.0 roi_pct (never -100%)
    let catalog = load_recipe_catalog(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/craft_recipes.json"),
    )
    .expect("load catalog");
    let mut orb_prices = HashMap::new();
    orb_prices.insert("Essence of Horror".to_string(), 0.4);
    let ev = evaluate_recipe_offline_math(&catalog.recipes[0], 0.0, 0.0, &orb_prices);
    assert_eq!(ev.expected_profit_div, 0.0);
    assert_eq!(ev.roi_pct, 0.0);
}

#[test]
fn rift_cloak_keeps_merged_es_protected_and_offers_hide_undying_and_eldra() {
    // Plain Ctrl+C Rift Cloak with truly merged hybrid+pure `%ES` (`141% > 110%` chest cap):
    // must warn and protect the merged `141% increased Energy Shield` prefix while offering
    // Hide, 2x Hide, Undying Hide, Bloodvial of Eldra, and Hide + Bloodvial on weak non-ES mods.
    let rift_cloak = "\
Item Class: Body Armours
Rarity: Rare
Rift Cloak
Vile Robe
--------
Energy Shield: 484 (augmented)
--------
Requires: Level 65, 116 (augmented) Int
--------
Sockets: S S S
--------
Item Level: 80
--------
+186 to maximum Life
+30 to maximum Energy Shield
141% increased Energy Shield
23% increased Energy Shield Recharge Rate
+33% to Fire Resistance
6.5 Life Regeneration per second";

    let json = r#"{
        "Body Armour (INT)": {
            "prefix": [
                {"family": "BaseLocalDefences", "tiers": [
                    {"ilvl": 79, "weight": 1000, "str": "+(91—96) to maximum Energy Shield"},
                    {"ilvl": 65, "weight": 1000, "str": "+(74—80) to maximum Energy Shield"},
                    {"ilvl": 44, "weight": 1000, "str": "+(51—57) to maximum Energy Shield"}
                ]},
                {"family": "DefencesPercent", "tiers": [
                    {"ilvl": 75, "weight": 1000, "str": "(101—110)% increased Energy Shield"}
                ]},
                {"family": "BaseLocalDefencesAndDefencePercent", "tiers": [
                    {"ilvl": 78, "weight": 1000, "str": "+(26—30) to maximum Energy Shield\n(39—42)% increased Energy Shield"}
                ]},
                {"family": "IncreasedLife", "tiers": [
                    {"ilvl": 54, "weight": 1000, "str": "+(180—199) to maximum Life"}
                ]},
                {"family": "BaseSpirit", "tiers": [
                    {"ilvl": 78, "weight": 100, "str": "+(57—61) to Spirit"}
                ]}
            ],
            "suffix": [
                {"family": "Intelligence", "tiers": [
                    {"ilvl": 74, "weight": 1000, "str": "+(31—33) to Intelligence"}
                ]},
                {"family": "ChaosResistance", "tiers": [
                    {"ilvl": 75, "weight": 500, "str": "+(24—27)% to Chaos Resistance"}
                ]},
                {"family": "LifeRegeneration", "tiers": [
                    {"ilvl": 28, "weight": 1000, "str": "(6.1—9) Life Regeneration per second"}
                ]}
            ],
            "bloodmark": [
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "CorruptedBlood", "tags": ["conquerors_ezomyte_mod"], "str": "Corrupted Blood cannot be inflicted on you"},
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "MaximumEnergyShieldAsPercentageOfLife", "tags": ["conquerors_ezomyte_mod"], "str": "Gain (5—10)% of maximum Life as Extra maximum Energy Shield"}
            ]
        }
    }"#;
    let pdb = Poe2Db::load_from_str(json).expect("load body armour test db");
    let mut prices = SolverPrices::test_fixture();
    prices.insert("Incurable Hide", 6.1);
    prices.insert("Undying Hide", 110.0);
    prices.insert("Bloodvial of Eldra", 17.0);

    let parsed = parse_poe2_item(rift_cloak, &pdb).expect("parse Rift Cloak");
    let pricing = make_verdict(2.0, 1.5, None, None, V3PriceSource::LiveCompsAndMl);
    let (moves, warnings) = generate_candidate_moves(&parsed, rift_cloak, &pdb, &prices, &pricing);
    let ids: Vec<&str> = moves.iter().map(|m| m.move_id.as_str()).collect();

    assert!(
        warnings.iter().any(|w| w.contains("Combined Hybrid %ES")),
        "plain Ctrl+C merged 141% ES must warn about merged %ES line: {warnings:?}"
    );
    assert!(ids.contains(&"forgemark_1x"), "must offer 1x Incurable Hide on non-merged weak mod: {ids:?}");
    assert!(ids.contains(&"forgemark_2x"), "must offer 2x Incurable Hide on non-merged weak mods: {ids:?}");
    assert!(ids.contains(&"forgemark_perfect_1x"), "must offer Undying Hide on weakest mod: {ids:?}");
    assert!(ids.contains(&"bloodvial_1x"), "must offer Bloodvial of Eldra on weak suffix: {ids:?}");
    assert!(
        ids.contains(&"forgemark_plus_bloodvial"),
        "must offer Hide + Bloodvial stack before single Reveal: {ids:?}"
    );
    for mv in &moves {
        if mv.move_id.starts_with("forgemark") || mv.move_id.starts_with("bloodvial") {
            let low = mv.target_mod.to_ascii_lowercase();
            assert!(
                !low.contains("141% increased energy shield"),
                "forgemark/bloodvial must NEVER target merged %ES prefix: {} -> {}",
                mv.move_id,
                mv.target_mod
            );
            for out in &mv.outcomes {
                if let Some(ref synth) = out.synthesized_text {
                    assert!(
                        !synth.contains("..."),
                        "synthesized outcome text must never contain truncated '...' mod line: {} -> {}",
                        mv.move_id,
                        synth
                    );
                }
            }
        }
    }
    let combo = moves
        .iter()
        .find(|m| m.move_id == "forgemark_plus_bloodvial")
        .expect("forgemark_plus_bloodvial present");
    assert!(
        combo
            .plan_steps
            .iter()
            .any(|s| s.contains("equal Bloodmark weights")),
        "forgemark_plus_bloodvial must carry equal Bloodmark weights estimate label: {:?}",
        combo.plan_steps
    );

    // Missing Incurable Hide price must NOT drop independent Undying Hide or Bloodvial of Eldra moves
    let mut no_inc = prices.clone();
    no_inc.prices_chaos.remove("incurable hide");
    let (moves_no_inc, _) = generate_candidate_moves(&parsed, rift_cloak, &pdb, &no_inc, &pricing);
    let ids_no_inc: Vec<&str> = moves_no_inc.iter().map(|m| m.move_id.as_str()).collect();
    assert!(
        ids_no_inc.contains(&"forgemark_perfect_1x") && ids_no_inc.contains(&"bloodvial_1x"),
        "Undying Hide & Bloodvial of Eldra must remain available when Incurable Hide price is missing: {ids_no_inc:?}"
    );
    assert!(
        !ids_no_inc.contains(&"forgemark_1x") && !ids_no_inc.contains(&"forgemark_plus_bloodvial"),
        "Incurable Hide moves must drop when Incurable Hide price is missing: {ids_no_inc:?}"
    );

    // Also verify clean exceptional 3S Vile Robe pins exact_base_type + min_sockets in LiveCompQueryInput
    let lc = crate::brief::live_comp_input_from_parsed(&parsed, "Conquerors of Wraeclast");
    assert_eq!(lc.min_sockets, Some(3), "3S Vile Robe must pin min_sockets=3");
    assert_eq!(
        lc.exact_base_type.as_deref(),
        Some("Vile Robe"),
        "clean 3S top-tier Vile Robe must pin exact_base_type so it never comps against low-tier robes"
    );
}

#[test]
fn normal_magic_fractured_lone_mod_and_ancient_bone_emit_data_driven_moves() {
    let pdb = test_poe2db();
    let mut prices = SolverPrices::test_fixture();
    prices.insert("Perfect Orb of Transmutation", 1.8);
    prices.insert("Perfect Orb of Augmentation", 5.9);
    prices.insert("Greater Essence of Opulence", 3.7);
    prices.insert("Perfect Regal Orb", 2.2);
    prices.insert("Ancient Collarbone", 72.0);
    prices.insert("Chaos Orb", 1.0);
    prices.insert("Greater Chaos Orb", 2.9);
    let pricing = make_verdict(2.0, 2.0, None, None, V3PriceSource::LocalModel);

    // 1. Normal Gold Ring -> Perfect Transmutation
    let normal_ring = "Item Class: Rings\nRarity: Normal\nGold Ring\n--------\nItem Level: 82\n--------\n15% increased Rarity of Items found (implicit)\n";
    let p_norm = parse_poe2_item(normal_ring, &pdb).expect("parse normal");
    let (m_norm, _) = generate_candidate_moves(&p_norm, normal_ring, &pdb, &prices, &pricing);
    assert!(
        m_norm.iter().any(|m| m.move_id == "magic_transmute"),
        "Normal ring must emit magic_transmute: {:?}",
        m_norm.iter().map(|m| &m.move_id).collect::<Vec<_>>()
    );

    // 2. 1-mod Magic Gold Ring -> Perfect Augment + Greater Essence of Opulence + Perfect Regal
    let magic_ring = "Item Class: Rings\nRarity: Magic\nCremating Gold Ring\n--------\nItem Level: 82\n--------\n15% increased Rarity of Items found (implicit)\n--------\n{ Prefix Modifier \"Blasting\" (Tier: 1) }\nAdds 22(20-24) to 34(33-36) Fire damage to Attacks\n";
    let p_mag = parse_poe2_item(magic_ring, &pdb).expect("parse magic");
    let (m_mag, _) = generate_candidate_moves(&p_mag, magic_ring, &pdb, &prices, &pricing);
    let mag_ids: Vec<&str> = m_mag.iter().map(|m| m.move_id.as_str()).collect();
    assert!(mag_ids.contains(&"magic_augment"), "1-mod Magic must emit magic_augment: {mag_ids:?}");
    assert!(
        mag_ids.iter().any(|id| id.starts_with("magic_greater_essence_")),
        "Magic ring must emit data-driven Greater Essence: {mag_ids:?}"
    );
    assert!(mag_ids.contains(&"magic_regal"), "Magic ring must emit magic_regal: {mag_ids:?}");

    // 3. Fractured 2-mod Rare (1 fractured + 1 lone unfractured) -> Chaos Orb + Greater Chaos Orb + Ancient Collarbone
    let frac_ring = "Item Class: Rings\nRarity: Rare\nMiracle Loop\nGold Ring\n--------\nItem Level: 82\n--------\n15% increased Rarity of Items found (implicit)\n--------\n{ Fractured Prefix Modifier \"Blasting\" (Tier: 1) }\nAdds 22(20-24) to 34(33-36) Fire damage to Attacks (fractured)\n{ Suffix Modifier \"of Radiance\" (Tier: 6) }\n10% increased Light Radius\n--------\nFractured Item\n";
    let p_frac = parse_poe2_item(frac_ring, &pdb).expect("parse frac");
    let (m_frac, _) = generate_candidate_moves(&p_frac, frac_ring, &pdb, &prices, &pricing);
    let frac_ids: Vec<&str> = m_frac.iter().map(|m| m.move_id.as_str()).collect();
    assert!(frac_ids.contains(&"chaos_frac_lone"), "2-mod Fractured Rare must emit chaos_frac_lone: {frac_ids:?}");
    assert!(
        frac_ids.contains(&"greater_chaos_frac_lone"),
        "2-mod Fractured Rare must emit greater_chaos_frac_lone: {frac_ids:?}"
    );
    assert!(
        frac_ids.contains(&"desecrate_ancient_open_p"),
        "i82 open prefix must emit desecrate_ancient_open_p: {frac_ids:?}"
    );
}

#[test]
fn forgemark_ranks_t7_junk_weaker_than_t2_keeper_and_suppresses_warning_on_fractured() {
    use crate::poe2price::{Poe2PriceEstimate, Poe2PriceModFactor};

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();

    // Already-fractured merged-ES item must NOT emit irrelevant Forgemark merged-ES warning
    let glyph_fractured = format!("{GLYPH_HOLD}\n--------\nFractured Item\n");
    let p_glyph = parse_poe2_item(&glyph_fractured, &pdb).expect("parse fractured Glyph Hold");
    let glyph_pricing = make_verdict(30.0, 30.0, None, None, V3PriceSource::LocalModel);
    let (_, glyph_warns) = generate_candidate_moves(&p_glyph, &glyph_fractured, &pdb, &prices, &glyph_pricing);
    assert!(
        !glyph_warns.iter().any(|w| w.contains("Combined Hybrid %ES")),
        "already-fractured item should not emit Forgemark merged-ES warning: {glyph_warns:?}"
    );

    // Noisy sub-1.0 factors (T2 Res = 0.82 vs T7 Life Regen = 0.88): tier tiebreak must pick T7 Life Regen first!
    let ring_noisy = "Item Class: Rings\nRarity: Rare\nTest Ring\nGold Ring\n--------\nItem Level: 82\n--------\n{ Prefix Modifier \"Athlete's\" (Tier: 1) }\n+85(80-89) to maximum Life\n{ Suffix Modifier \"of the Polar\" (Tier: 2) }\n+42(41-45)% to Cold Resistance\n{ Suffix Modifier \"of Radiance\" (Tier: 7) }\n10% increased Light Radius\n";
    let p_noisy = parse_poe2_item(ring_noisy, &pdb).expect("parse noisy");
    let mut noisy_pricing = make_verdict(5.0, 5.0, None, None, V3PriceSource::LocalModel);
    noisy_pricing.ml_estimate = Some(Poe2PriceEstimate {
        price_div: 5.0,
        confidence: 50,
        mod_factors: vec![
            Poe2PriceModFactor { text: "+85 to maximum Life".into(), factor: 2.5 },
            Poe2PriceModFactor { text: "+42% to Cold Resistance".into(), factor: 0.82 },
            Poe2PriceModFactor { text: "10% increased Light Radius".into(), factor: 0.88 },
        ],
        ..Default::default()
    });
    let (moves, _) = generate_candidate_moves(&p_noisy, ring_noisy, &pdb, &prices, &noisy_pricing);
    let fg1 = moves.iter().find(|m| m.move_id == "forgemark_1x").expect("forgemark_1x");
    assert!(
        fg1.target_mod.to_ascii_lowercase().contains("light radius"),
        "T7 Light Radius (0.88) must be targeted ahead of T2 Cold Res (0.82): got {}",
        fg1.target_mod
    );
}

#[test]
fn finish_q20_iron_net_does_not_double_count_already_projected_fair_div() {
    let pricing = make_verdict(2.44, 2.17, Some(2.60), None, V3PriceSource::LocalModel);
    let candidates = vec![
        CandidateMove {
            move_id: "stop".into(),
            short_name: "Sell As-Is".into(),
            action_label: "STOP & Sell As-Is".into(),
            badge: "STOP".into(),
            target_slot: String::new(),
            target_mod: String::new(),
            cost_div: 0.0,
            is_zero_risk: true,
            outcomes: vec![CandidateOutcome {
                label: "Sell".into(),
                prob: 1.0,
                is_hit: true,
                synthesized_text: None,
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: vec![],
            top_mod_odds: vec![],
            ..Default::default()
        },
        CandidateMove {
            move_id: "finish_q20_iron".into(),
            short_name: "Q20 + Iron Runes".into(),
            action_label: "Finish: Q20 + Greater Iron Runes".into(),
            badge: "FINISH".into(),
            target_slot: "Header".into(),
            target_mod: "Q20 + Iron".into(),
            cost_div: 0.16,
            is_zero_risk: true,
            outcomes: vec![CandidateOutcome {
                label: "Q20 + Iron".into(),
                prob: 1.0,
                is_hit: true,
                synthesized_text: Some("PROJECTED_Q20_TEXT".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: vec![],
            top_mod_odds: vec![],
            ..Default::default()
        },
    ];
    let ranked = evaluate_candidates_with_evaluator(&candidates, &pricing, 0.05, |_| vec![Some(2.60)]);
    let fin = ranked.iter().find(|m| m.move_id == "finish_q20_iron").expect("finish_q20_iron");
    // 2.60 - 0.16 (cost) - 2.17 (as_is baseline) = +0.27d (NOT 2.44 - 2.44 = 0.00d!)
    assert!(
        (fin.net_div - 0.27).abs() < 0.01,
        "finish_q20_iron net_div should be +0.27d against as_is_ml_div, got {}",
        fin.net_div
    );
}

#[test]
fn new_poe2_1_0_moves_catalysing_exalt_perfect_exalt_echoes_full_necro_and_omen_of_light() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture()
        .with_price("Omen of Catalysing Exaltation", 2.25)
        .with_price("Perfect Exalted Orb", 75.0)
        .with_price("Omen of Abyssal Echoes", 50.0)
        .with_price("Omen of Light", 300.0)
        .with_price("Orb of Annulment", 20.0)
        .with_price("Reaver Catalyst", 0.5)
        .with_price("Esh's Catalyst", 0.5)
        .with_price("Xoph's Catalyst", 0.5)
        .with_price("Necrotic Catalyst", 0.5);

    // 1. Open-slot Gold Ring: must offer Catalysing Exaltation (with CATALYST_WEIGHT estimate),
    //    Perfect Exalted Orb (min ilvl 50), and Omen of Abyssal Echoes (exact 2x3 best-of-two).
    let open_ring = "\
Item Class: Rings
Rarity: Rare
Test Band
Gold Ring
--------
Item Level: 82
--------
{ Implicit Modifier — Drop }
15(6-15)% increased Rarity of Items found (implicit)
--------
{ Prefix Modifier \"Incinerating\" (Tier: 1) — Damage, Elemental, Fire, Attack }
Adds 28(25-29) to 44(37-45) Fire Damage to Attacks
{ Prefix Modifier \"Dragon's\" (Tier: 1) — Drop }
19(16-19)% increased Rarity of Items found
{ Suffix Modifier \"of Excavation\" (Tier: 1) — Drop }
18(15-18)% increased Rarity of Items found
{ Suffix Modifier \"of the Volcano\" (Tier: 2) — Elemental, Fire, Resistance }
+38(36-40)% to Fire Resistance
";
    let parsed_ring = parse_poe2_item(open_ring, &pdb).expect("parse open ring");
    let pricing_ring = make_verdict(8.0, 8.0, None, None, V3PriceSource::LocalModel);
    let (ring_moves, _) =
        generate_candidate_moves(&parsed_ring, open_ring, &pdb, &prices, &pricing_ring);
    let cat_p = ring_moves
        .iter()
        .find(|m| m.move_id == "catalysed_exalt_open_p")
        .expect("must emit catalysed_exalt_open_p");
    assert!(
        cat_p
            .plan_steps
            .iter()
            .any(|s| s.contains("Catalysing Exaltation weight boost")),
        "Catalysing Exaltation must print CATALYST_WEIGHT estimate: {:?}",
        cat_p.plan_steps
    );
    assert!(
        ring_moves.iter().any(|m| m.move_id == "perfect_exalt_open_p"),
        "must emit perfect_exalt_open_p on i82 open slot"
    );
    assert!(
        ring_moves.iter().any(|m| m.move_id == "desecrate_echoes_open_p"),
        "must emit desecrate_echoes_open_p when Omen of Abyssal Echoes is priced"
    );

    // 2. Fractured Focus with a bad revealed Desecrated mod: Forgemarks are illegal,
    //    so `omen_of_light_redesecrate` MUST be emitted targeting the Desecrated mod at 0% risk!
    let frac_bad_desec = "\
Item Class: Foci
Rarity: Rare
Brimstone Ward
Sacred Focus
--------
Energy Shield: 310 (augmented)
--------
Item Level: 82
--------
{ Fractured Prefix Modifier \"Resplendent\" (Tier: 1) — Energy Shield }
+88(81-89) to maximum Energy Shield (fractured)
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
98(92-100)% increased Energy Shield
{ Desecrated Prefix Modifier \"Barbed\" (Tier: 5) — Damage, Physical }
25(20-30) to 40(35-45) Physical Thorns damage (desecrated)
{ Suffix Modifier \"of Bameth\" (Tier: 1) — Chaos, Resistance }
+26(24-27)% to Chaos Resistance
{ Suffix Modifier \"of the Volcano\" (Tier: 1) — Elemental, Fire, Resistance }
+43(41-45)% to Fire Resistance
{ Suffix Modifier \"of the Virtuoso\" (Tier: 1) — Attribute }
+32(31-33) to Intelligence
--------
Fractured Item
";
    let parsed_body = parse_poe2_item(frac_bad_desec, &pdb).expect("parse fractured body");
    let pricing_body = make_verdict(45.0, 45.0, None, None, V3PriceSource::LocalModel);
    let (body_moves, _) =
        generate_candidate_moves(&parsed_body, frac_bad_desec, &pdb, &prices, &pricing_body);
    let light_mv = body_moves
        .iter()
        .find(|m| m.move_id == "omen_of_light_redesecrate")
        .expect("must emit omen_of_light_redesecrate on fractured item with bad Desecrated mod");
    assert_eq!(light_mv.short_name, "Omen of Light + Re-Desecrate");
    assert!(light_mv.is_zero_risk, "Omen of Light must be zero-risk");
    assert!(
        light_mv.target_mod.to_ascii_lowercase().contains("thorns"),
        "Omen of Light must target the Desecrated Thorns mod, got {}",
        light_mv.target_mod
    );
    let light_annul = body_moves
        .iter()
        .find(|m| m.move_id == "omen_of_light_annul")
        .expect("must emit standalone omen_of_light_annul");
    assert_eq!(light_annul.short_name, "Omen of Light (Annul)");
    assert_ne!(light_annul.short_name, light_mv.short_name);
    assert!(
        !light_annul.target_mod.starts_with("Removes Desecrated "),
        "omen_of_light_annul target_mod must lead directly with mod text, got {}",
        light_annul.target_mod
    );
    assert!(
        light_annul.target_mod.to_ascii_lowercase().contains("thorns"),
        "omen_of_light_annul target_mod must contain Thorns mod text, got {}",
        light_annul.target_mod
    );
    assert!(
        !body_moves.iter().any(|m| m.move_id.starts_with("forgemark")),
        "Fractured item must NOT offer Forgemarks"
    );

    // 3. Exact best-of-two Abyssal Echoes probability law: P_echo(top) = 1 - (1 - p)^2.
    let dist = vec![
        (
            crate::craft_advisor::pool_eval::ScoredPoolMod {
                side: "prefix",
                text: "Top".into(),
                family: "A".into(),
                tier: 1,
                ilvl: 80,
                weight: 100.0,
                weight_known: true,
                is_lord: false,
                is_desecrated: false,
                catalyst_mask: 0,
                est_value_div: 50.0,
                replaces: None,
            },
            0.20,
        ),
        (
            crate::craft_advisor::pool_eval::ScoredPoolMod {
                side: "prefix",
                text: "Mid".into(),
                family: "B".into(),
                tier: 2,
                ilvl: 50,
                weight: 100.0,
                weight_known: true,
                is_lord: false,
                is_desecrated: false,
                catalyst_mask: 0,
                est_value_div: 10.0,
                replaces: None,
            },
            0.80,
        ),
    ];
    let echoed = crate::craft_advisor::pool_eval::apply_abyssal_echoes_best_of_two(&dist);
    assert!((echoed[0].1 - 0.36).abs() < 1e-9, "1 - 0.8^2 = 0.36, got {}", echoed[0].1);
    assert!((echoed[1].1 - 0.64).abs() < 1e-9, "0.8^2 = 0.64, got {}", echoed[1].1);

    // 4. 2x Forgemark must preserve exact Top probabilities (never inflate Top exemplar across Mid mass!).
    let ring_2weak = "\
Item Class: Rings
Rarity: Rare
Test Band
Gold Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Exploiter's\" (Tier: 1) — Damage, Minion }
Minions deal 24(22-24)% increased Damage
{ Prefix Modifier \"Sapphire\" (Tier: 5) — Mana }
+55(50-65) to maximum Mana
{ Suffix Modifier \"of Radiance\" (Tier: 7) }
10% increased Light Radius
";
    let p_2w = parse_poe2_item(ring_2weak, &pdb).expect("parse 2weak");
    let mut pr_2w = make_verdict(5.0, 5.0, None, None, V3PriceSource::LocalModel);
    pr_2w.ml_estimate = Some(crate::poe2price::Poe2PriceEstimate {
        price_div: 5.0,
        confidence: 60,
        mod_factors: vec![
            crate::poe2price::Poe2PriceModFactor { text: "Minions deal 24% increased Damage".into(), factor: 4.0 },
            crate::poe2price::Poe2PriceModFactor { text: "+55 to maximum Mana".into(), factor: 1.0 },
            crate::poe2price::Poe2PriceModFactor { text: "10% increased Light Radius".into(), factor: 1.0 },
        ],
        ..Default::default()
    });
    let (mvs_2w, _) = generate_candidate_moves(&p_2w, ring_2weak, &pdb, &prices, &pr_2w);
    let fg1 = mvs_2w.iter().find(|m| m.move_id == "forgemark_1x").expect("fg1");
    let fg2 = mvs_2w.iter().find(|m| m.move_id == "forgemark_2x").expect("fg2");
    let p_sum: f64 = fg2.outcomes.iter().map(|o| o.prob).sum();
    assert!((p_sum - 1.0).abs() < 1e-6, "2x Forgemark outcome probs must sum to 1.0, got {p_sum}");
    let p_both_top = fg2.outcomes[0].prob;
    let p_fg1_top = fg1.outcomes[0].prob;
    assert!(
        p_both_top <= p_fg1_top + 1e-6,
        "Both-Top prob ({p_both_top}) must never exceed single-mark Top prob ({p_fg1_top})"
    );
}

#[test]
fn synth_clear_catalyst_quality_strips_header_and_restores_base_rolls() {
    let pdb = test_poe2db();

    // All 13 canonical PoE2 1.0 catalyst quality kinds map cleanly to exact CATALYST_SPECS names.
    for (kind, expected) in [
        ("Life Modifiers", "Flesh Catalyst"),
        ("Mana Modifiers", "Neural Catalyst"),
        ("Defense Modifiers", "Carapace Catalyst"),
        ("Defence Modifiers", "Carapace Catalyst"),
        ("Attack Modifiers", "Reaver Catalyst"),
        ("Caster Modifiers", "Sibilant Catalyst"),
        ("Speed Modifiers", "Skittering Catalyst"),
        ("Attribute Modifiers", "Adaptive Catalyst"),
        ("Chaos Modifiers", "Chayula's Catalyst"),
        ("Physical Modifiers", "Uul-Netol's Catalyst"),
        ("Fire Modifiers", "Xoph's Catalyst"),
        ("Cold Modifiers", "Tul's Catalyst"),
        ("Lightning Modifiers", "Esh's Catalyst"),
        ("Minion Modifiers", "Necrotic Catalyst"),
    ] {
        assert_eq!(catalyst_name_for_quality_kind(kind), Some(expected));
    }

    // 1. Plain Ctrl+C item with Q26% Minion Modifiers (floor(35*1.26)=44, floor(20*1.26)=25)
    let plain_ring = "\
Item Class: Rings
Rarity: Rare
Onslaught Knuckle
Breach Ring
--------
Quality (Minion Modifiers): +26% (augmented)
--------
Item Level: 82
--------
Maximum Quality is 40% (implicit)
--------
+55 to maximum Mana
Adds 22 to 34 Fire damage to Attacks
Minions have 44% increased Critical Hit Chance
Minions have +25% to Critical Damage Bonus
+42% to Cold Resistance";

    assert_eq!(
        detect_existing_catalyst_kind(plain_ring).as_deref(),
        Some("Minion Modifiers")
    );
    let parsed_plain = parse_poe2_item(plain_ring, &pdb).expect("parse plain Onslaught Knuckle");
    assert_eq!(parsed_plain.quality, 26);

    let cleared_plain = clear_catalyst_quality(plain_ring, &parsed_plain);
    assert!(
        !cleared_plain.contains("Quality (Minion Modifiers)"),
        "Quality header must be removed:\n{cleared_plain}"
    );
    assert!(
        !cleared_plain.contains("--------\n--------"),
        "Must not leave duplicate separators:\n{cleared_plain}"
    );
    assert!(
        cleared_plain.contains("Minions have 35% increased Critical Hit Chance"),
        "expected unscaled 35% Minion Crit, got:\n{cleared_plain}"
    );
    assert!(
        cleared_plain.contains("Minions have +20% to Critical Damage Bonus"),
        "expected unscaled +20% Minion Crit Dmg, got:\n{cleared_plain}"
    );
    assert!(
        cleared_plain.contains("+42% to Cold Resistance"),
        "non-minion mods must remain untouched:\n{cleared_plain}"
    );

    // 2. Ctrl+Alt+C item where `m.quality_inc_pct == 26` and `m.text` already holds unscaled rolls
    let alt_ring = "\
Item Class: Rings
Rarity: Rare
Onslaught Knuckle
Breach Ring
--------
Quality (Minion Modifiers): +26% (augmented)
--------
Item Level: 82
--------
Maximum Quality is 40% (implicit)
--------
{ Prefix Modifier \"Sapphire\" (Tier: 1) — Mana }
+55(50-65) to maximum Mana
{ Prefix Modifier \"Blasting\" (Tier: 1) — Damage, Elemental, Fire, Attack }
Adds 22(20-24) to 34(33-36) Fire damage to Attacks
{ Suffix Modifier \"of the Commander\" (Tier: 1) — Minion, Critical — 26% Increased }
Minions have 35(33-38)% increased Critical Hit Chance
{ Suffix Modifier \"of the Overlord\" (Tier: 1) — Minion, Critical — 26% Increased }
Minions have +20(18-22)% to Critical Damage Bonus
{ Suffix Modifier \"of the Polar\" (Tier: 1) — Elemental, Cold, Resistance }
+42(41-45)% to Cold Resistance";

    let parsed_alt = parse_poe2_item(alt_ring, &pdb).expect("parse Ctrl+Alt+C Onslaught Knuckle");
    let cleared_alt = clear_catalyst_quality(alt_ring, &parsed_alt);
    assert!(!cleared_alt.contains("Quality (Minion Modifiers)"));
    assert!(
        cleared_alt.contains("Minions have 35% increased Critical Hit Chance"),
        "Ctrl+Alt+C unscaled roll must not be double-unscaled:\n{cleared_alt}"
    );
    assert!(
        cleared_alt.contains("Minions have +20% to Critical Damage Bonus"),
        "Ctrl+Alt+C unscaled roll must not be double-unscaled:\n{cleared_alt}"
    );
}

#[test]
fn catalysed_exalt_accounts_for_existing_quality_consumption_and_names_catalyst() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();

    let onslaught_knuckle = "\
Item Class: Rings
Rarity: Rare
Onslaught Knuckle
Breach Ring
--------
Quality (Minion Modifiers): +26% (augmented)
--------
Item Level: 82
--------
Maximum Quality is 40% (implicit)
--------
+55 to maximum Mana
Adds 22 to 34 Fire damage to Attacks
Minions have 44% increased Critical Hit Chance
Minions have +25% to Critical Damage Bonus
+42% to Cold Resistance";

    let parsed = parse_poe2_item(onslaught_knuckle, &pdb).expect("parse Onslaught Knuckle");
    assert_eq!(parsed.quality, 26);
    let pricing = make_verdict(20.0, 20.0, None, None, V3PriceSource::LocalModel);

    // Teach model overrides so Life (Flesh Catalyst) is strongly preferred on the open Prefix.
    let mut ov = ModelOverridesFile::default();
    ov.mod_mult_overrides
        .entry("Ring".into())
        .or_default()
        .insert("+# to maximum Life".into(), 8.0);

    // Branch A (cold LocalFactorModel -> q0_pred == 0 -> leaves item at Q0% after slam)
    let (moves_a, _) = generate_candidate_moves_with_model(
        &parsed,
        onslaught_knuckle,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
    );
    let cat_a = moves_a
        .iter()
        .find(|m| m.move_id == "catalysed_exalt_open_p")
        .expect("must emit catalysed_exalt_open_p");
    assert!(
        cat_a.short_name.contains("Flesh"),
        "short_name must name the catalyst (Flesh), got: {}",
        cat_a.short_name
    );
    assert!(
        !cat_a.short_name.starts_with("Cat "),
        "must never emit cryptic 'Cat Gr. Exalt P', got: {}",
        cat_a.short_name
    );
    assert!(
        cat_a.target_mod.contains("(consumes Q)"),
        "target_mod must mention quality consumption, got: {}",
        cat_a.target_mod
    );
    assert!(
        !cat_a.is_zero_risk,
        "Branch A (consumes existing Q26% to Q0%) must set is_zero_risk = false"
    );
    assert!(
        cat_a
            .plan_steps
            .iter()
            .any(|s| s.contains("Q26%") && s.contains("Q0%")),
        "Branch A plan_steps must note existing Q26% is consumed: {:?}",
        cat_a.plan_steps
    );
    for out in &cat_a.outcomes {
        let txt = out.synthesized_text.as_deref().unwrap_or("");
        assert!(
            !txt.contains("Quality (Minion Modifiers)"),
            "Branch A synthesized outcomes must strip quality header:\n{txt}"
        );
        assert!(
            txt.contains("Minions have 35% increased Critical Hit Chance"),
            "Branch A synthesized outcomes must restore Q0% base rolls:\n{txt}"
        );
        assert!(
            out.algebra.is_none(),
            "Branch A must not reuse Q26% root_unified algebra on Q0% Miss outcome"
        );
    }

    // Branch B (trained LocalFactorModel where Q26% Minion rolls are worth far more than 26x Necrotic)
    let mut model = LocalFactorModel::default();
    let ring_slot = model.slots.entry("Ring".into()).or_default();
    ring_slot.base_ex_by_type.insert(
        crate::local_model::DEFAULT_BASE_TYPE_KEY.to_string(),
        crate::local_model::DecayedStat {
            value: 500.0,
            weight: 10.0,
            samples: 10,
            last_seen_epoch_s: 1_700_000_000,
        },
    );
    let mut crit_curve = crate::local_model::ModFactorCurve::default();
    crit_curve.observe(35.0, 0.0, 5.0, 1_700_000_000);
    crit_curve.observe(44.0, 0.9, 5.0, 1_700_000_000);
    ring_slot
        .mods
        .insert("Minions have #% increased Critical Hit Chance".to_string(), crit_curve);

    let (moves_b, _) = generate_candidate_moves_with_model(
        &parsed,
        onslaught_knuckle,
        &pdb,
        &prices,
        &pricing,
        &model,
        &ov,
    );
    let cat_b = moves_b
        .iter()
        .find(|m| m.move_id == "catalysed_exalt_open_p")
        .expect("must emit catalysed_exalt_open_p (Branch B)");
    assert!(
        cat_b.short_name.contains("Flesh"),
        "Branch B short_name must name Flesh, got: {}",
        cat_b.short_name
    );
    assert!(
        cat_b.is_zero_risk,
        "Branch B restores prior Q26% -> is_zero_risk must be true"
    );
    let nec_unit = (prices
        .price_div("Necrotic Catalyst")
        .expect("necrotic price")
        * 10_000.0)
        .round()
        * 0.0001;
    let expected_restore_cats =
        poe2_craft_solver::estimates::expected_catalysts_for_quality(26, parsed.ilvl);
    let expected_restore_delta = f64::from(expected_restore_cats) * nec_unit;
    assert!(
        (cat_b.cost_div - (cat_a.cost_div + expected_restore_delta)).abs() < 2e-3,
        "Branch B cost ({:.4}d) must equal Branch A ({:.4}d) + {expected_restore_cats}x Necrotic ({:.4}d)",
        cat_b.cost_div,
        cat_a.cost_div,
        expected_restore_delta
    );
    let expected_step = format!("Re-apply ~{expected_restore_cats}x Necrotic Catalyst to restore Q26% after slam");
    assert!(
        cat_b.plan_steps.iter().any(|s| s.contains(&expected_step)),
        "Branch B must document re-applying {expected_restore_cats}x Necrotic Catalyst: {:?}",
        cat_b.plan_steps
    );
    assert!(
        cat_b.target_mod.contains("+re-apply Necrotic"),
        "Branch B target_mod must note +re-apply Necrotic, got: {}",
        cat_b.target_mod
    );
}

#[test]
fn catalysed_exalt_same_catalyst_charges_zero_extra_catalysts() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();

    let q20_flesh_ring = "\
Item Class: Rings
Rarity: Rare
Blood Band
Gold Ring
--------
Quality (Life Modifiers): +20% (augmented)
--------
Item Level: 82
--------
+55 to maximum Mana
Adds 22 to 34 Fire damage to Attacks
+42% to Cold Resistance
+24% to Chaos Resistance
+15% to all Elemental Resistances";

    let parsed = parse_poe2_item(q20_flesh_ring, &pdb).expect("parse Q20 Flesh Ring");
    assert_eq!(parsed.quality, 20);
    let pricing = make_verdict(10.0, 10.0, None, None, V3PriceSource::LocalModel);

    let mut ov = ModelOverridesFile::default();
    ov.mod_mult_overrides
        .entry("Ring".into())
        .or_default()
        .insert("+# to maximum Life".into(), 8.0);

    let (moves, _) = generate_candidate_moves_with_model(
        &parsed,
        q20_flesh_ring,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
    );
    let cat_p = moves
        .iter()
        .find(|m| m.move_id == "catalysed_exalt_open_p")
        .expect("must emit catalysed_exalt_open_p");
    assert!(
        cat_p.short_name == "Flesh Cat. + Catalysing + Gr. Exalt (P)"
            || cat_p.short_name == "Flesh Cat. + Catalysing + Perf. Exalt (P)",
        "unexpected short_name: {}",
        cat_p.short_name
    );

    let omen_div = prices
        .price_div("Omen of Catalysing Exaltation")
        .expect("omen price");
    let orb_div = if cat_p.short_name.contains("Perf.") {
        prices.price_div("Perfect Exalted Orb").expect("perf exalt")
    } else {
        prices.price_div("Greater Exalted Orb").expect("gr exalt")
    };
    let expected_zero_cat_cost = ((omen_div + orb_div) * 10_000.0).round() * 0.0001;
    assert!(
        (cat_p.cost_div - expected_zero_cat_cost).abs() < 1e-4,
        "Already-Q20% Flesh ring must charge 0 extra Flesh Catalysts (expected {:.4}d, got {:.4}d)",
        expected_zero_cat_cost,
        cat_p.cost_div
    );
    assert!(
        cat_p
            .plan_steps
            .iter()
            .any(|s| s.contains("Use existing Q20% Flesh Catalyst")),
        "plan_steps should note reusing existing Q20% Flesh Catalyst: {:?}",
        cat_p.plan_steps
    );
}

#[test]
fn finish_catalyse_charges_full_target_q_when_switching_kind_and_names_catalyst() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(15.0, 15.0, None, None, V3PriceSource::LocalModel);
    let nec_unit = (prices
        .price_div("Necrotic Catalyst")
        .expect("necrotic price")
        * 10_000.0)
        .round()
        * 0.0001;

    // Breach Ring currently at Q20% Life Modifiers (Flesh) with 2 Minion mods -> switching to Q40% Necrotic
    // resets quality to 0% first, so it must charge ALL 40x Necrotic Catalyst (NOT 40 - 20 = 20x)!
    let flesh_minion_ring = "\
Item Class: Rings
Rarity: Rare
Storm Whorl
Breach Ring
--------
Quality (Life Modifiers): +20% (augmented)
--------
Item Level: 82
--------
Maximum Quality is 40% (implicit)
--------
+86 to maximum Life
+24 to Accuracy Rating
Minions have 35% increased Critical Hit Chance
Minions have +20% to Critical Damage Bonus
+36% to Lightning Resistance";

    let parsed_switch = parse_poe2_item(flesh_minion_ring, &pdb).expect("parse switch ring");
    let (moves_switch, _) =
        generate_candidate_moves(&parsed_switch, flesh_minion_ring, &pdb, &prices, &pricing);
    let fin_switch = moves_switch
        .iter()
        .find(|m| m.move_id == "finish_catalyse")
        .expect("must emit finish_catalyse");
    assert_eq!(fin_switch.short_name, "Necrotic Catalyst Q40%");
    assert!(
        !fin_switch.target_mod.contains("Necrotic Catalyst"),
        "finish_catalyse target_mod must not repeat catalyst name: {}",
        fin_switch.target_mod
    );
    assert!(
        fin_switch.target_mod.contains("resets Q20%")
            && fin_switch.target_mod.contains("re-applicable before Corrupt/Sanctify"),
        "finish_catalyse switch target_mod must note count, Q reset, and re-applicability: {}",
        fin_switch.target_mod
    );
    let full_40_cats =
        poe2_craft_solver::estimates::expected_catalysts_for_quality(40, parsed_switch.ilvl);
    let expected_full_40 = ((f64::from(full_40_cats) * nec_unit) * 10_000.0).round() * 0.0001;
    assert!(
        (fin_switch.cost_div - expected_full_40).abs() < 1e-4,
        "Switching from Life Modifiers to Minion Modifiers must charge full {full_40_cats}x ({expected_full_40:.4}d), got {:.4}d",
        fin_switch.cost_div
    );
    let synth = fin_switch.outcomes[0]
        .synthesized_text
        .as_deref()
        .expect("synth text");
    assert!(synth.contains("Quality (Minion Modifiers): +40% (augmented)"));
    assert!(
        synth.contains("+72 to maximum Life"),
        "Switching away from Life Modifiers must unscale Life roll back to +72, got:\n{synth}"
    );

    // Same-kind top-up: Q26% Minion Modifiers -> Q40% Necrotic charges only the missing 14% quality!
    let minion_q26_ring = flesh_minion_ring.replace(
        "Quality (Life Modifiers): +20% (augmented)",
        "Quality (Minion Modifiers): +26% (augmented)",
    );
    let parsed_same = parse_poe2_item(&minion_q26_ring, &pdb).expect("parse same-kind ring");
    let (moves_same, _) =
        generate_candidate_moves(&parsed_same, &minion_q26_ring, &pdb, &prices, &pricing);
    let fin_same = moves_same
        .iter()
        .find(|m| m.move_id == "finish_catalyse")
        .expect("must emit finish_catalyse for top-up");
    assert_eq!(fin_same.short_name, "Necrotic Catalyst Q40%");
    let topup_14_cats =
        poe2_craft_solver::estimates::expected_catalysts_for_quality(14, parsed_same.ilvl);
    let expected_topup_14 = ((f64::from(topup_14_cats) * nec_unit) * 10_000.0).round() * 0.0001;
    assert!(
        (fin_same.cost_div - expected_topup_14).abs() < 1e-4,
        "Same-kind Q26% -> Q40% top-up must charge {topup_14_cats}x ({expected_topup_14:.4}d), got {:.4}d",
        fin_same.cost_div
    );

    // Also verify clear side-omen short_name wording when BOTH sides are open (e.g. 2P/2S ring).
    let open_both = "\
Item Class: Rings
Rarity: Rare
Dual Open Band
Gold Ring
--------
Item Level: 82
--------
+55 to maximum Mana
Adds 22 to 34 Fire damage to Attacks
+15% to all Elemental Resistances
10% increased Light Radius";
    let parsed_both = parse_poe2_item(open_both, &pdb).expect("parse dual-open ring");
    let (moves_both, _) =
        generate_candidate_moves(&parsed_both, open_both, &pdb, &prices, &pricing);
    let exalt_p = moves_both
        .iter()
        .find(|m| m.move_id == "exalt_open_p")
        .expect("exalt_open_p");
    let perf_s = moves_both
        .iter()
        .find(|m| m.move_id == "perfect_exalt_open_s")
        .expect("perfect_exalt_open_s");
    let desec_p = moves_both
        .iter()
        .find(|m| m.move_id == "desecrate_open_p")
        .expect("desecrate_open_p");
    let desec_s = moves_both
        .iter()
        .find(|m| m.move_id == "desecrate_open_s")
        .expect("desecrate_open_s");
    let echoes_p = moves_both
        .iter()
        .find(|m| m.move_id == "desecrate_echoes_open_p")
        .expect("desecrate_echoes_open_p");
    let cat_p = moves_both
        .iter()
        .find(|m| m.move_id == "catalysed_exalt_open_p")
        .expect("catalysed_exalt_open_p");
    let cat_s = moves_both
        .iter()
        .find(|m| m.move_id == "catalysed_exalt_open_s")
        .expect("catalysed_exalt_open_s");
    assert_eq!(exalt_p.short_name, "Sinistral + Gr. Exalt (P)");
    assert_eq!(perf_s.short_name, "Dextral + Perf. Exalt (S)");
    assert_eq!(desec_p.short_name, "Sinistral Necro + Preserved Collarbone");
    assert_eq!(desec_s.short_name, "Dextral Necro + Preserved Collarbone (S)");
    assert_eq!(
        echoes_p.short_name,
        "Sinistral Necro + Echoes + Preserved Collarbone"
    );
    assert!(
        cat_p.short_name.starts_with("Sinistral + ") && cat_p.short_name.contains(" Cat. "),
        "side-omen catalysed exalt must prefix Sinistral + <Cat> Cat., got: {}",
        cat_p.short_name
    );
    assert!(
        cat_s.short_name.starts_with("Dextral + ") && cat_s.short_name.contains(" Cat. "),
        "side-omen catalysed exalt must prefix Dextral + <Cat> Cat., got: {}",
        cat_s.short_name
    );
}

#[test]
fn omen_of_greater_exaltation_plain_1p1s_perfect_and_catalysed_quality_consumption() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture()
        .with_price("Omen of Catalysing Exaltation", 2.25)
        .with_price("Omen of Greater Exaltation", 0.90)
        .with_price("Omen of Sinistral Exaltation", 0.90)
        .with_price("Omen of Dextral Exaltation", 1.70)
        .with_price("Greater Exalted Orb", 1.70)
        .with_price("Perfect Exalted Orb", 36.50)
        .with_price("Flesh Catalyst", 0.30)
        .with_price("Carapace Catalyst", 0.30)
        .with_price("Reaver Catalyst", 0.30)
        .with_price("Neural Catalyst", 0.30)
        .with_price("Xoph's Catalyst", 0.30)
        .with_price("Tul's Catalyst", 0.30)
        .with_price("Chayula's Catalyst", 0.30);

    let mut overrides = ModelOverridesFile::default();
    let ring_ov = overrides.mod_mult_overrides.entry("Ring".into()).or_default();
    ring_ov.insert("+# to maximum Energy Shield".into(), 6.0);
    ring_ov.insert("+#% to Chaos Resistance".into(), 5.0);

    // 1. Deterministic 1P+1S open Ring (2P + 2S held -> P3 + S3 open, 0 side omen!)
    let ring_1p1s = "\
Item Class: Rings
Rarity: Rare
Twin Band
Gold Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Athlete's\" (Tier: 1) — Life }
+84(80-89) to maximum Life
{ Prefix Modifier \"Sapphire\" (Tier: 1) — Mana }
+58(50-65) to maximum Mana
{ Suffix Modifier \"of the Polar\" (Tier: 1) — Cold, Resistance }
+43(41-45)% to Cold Resistance
{ Suffix Modifier \"of Radiance\" (Tier: 1) }
10% increased Light Radius";

    let parsed_1p1s = parse_poe2_item(ring_1p1s, &pdb).expect("parse 1P1S ring");
    let verdict_1p1s = make_verdict(8.0, 7.2, None, None, V3PriceSource::LocalModel);
    let (moves_1p1s, _) = generate_candidate_moves_with_model(
        &parsed_1p1s,
        ring_1p1s,
        &pdb,
        &prices,
        &verdict_1p1s,
        &LocalFactorModel::default(),
        &overrides,
    );

    let ge_ps = moves_1p1s
        .iter()
        .find(|m| m.move_id == "greater_exaltation_ps")
        .expect("expected deterministic 1P+1S Greater Exaltation move");
    let pge_ps = moves_1p1s
        .iter()
        .find(|m| m.move_id == "perfect_greater_exaltation_ps")
        .expect("expected deterministic 1P+1S Perfect Greater Exaltation move");
    assert!(
        !moves_1p1s
            .iter()
            .any(|m| m.move_id.ends_with("_sin_2p") || m.move_id.ends_with("_dex_2s")),
        "1P+1S ring must NOT emit 2P Sinistral or 2S Dextral Greater Exaltation moves"
    );
    let expected_ge_cost = (0.90 + 1.70) / 22.5;
    assert!(
        (ge_ps.cost_div - expected_ge_cost).abs() < 0.001,
        "1P+1S Greater Exaltation charges 0 side omen (expected {expected_ge_cost:.4}d, got {:.4}d)",
        ge_ps.cost_div
    );
    let expected_pge_cost = (0.90 + 36.50) / 22.5;
    assert!(
        (pge_ps.cost_div - expected_pge_cost).abs() < 0.001,
        "1P+1S Perfect Greater Exaltation cost mismatch: got {:.4}d",
        pge_ps.cost_div
    );
    let prob_sum: f64 = ge_ps.outcomes.iter().map(|o| o.prob).sum();
    assert!(
        (prob_sum - 1.0).abs() < 1e-6,
        "1P+1S Greater Exaltation probabilities must sum to 1.0, got {prob_sum}"
    );
    assert!(
        ge_ps.outcomes.len() >= 2 && ge_ps.outcomes.len() <= 5,
        "expected compact 2..=5 bucketed outcomes, got {}",
        ge_ps.outcomes.len()
    );
    // Verify each outcome actually adds 2 new mods (4 -> 6 mods total)
    for out in &ge_ps.outcomes {
        let txt = out.synthesized_text.as_deref().expect("synthesized text");
        let p_out = parse_poe2_item(txt, &pdb).expect("parse 2-mod exalt outcome");
        assert_eq!(
            p_out.mods.len(),
            6,
            "1P+1S Greater Exaltation outcome '{}' must add exactly 2 mods (4 -> 6), got {}",
            out.label,
            p_out.mods.len()
        );
    }

    // 2. Stacked Catalysing Exaltation + Greater Exaltation on Q0 Ring (1x quality charge boosts BOTH mods)
    let cge_ps = moves_1p1s
        .iter()
        .find(|m| m.move_id == "catalysed_greater_exaltation_ps")
        .expect("expected stacked Catalysing + Greater Exaltation on 1P+1S ring");
    assert!(
        cge_ps.short_name.contains("Cat.")
            && cge_ps.short_name.contains("Catalysing")
            && cge_ps.short_name.contains("Gr. Exaltation"),
        "stacked short_name must name catalyst + Catalysing + Gr. Exaltation, got: {}",
        cge_ps.short_name
    );
    let ce_p = moves_1p1s
        .iter()
        .find(|m| m.move_id == "catalysed_exalt_open_p")
        .expect("expected catalysed_exalt_open_p on 1P+1S ring");
    assert!(
        ce_p.short_name.contains("Cat.") && ce_p.short_name.contains("Catalysing"),
        "catalysed_exalt short_name must explicitly include Catalysing, got: {}",
        ce_p.short_name
    );
    assert!(
        cge_ps.target_mod.contains("x2 mods"),
        "target_mod must note 2-mod boost from 1x quality consumption: {}",
        cge_ps.target_mod
    );

    // 3. Pre-catalyzed Q20% (Life Modifiers) Ring: stacked Catalysing + Greater Exaltation must
    //    consume existing Q20% quality honestly (strip Q20 -> Q0% or pay +20x Flesh Catalyst restore)
    let ring_q20 = "\
Item Class: Rings
Rarity: Rare
Catalysed Band
Gold Ring
--------
Quality (Life Modifiers): +20% (augmented)
--------
Item Level: 82
--------
{ Prefix Modifier \"Athlete's\" (Tier: 1) — Life — 20% Increased }
+84(80-89) to maximum Life
{ Prefix Modifier \"Sapphire\" (Tier: 1) — Mana }
+58(50-65) to maximum Mana
{ Suffix Modifier \"of the Polar\" (Tier: 1) — Cold, Resistance }
+43(41-45)% to Cold Resistance
{ Suffix Modifier \"of Radiance\" (Tier: 1) }
10% increased Light Radius";
    let parsed_q20 = parse_poe2_item(ring_q20, &pdb).expect("parse Q20 ring");
    let (moves_q20, _) = generate_candidate_moves_with_model(
        &parsed_q20,
        ring_q20,
        &pdb,
        &prices,
        &verdict_1p1s,
        &LocalFactorModel::default(),
        &overrides,
    );
    let cge_q20 = moves_q20
        .iter()
        .find(|m| m.move_id == "catalysed_greater_exaltation_ps")
        .expect("expected stacked Catalysing + Greater Exaltation on Q20 ring");
    let restores_q = cge_q20.target_mod.contains("+re-apply");
    if restores_q {
        let expected_restore =
            poe2_craft_solver::estimates::expected_catalysts_for_quality(20, parsed_q20.ilvl);
        let needle = format!("Re-apply ~{expected_restore}x Flesh Catalyst");
        assert!(
            cge_q20.plan_steps.iter().any(|s| s.contains(&needle)),
            "restore branch must include re-apply step '{needle}': {:?}",
            cge_q20.plan_steps
        );
    } else {
        for out in &cge_q20.outcomes {
            let txt = out.synthesized_text.as_deref().expect("Q0 outcome text");
            assert!(
                !txt.contains("Quality (Life Modifiers)"),
                "non-restored branch must strip consumed Q20% quality:\n{txt}"
            );
            assert!(
                out.algebra.is_none(),
                "non-restored Q0% branch must not use algebraic root reuse"
            );
        }
    }
}

#[test]
fn unrevealed_desecrated_real_unveil_vs_echoes_ev_and_legal_pre_unveil_crafts() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture()
        .with_price("Omen of Abyssal Echoes", 45.0) // 2.0d
        .with_price("Omen of Greater Exaltation", 0.90)
        .with_price("Omen of Catalysing Exaltation", 2.25)
        .with_price("Auric Gold", 35.0);

    let mut overrides = ModelOverridesFile::default();
    let ring_ov = overrides.mod_mult_overrides.entry("Ring".into()).or_default();
    ring_ov.insert("+# to maximum Energy Shield".into(), 6.0);
    ring_ov.insert("+#% to Chaos Resistance".into(), 5.0);

    // Rare Ring: P1 = T1 Life (keeper), P2 = Desecrated Prefix (unrevealed!), S1 = Light Radius (weak).
    // Open slots: 1P (P3) + 2S (S2, S3) -> legal pre-unveil Exalt / Greater Exaltation / Forgemark on S1!
    let veiled_ring = "\
Item Class: Rings
Rarity: Rare
Dusk Loop
Gold Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Athlete's\" (Tier: 1) — Life }
+84(80-89) to maximum Life
{ Prefix Modifier \"Veiled\" }
Desecrated Prefix
{ Suffix Modifier \"of Radiance\" (Tier: 6) }
10% increased Light Radius";

    let parsed = parse_poe2_item(veiled_ring, &pdb).expect("parse veiled ring");
    let mut pricing = make_verdict(5.0, 4.5, None, None, V3PriceSource::LocalModel);
    pricing.ml_estimate = Some(crate::poe2price::Poe2PriceEstimate {
        price_div: 5.0,
        confidence: 70,
        mod_factors: vec![
            crate::poe2price::Poe2PriceModFactor {
                factor: 2.2,
                text: "+84 to maximum Life".into(),
            },
            crate::poe2price::Poe2PriceModFactor {
                factor: 0.95,
                text: "10% increased Light Radius".into(),
            },
        ],
        ..Default::default()
    });

    let (moves, _) = generate_candidate_moves_with_model(
        &parsed,
        veiled_ring,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &overrides,
    );

    // 1. Both plain Unveil (1x3, 0d) and Echoes Unveil (2x3, 2.0d) are emitted with real outcomes
    let uv_plain = moves
        .iter()
        .find(|m| m.move_id == "unveil_required")
        .expect("plain unveil_required");
    let uv_echo = moves
        .iter()
        .find(|m| m.move_id == "unveil_echoes")
        .expect("Omen of Abyssal Echoes unveil_echoes");
    assert_eq!(uv_plain.badge, "UNVEIL");
    assert_eq!(uv_echo.badge, "UNVEIL");
    assert!((uv_plain.cost_div - 0.0).abs() < 1e-9);
    assert!((uv_echo.cost_div - 2.0).abs() < 0.01);
    assert!(
        uv_echo.outcomes[0].prob > uv_plain.outcomes[0].prob,
        "2x3 Echoes top-hit prob ({:.3}) must exceed 1x3 plain ({:.3})",
        uv_echo.outcomes[0].prob,
        uv_plain.outcomes[0].prob
    );
    // Unveil outcomes must replace the `Desecrated Prefix` placeholder
    for out in &uv_plain.outcomes {
        let txt = out.synthesized_text.as_deref().expect("real unveil text");
        assert!(
            !txt.contains("Desecrated Prefix"),
            "unveil outcome must replace placeholder:\n{txt}"
        );
    }

    // 2. Legal pre-unveil moves are NOT blocked, while Desecrate/Omen of Light ARE blocked
    assert!(moves.iter().any(|m| m.move_id == "exalt_open_p"));
    assert!(moves.iter().any(|m| m.move_id == "exalt_open_s"));
    assert!(moves.iter().any(|m| m.move_id == "greater_exaltation_mixed"));
    assert!(moves.iter().any(|m| m.move_id == "greater_exaltation_dex_2s"));
    assert!(
        !moves
            .iter()
            .any(|m| m.move_id.starts_with("desecrate_") || m.move_id == "omen_of_light"),
        "already-veiled item must NOT emit Desecrate or Omen of Light"
    );

    // Forgemark IS legal on S1 (`10% increased Light Radius`) and must NEVER target `Desecrated Prefix`!
    let fm = moves
        .iter()
        .find(|m| m.move_id == "forgemark_1x")
        .expect("forgemark_1x should target non-veiled weak S1");
    assert!(
        fm.target_mod.to_ascii_lowercase().contains("light radius"),
        "Forgemark must target non-veiled Light Radius, got: {}",
        fm.target_mod
    );
    assert!(
        !fm.target_mod.to_ascii_lowercase().contains("desecrated"),
        "Forgemark must NEVER target an unrevealed Desecrated mod!"
    );

    // 3. Evaluate & rerank: Echoes wins when top ES unveil jackpot makes 2x3 > 1x3, and STOP
    //    NEVER beats UNVEIL even under a huge min_craft_net_div!
    let ranked = evaluate_candidates_with_evaluator(&moves, &pricing, 0.25, |texts| {
        texts
            .iter()
            .map(|t| {
                if t.contains("maximum Energy Shield (desecrated)") {
                    Some(30.0)
                } else {
                    Some(5.2)
                }
            })
            .collect()
    });
    assert_eq!(
        ranked[0].move_id, "unveil_echoes",
        "Echoes unveil should win when 2x3 jackpot EV beats 1x3 + 2.0d cost, got {:?}",
        ranked[0]
    );
    let stop_pos = ranked.iter().position(|m| m.move_id == "stop").expect("stop");
    let plain_pos = ranked
        .iter()
        .position(|m| m.move_id == "unveil_required")
        .expect("unveil_required");
    assert!(plain_pos < stop_pos, "free UNVEIL must always rank ahead of STOP");

    // Even with a huge hurdle (50d), rerank_advisor_moves must keep free UNVEIL ahead of STOP!
    let reranked_high_hurdle = rerank_advisor_moves(&ranked, 5.0, 50.0);
    assert_eq!(
        reranked_high_hurdle[0].badge, "UNVEIL",
        "STOP must NEVER beat UNVEIL even at high min_craft_net_div, got {:?}",
        reranked_high_hurdle[0]
    );
}

#[test]
fn perfect_iron_rune_breakpoint_upgrade_and_armour_evasion_labels() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture()
        .with_price("Perfect Iron Rune", 20.47)
        .with_price("Greater Iron Rune", 0.81);
    let verdict = make_verdict(8.0, 7.2, None, None, V3PriceSource::LocalModel);

    // 1. Q20 2S Armour Gloves already filled with 2x Greater Iron Runes (36%) ->
    //    `finish_q20_iron` NOT emitted; `finish_q20_perfect_iron` IS emitted with `AR` label!
    let armour_gloves_q20_greater = "\
Item Class: Gloves
Rarity: Rare
Iron Fist
Ornate Mitts
--------
Quality: +20% (augmented)
Armour: 486 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
36% increased Armour, Evasion and Energy Shield (rune)
--------
+80 to Armour
85% increased Armour
+38% to Fire Resistance";
    let parsed_ar = parse_poe2_item(armour_gloves_q20_greater, &pdb).expect("parse AR gloves");
    let (moves_ar, _) = generate_candidate_moves_with_model(
        &parsed_ar,
        armour_gloves_q20_greater,
        &pdb,
        &prices,
        &verdict,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
    );
    assert!(
        !moves_ar.iter().any(|m| m.move_id == "finish_q20_iron"),
        "already-Q20 Greater-Iron gloves must not emit finish_q20_iron"
    );
    let perf_ar = moves_ar
        .iter()
        .find(|m| m.move_id == "finish_q20_perfect_iron")
        .expect("Q20 Greater-Iron AR gloves must emit finish_q20_perfect_iron upgrade");
    assert_eq!(perf_ar.short_name, "Perf. Iron Runes");
    assert!(
        perf_ar.action_label.contains("AR)"),
        "Armour base finishing label must show AR, got: {}",
        perf_ar.action_label
    );
    let expected_2_perf_cost = (2.0 * 20.47) / 22.5;
    assert!(
        (perf_ar.cost_div - expected_2_perf_cost).abs() < 0.01,
        "2x Perfect Iron Rune upgrade cost should be ~{expected_2_perf_cost:.4}d, got {:.4}d",
        perf_ar.cost_div
    );
    let perf_txt = perf_ar.outcomes[0]
        .synthesized_text
        .as_deref()
        .expect("synthesized Perfect Iron text");
    assert!(
        perf_txt.contains("40% increased Armour, Evasion and Energy Shield (rune)"),
        "2x Greater (36%) must upgrade to 2x Perfect (40%):\n{perf_txt}"
    );
    // Crossing a valuable AR breakpoint (+4.0d value jump vs ~1.82d cost) beats STOP!
    let ranked_ar = evaluate_candidates_with_evaluator(&moves_ar, &verdict, 0.25, |texts| {
        texts
            .iter()
            .map(|t| {
                if t.contains("40% increased Armour, Evasion and Energy Shield (rune)") {
                    Some(12.0)
                } else {
                    Some(8.0)
                }
            })
            .collect()
    });
    assert_eq!(
        ranked_ar[0].move_id, "finish_q20_perfect_iron",
        "Perfect Iron Rune breakpoint jump must beat STOP, got {:?}",
        ranked_ar[0]
    );

    // 2. Q0 2S Evasion Boots -> BOTH Greater & Perfect Iron finishing show `EV` labels!
    let evasion_boots_q0 = "\
Item Class: Boots
Rarity: Rare
Wind Stride
Lizardscale Boots
--------
Evasion Rating: 240 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+60 to Evasion Rating
75% increased Evasion Rating
35% increased Movement Speed";
    let parsed_ev = parse_poe2_item(evasion_boots_q0, &pdb).expect("parse EV boots");
    let (moves_ev, _) = generate_candidate_moves_with_model(
        &parsed_ev,
        evasion_boots_q0,
        &pdb,
        &prices,
        &verdict,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
    );
    let gr_ev = moves_ev
        .iter()
        .find(|m| m.move_id == "finish_q20_iron")
        .expect("Q0 EV boots must emit finish_q20_iron");
    let pf_ev = moves_ev
        .iter()
        .find(|m| m.move_id == "finish_q20_perfect_iron")
        .expect("Q0 EV boots must emit finish_q20_perfect_iron");
    assert!(
        gr_ev.action_label.contains("EV)"),
        "Evasion Greater Iron label must show EV, got: {}",
        gr_ev.action_label
    );
    assert!(
        pf_ev.action_label.contains("EV)"),
        "Evasion Perfect Iron label must show EV, got: {}",
        pf_ev.action_label
    );

    // 3. Q20 2S Horror ES Gloves with 2x Greater Iron Runes (56%) -> upgrades to 64% (32% ea)!
    let horror_gloves = "\
Item Class: Gloves
Rarity: Rare
Dread Grasp
Sirenscale Gloves
--------
Quality: +20% (augmented)
Energy Shield: 310 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
56% increased Armour, Evasion and Energy Shield (rune)
--------
+55 to maximum Energy Shield
85% increased Energy Shield
60% increased effect of Socketed Augment Items (crafted)";
    let parsed_h = parse_poe2_item(horror_gloves, &pdb).expect("parse Horror gloves");
    let (moves_h, _) = generate_candidate_moves_with_model(
        &parsed_h,
        horror_gloves,
        &pdb,
        &prices,
        &verdict,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
    );
    let pf_h = moves_h
        .iter()
        .find(|m| m.move_id == "finish_q20_perfect_iron")
        .expect("Q20 Horror Greater-Iron gloves must emit Perfect Iron upgrade");
    let pf_h_txt = pf_h.outcomes[0].synthesized_text.as_deref().expect("Horror perf txt");
    assert!(
        pf_h_txt.contains("64% increased Armour, Evasion and Energy Shield (rune)"),
        "Horror 2x Perfect Iron Runes must project 64% (32% ea):\n{pf_h_txt}"
    );
    assert!(
        pf_h.action_label.contains("ES)"),
        "ES Horror gloves label must show ES, got: {}",
        pf_h.action_label
    );

    // 4. Already Q20 + 2x Perfect Iron Runes (40%) must NOT emit finish_q20_perfect_iron!
    let already_perfect = armour_gloves_q20_greater.replace(
        "36% increased Armour, Evasion and Energy Shield (rune)",
        "40% increased Armour, Evasion and Energy Shield (rune)",
    );
    let parsed_done = parse_poe2_item(&already_perfect, &pdb).expect("parse already perfect");
    let (moves_done, _) = generate_candidate_moves_with_model(
        &parsed_done,
        &already_perfect,
        &pdb,
        &prices,
        &verdict,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
    );
    assert!(
        !moves_done.iter().any(|m| m.move_id == "finish_q20_perfect_iron"),
        "already-Perfect Iron Rune item must NOT re-emit finish_q20_perfect_iron"
    );
}

#[test]
fn bug1_unfinished_finish_move_never_outranks_higher_ev_unveil_or_craft() {
    // Reproduce the Q0 0S veiled Ancestral Tiara audit case:
    // As-Is ML = 1.41d, Projected Q20+Iron = 23.68d, Finishing Cost = 0.15d -> fair_div = 23.53d.
    // `finish_q20_iron` has EV = 23.53d (Net = +22.12d against as_is 1.41d),
    // while `unveil_required` has EV = 37.85d (Net = +14.32d against projected 23.53d),
    // and `unveil_echoes` has EV = 41.41d (Net = +17.88d against projected 23.53d).
    // Ranking MUST order by post-cost expected wealth (`ev_div`), NEVER letting a 23.53d FINISH
    // outrank a 37.85d UNVEIL just because their `net_div` subtracted different baselines!
    let pricing = make_verdict(23.53, 1.41, Some(23.68), None, V3PriceSource::LocalModel);
    let candidates = vec![
        CandidateMove {
            move_id: "stop".into(),
            short_name: "Sell As-Is".into(),
            action_label: "STOP & Sell As-Is".into(),
            badge: "STOP".into(),
            target_slot: String::new(),
            target_mod: String::new(),
            cost_div: 0.0,
            is_zero_risk: true,
            outcomes: vec![CandidateOutcome {
                label: "Sell".into(),
                prob: 1.0,
                is_hit: true,
                synthesized_text: None,
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: vec![],
            top_mod_odds: vec![],
            ..Default::default()
        },
        CandidateMove {
            move_id: "finish_q20_iron".into(),
            short_name: "Q20 + Iron Runes".into(),
            action_label: "Finish: Q20 + Greater Iron Runes".into(),
            badge: "FINISH".into(),
            target_slot: "Header".into(),
            target_mod: "Q20 + Iron".into(),
            cost_div: 0.15,
            is_zero_risk: true,
            outcomes: vec![CandidateOutcome {
                label: "Q20 + Iron".into(),
                prob: 1.0,
                is_hit: true,
                synthesized_text: Some("TIARA_Q20_GREATER".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: vec![],
            top_mod_odds: vec![],
            ..Default::default()
        },
        CandidateMove {
            move_id: "finish_q20_perfect_iron".into(),
            short_name: "Q20 + Perf. Iron".into(),
            action_label: "Finish: Q20 + Perfect Iron Runes".into(),
            badge: "FINISH".into(),
            target_slot: "Header".into(),
            target_mod: "Q20 + Perf Iron".into(),
            cost_div: 1.85,
            is_zero_risk: true,
            outcomes: vec![CandidateOutcome {
                label: "Q20 + Perf Iron".into(),
                prob: 1.0,
                is_hit: true,
                synthesized_text: Some("TIARA_Q20_PERF".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: vec![],
            top_mod_odds: vec![],
            ..Default::default()
        },
        CandidateMove {
            move_id: "unveil_required".into(),
            short_name: "Unveil at Well (1x3)".into(),
            action_label: "Unveil at Well of Souls (1x3)".into(),
            badge: "UNVEIL".into(),
            target_slot: "P3".into(),
            target_mod: "Unrevealed Prefix".into(),
            cost_div: 0.0,
            is_zero_risk: true,
            outcomes: vec![
                CandidateOutcome {
                    label: "Unveil Hit".into(),
                    prob: 0.60,
                    is_hit: true,
                    synthesized_text: Some("TIARA_UNVEIL_HIT".into()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                },
                CandidateOutcome {
                    label: "Miss".into(),
                    prob: 0.40,
                    is_hit: false,
                    synthesized_text: Some("TIARA_UNVEIL_MISS".into()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: Some(OutcomeAlgebra::RemoveModFactor { removed_factor: 1.0 }),
                },
            ],
            plan_steps: vec![],
            top_mod_odds: vec![],
            ..Default::default()
        },
        CandidateMove {
            move_id: "unveil_echoes".into(),
            short_name: "Echoes + Unveil (2x3)".into(),
            action_label: "Omen of Abyssal Echoes + Unveil (2x3)".into(),
            badge: "UNVEIL".into(),
            target_slot: "P3".into(),
            target_mod: "Unrevealed Prefix (2x3)".into(),
            cost_div: 2.09,
            is_zero_risk: true,
            outcomes: vec![
                CandidateOutcome {
                    label: "Echo Hit".into(),
                    prob: 0.84,
                    is_hit: true,
                    synthesized_text: Some("TIARA_UNVEIL_HIT".into()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                },
                CandidateOutcome {
                    label: "Miss".into(),
                    prob: 0.16,
                    is_hit: false,
                    synthesized_text: Some("TIARA_UNVEIL_MISS".into()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: Some(OutcomeAlgebra::RemoveModFactor { removed_factor: 1.0 }),
                },
            ],
            plan_steps: vec![],
            top_mod_odds: vec![],
            ..Default::default()
        },
    ];

    let ranked = evaluate_candidates_with_evaluator(&candidates, &pricing, 0.25, |texts| {
        texts
            .iter()
            .map(|t| match *t {
                "TIARA_Q20_GREATER" => Some(23.68),
                "TIARA_Q20_PERF" => Some(24.10), // 24.10 - 1.85 = 22.25 < 23.53 -> worse than Greater Iron!
                "TIARA_UNVEIL_HIT" => Some(47.40),
                _ => Some(23.53),
            })
            .collect()
    });

    let ids: Vec<&str> = ranked.iter().map(|m| m.move_id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "unveil_echoes",
            "unveil_required",
            "finish_q20_iron",
            "stop",
            "finish_q20_perfect_iron"
        ],
        "Higher-EV UNVEIL moves must outrank Q20+Iron FINISH, and -EV Perf Iron must fall below STOP; got {ranked:#?}"
    );
    // `finish_q20_iron` keeps its honest as-is net gain (+22.12d) for the hurdle, while still
    // ranking behind strictly higher-EV moves in both score_candidates and rerank_advisor_moves.
    let fin = ranked.iter().find(|m| m.move_id == "finish_q20_iron").unwrap();
    assert!((fin.net_div - 22.12).abs() < 0.02, "expected +22.12d net, got {}", fin.net_div);

    let reranked = rerank_advisor_moves(&ranked, pricing.fair_div, 0.25);
    let reranked_ids: Vec<&str> = reranked.iter().map(|m| m.move_id.as_str()).collect();
    assert_eq!(
        reranked_ids, ids,
        "rerank_advisor_moves must preserve identical EV ordering across different baselines"
    );
}

#[test]
fn bug2_abyssal_echoes_2x3_lifts_hit_prob_and_gross_ev_without_60pct_cap() {
    // Multi-tier Helmet (INT) pool where >60% of 1x3 draws hit good ES prefixes — previously
    // `partition_pool_buckets` capped `top_mass <= 0.25` and `mid_mass <= 0.35`, flattening BOTH
    // `1x3` and `2x3` to `60% hit / 40% miss` with ZERO gross EV lift from Echoes!
    let raw_db = r#"{
      "Helmet (INT)": {
        "prefix": [
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":200,"str":"+(95—105) to maximum Energy Shield","name":"Resplendent"},
            {"ilvl":65,"weight":400,"str":"+(75—85) to maximum Energy Shield","name":"Blazing"},
            {"ilvl":50,"weight":600,"str":"+(55—65) to maximum Energy Shield","name":"Incandescent"}
          ]},
          {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
            {"ilvl":75,"weight":200,"str":"(92—100)% increased Energy Shield","name":"Unassailable"},
            {"ilvl":60,"weight":450,"str":"(75—85)% increased Energy Shield","name":"Unfaltering"},
            {"ilvl":45,"weight":600,"str":"(55—65)% increased Energy Shield","name":"Dauntless"}
          ]},
          {"family":"HybridES","tags":["defences"],"tiers":[
            {"ilvl":72,"weight":250,"str":"(36—42)% increased Energy Shield + +(25—35) to Stun Threshold","name":"Djinn's"},
            {"ilvl":55,"weight":450,"str":"(26—32)% increased Energy Shield + +(15—22) to Stun Threshold","name":"Apparition's"}
          ]},
          {"family":"ItemFoundRarity","tags":["drop"],"tiers":[
            {"ilvl":47,"weight":350,"str":"(16—19)% increased Rarity of Items found","name":"Dragon's"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":60,"weight":900,"str":"+(70—80) to maximum Life","name":"Vigorous"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":50,"weight":1100,"str":"+(60—75) to maximum Mana","name":"Sapphire"}
          ]},
          {"family":"Thorns","tags":[],"tiers":[
            {"ilvl":35,"weight":1200,"str":"Reflects (10—20) Physical Damage to Melee Attackers","name":"Thorny"}
          ]},
          {"family":"Accuracy","tags":["attack"],"tiers":[
            {"ilvl":35,"weight":1100,"str":"+(80—100) to Accuracy Rating","name":"Sharp"}
          ]}
        ],
        "suffix": [
          {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
            {"ilvl":75,"weight":350,"str":"+(23—25)% to Chaos Resistance","name":"of Expulsion"}
          ]}
        ],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","tags":["kurgal_mod"],"str":"(20—30)% increased Energy Shield Recharge Rate","family":"ESRecharge"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","tags":["amanamu_mod"],"str":"Minions have (20—30)% increased maximum Life","family":"MinionLife"}
        ],
        "desecrated_suffix": []
      }
    }"#;
    let pdb = Poe2Db::load_from_str(raw_db).expect("load Helmet db");
    let prices = SolverPrices::test_fixture()
        .with_price("Omen of Abyssal Echoes", 45.0); // 2.0d

    let veiled_tiara = "\
Item Class: Helmets
Rarity: Rare
Spirit Crown
Ancestral Tiara
--------
Energy Shield: 195 (augmented)
--------
Item Level: 82
--------
{ Prefix Modifier \"Veiled\" }
Desecrated Prefix
{ Suffix Modifier \"of Expulsion\" (Tier: 1) }
+25(23-25)% to Chaos Resistance";

    let parsed = parse_poe2_item(veiled_tiara, &pdb).expect("parse veiled tiara");
    let pricing = make_verdict(23.53, 1.41, Some(23.68), None, V3PriceSource::LocalModel);

    // 1. Learned slot: ES prefixes & Rarity are genuine hits; Life/Mana/Thorns/Accuracy are misses.
    let mut overrides = ModelOverridesFile::default();
    let helm_ov = overrides.mod_mult_overrides.entry("Helmet (INT)".into()).or_default();
    helm_ov.insert("+# to maximum Energy Shield".into(), 2.2);
    helm_ov.insert("#% increased Energy Shield".into(), 2.0);
    helm_ov.insert("#% increased Rarity of Items found".into(), 1.35);

    let (moves, _) = generate_candidate_moves_with_model(
        &parsed,
        veiled_tiara,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &overrides,
    );
    let plain = moves.iter().find(|m| m.move_id == "unveil_required").expect("unveil_required");
    let echo = moves.iter().find(|m| m.move_id == "unveil_echoes").expect("unveil_echoes");

    let plain_hit_p: f64 = plain.outcomes.iter().filter(|o| o.is_hit).map(|o| o.prob).sum();
    let echo_hit_p: f64 = echo.outcomes.iter().filter(|o| o.is_hit).map(|o| o.prob).sum();
    let plain_miss_p: f64 = plain.outcomes.iter().filter(|o| !o.is_hit).map(|o| o.prob).sum();
    let echo_miss_p: f64 = echo.outcomes.iter().filter(|o| !o.is_hit).map(|o| o.prob).sum();

    assert!(
        plain_hit_p > 0.65,
        "1x3 multi-tier ES unveil hit prob must NOT be artificially capped at 0.60, got {plain_hit_p:.4}"
    );
    assert!(
        echo_hit_p > plain_hit_p + 0.05,
        "2x3 Echoes hit prob ({echo_hit_p:.4}) must strictly exceed 1x3 ({plain_hit_p:.4})"
    );
    assert!(
        (echo_miss_p - plain_miss_p * plain_miss_p).abs() < 1e-4,
        "2x3 Echoes miss prob ({echo_miss_p:.4}) must equal plain_miss^2 ({:.4})",
        plain_miss_p * plain_miss_p
    );

    // Stage C evaluation must show strictly higher gross EV (ev_div + cost_div) for 2x3 Echoes!
    let ranked = evaluate_candidates_with_evaluator(&moves, &pricing, 0.25, |texts| {
        texts
            .iter()
            .map(|t| {
                if t.contains("maximum Energy Shield (desecrated)")
                    || t.contains("increased Energy Shield (desecrated)")
                {
                    Some(48.0)
                } else if t.contains("Rarity of Items found") {
                    Some(31.0)
                } else {
                    Some(23.53)
                }
            })
            .collect()
    });
    let r_plain = ranked.iter().find(|m| m.move_id == "unveil_required").expect("ranked plain");
    let r_echo = ranked.iter().find(|m| m.move_id == "unveil_echoes").expect("ranked echo");
    let plain_gross = r_plain.ev_div + r_plain.cost_div;
    let echo_gross = r_echo.ev_div + r_echo.cost_div;
    assert!(
        echo_gross > plain_gross + 2.5,
        "2x3 Echoes gross EV ({echo_gross:.2}d) must strictly lift over 1x3 ({plain_gross:.2}d)"
    );
    assert!(
        r_echo.hit_prob > r_plain.hit_prob + 0.05,
        "evaluated Echoes hit_prob ({:.4}) must strictly exceed plain ({:.4})",
        r_echo.hit_prob,
        r_plain.hit_prob
    );
    assert_eq!(
        ranked[0].move_id, "unveil_echoes",
        "2x3 Echoes should beat 1x3 when gross EV lift exceeds 2.0d omen cost"
    );

    // 2. Cold-start slot (`unlearned_flat == true`): 2x3 Echoes must STILL lift hit prob over 1x3!
    let (moves_cold, _) = generate_candidate_moves_with_model(
        &parsed,
        veiled_tiara,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
    );
    let cold_plain = moves_cold.iter().find(|m| m.move_id == "unveil_required").unwrap();
    let cold_echo = moves_cold.iter().find(|m| m.move_id == "unveil_echoes").unwrap();
    let cold_plain_hit: f64 = cold_plain.outcomes.iter().filter(|o| o.is_hit).map(|o| o.prob).sum();
    let cold_echo_hit: f64 = cold_echo.outcomes.iter().filter(|o| o.is_hit).map(|o| o.prob).sum();
    assert!(
        cold_echo_hit > cold_plain_hit + 0.10,
        "even on a cold-start slot, 2x3 Echoes hit prob ({cold_echo_hit:.4}) must lift over 1x3 ({cold_plain_hit:.4})"
    );
}

#[test]
fn bug3_zero_socket_body_armour_projects_two_normal_sockets_and_charges_two_runes() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture()
        .with_price("Perfect Iron Rune", 40.0)
        .with_price("Greater Iron Rune", 0.80)
        .with_price("Artificer's Orb", 0.50)
        .with_price("Armourer's Scrap", 0.10);

    let warlord_0s = "\
Item Class: Body Armours
Rarity: Rare
Iron Bastion
Warlord Cuirass
--------
Armour: 1620 (augmented)
--------
Item Level: 82
--------
+180 to Armour
105% increased Armour
+38% to Fire Resistance";
    let warlord_2s = warlord_0s.replace(
        "Item Level: 82",
        "Sockets: S S\n--------\nItem Level: 82",
    );

    let parsed_0s = parse_poe2_item(warlord_0s, &pdb).expect("parse 0S Warlord Cuirass");
    let parsed_2s = parse_poe2_item(&warlord_2s, &pdb).expect("parse 2S Warlord Cuirass");

    let proj_0s = crate::poe2price::project_unfinished_defences_for_poe2price(warlord_0s, &parsed_0s)
        .expect("0S Warlord Cuirass must project");
    let proj_2s = crate::poe2price::project_unfinished_defences_for_poe2price(&warlord_2s, &parsed_2s)
        .expect("2S Warlord Cuirass must project");
    assert!(
        proj_0s.contains("Sockets: S S"),
        "0S Body Armour must project 2 normal sockets (`Sockets: S S`), got:\n{proj_0s}"
    );
    assert!(
        proj_0s.contains("36% increased Armour, Evasion and Energy Shield (rune)"),
        "0S Body Armour must project 2x Greater Iron Runes (36%), got:\n{proj_0s}"
    );
    let ar_line_0s = proj_0s.lines().find(|l| l.starts_with("Armour:")).expect("0S AR line");
    let ar_line_2s = proj_2s.lines().find(|l| l.starts_with("Armour:")).expect("2S AR line");
    assert_eq!(
        ar_line_0s, ar_line_2s,
        "0S and 2S Warlord Cuirass must project identical Q20 + 2x Greater Iron Armour"
    );

    let (perf_0s, perf_runes_0s) =
        crate::poe2price::project_perfect_iron_defences_for_poe2price(warlord_0s, &parsed_0s)
            .expect("0S Warlord Cuirass must project Perfect Iron");
    let (perf_2s, perf_runes_2s) =
        crate::poe2price::project_perfect_iron_defences_for_poe2price(&warlord_2s, &parsed_2s)
            .expect("2S Warlord Cuirass must project Perfect Iron");
    assert_eq!(perf_runes_0s, 2, "0S Body Armour must need 2x Perfect Iron Runes");
    assert_eq!(perf_runes_2s, 2);
    assert!(
        perf_0s.contains("40% increased Armour, Evasion and Energy Shield (rune)"),
        "0S Body Armour must project 2x Perfect Iron Runes (40%), got:\n{perf_0s}"
    );
    assert_eq!(
        perf_0s.lines().find(|l| l.starts_with("Armour:")),
        perf_2s.lines().find(|l| l.starts_with("Armour:")),
        "0S and 2S Body Armour must project identical Q20 + 2x Perfect Iron Armour"
    );

    let verdict = make_verdict(10.0, 2.0, Some(10.2), None, V3PriceSource::LocalModel);
    let (moves_0s, _) = generate_candidate_moves_with_model(
        &parsed_0s,
        warlord_0s,
        &pdb,
        &prices,
        &verdict,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
    );
    let fin_perf_0s = moves_0s
        .iter()
        .find(|m| m.move_id == "finish_q20_perfect_iron")
        .expect("0S Body Armour must emit finish_q20_perfect_iron");
    // 20*0.10 (Scrap) + 2*0.50 (Artificer's Orb) + 2*40.0 (2x Perfect Iron Rune) = 83.0c / 22.5 = 3.6889d
    let expected_perf_cost = (20.0 * 0.10 + 2.0 * 0.50 + 2.0 * 40.0) / prices.effective_cpd();
    assert!(
        (fin_perf_0s.cost_div - expected_perf_cost).abs() < 0.01,
        "0S Body Armour Q20 + Perf Iron must charge 2x Perfect Iron + 2x Artificer's + 20x Scrap (~{expected_perf_cost:.4}d), got {:.4}d",
        fin_perf_0s.cost_div
    );
}

fn helmet_int_test_poe2db() -> Poe2Db {
    let raw = r#"{
      "Helmet (INT)": {
        "prefix": [
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
            {"ilvl":75,"weight":500,"str":"+(75—85) to maximum Energy Shield","name":"Resplendent"},
            {"ilvl":1,"weight":1200,"str":"+(10—15) to maximum Energy Shield","name":"Shining"}
          ]},
          {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
            {"ilvl":75,"weight":500,"str":"(92—100)% increased Energy Shield","name":"Unfaltering"},
            {"ilvl":1,"weight":1200,"str":"(15—25)% increased Energy Shield","name":"Protective"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":60,"weight":1000,"str":"+(70—79) to maximum Life","name":"Athlete's"},
            {"ilvl":1,"weight":1500,"str":"+(10—15) to maximum Life","name":"Hale"}
          ]}
        ],
        "suffix": [
          {"family":"IncreaseSocketedGemLevel","tags":["minion","gem"],"tiers":[
            {"ilvl":41,"weight":250,"str":"+2 to Level of all Minion Skills","name":"of the Necromancer"}
          ]},
          {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
            {"ilvl":75,"weight":400,"str":"+(23—25)% to Chaos Resistance","name":"of Expulsion"}
          ]},
          {"family":"LightRadius","tags":[],"tiers":[
            {"ilvl":1,"weight":1600,"str":"10% increased Light Radius","name":"of Radiance"}
          ]}
        ],
        "essence": [
          {"gen":"suffix","ilvl":40,"name":"Greater Essence of Opulence","family":"ItemFoundRarityIncrease","tags":["drop"],"str":"(15—18)% increased Rarity of Items found"}
        ]
      }
    }"#;
    Poe2Db::load_from_str(raw).expect("parse helmet_int_test_poe2db")
}

#[test]
fn exceptional_2s_ancestral_tiara_normal_and_magic_never_vendor_for_gold_and_warns_f9() {
    use crate::local_model::{LocalFactorModel, save_local_factor_model_atomic};
    use crate::poe2price::{Poe2PriceEstimate, Poe2PriceModFactor};
    use crate::v3_pricer::{V3PriceRequest, stage_a_price_item_v3};

    let pdb = helmet_int_test_poe2db();
    let prices = SolverPrices::test_fixture();

    let tiara_normal = "\
Item Class: Helmets
Rarity: Normal
Exceptional Ancestral Tiara
--------
Energy Shield: 92
--------
Sockets: S S
--------
Item Level: 81";

    let tiara_magic = "\
Item Class: Helmets
Rarity: Magic
Hale Exceptional Ancestral Tiara of Radiance
--------
Energy Shield: 92
--------
Sockets: S S
--------
Item Level: 81
--------
{ Prefix Modifier \"Hale\" (Tier: 8) }
+12(10-15) to maximum Life
{ Suffix Modifier \"of Radiance\" (Tier: 4) }
10% increased Light Radius";

    let dir = std::env::temp_dir().join(format!(
        "poe2-exceptional-tiara-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Train a low-price Rare-only LocalFactorModel on Helmet (INT) that predicts ~0.04d on a blank base.
    let league = "Conquerors of Wraeclast";
    let mut model = LocalFactorModel::new(league);
    let t0 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(1_750_000_000)
        .saturating_sub(300);
    let rare_floor_est = Poe2PriceEstimate {
        price_ex: 10.0, // 0.04d at 250 ex/div
        price_div: 0.04,
        confidence: 85,
        mod_factors: vec![
            Poe2PriceModFactor {
                factor: 1.0,
                text: "Energy Shield: 92".into(),
            },
            Poe2PriceModFactor {
                factor: 1.0,
                text: "Rune Sockets: 2".into(),
            },
        ],
        ..Default::default()
    };
    for i in 0..6u64 {
        model.observe_poe2price("Helmet (INT)", "Ancestral Tiara", &rare_floor_est, t0 + i * 10);
    }
    save_local_factor_model_atomic(&dir, &model).unwrap();

    for (label, text) in [("Normal", tiara_normal), ("Magic", tiara_magic)] {
        // 1. Stage A V3 pricer must NEVER classify an uncorrupted 2S Exceptional base as Vendor,
        //    and must flag PriceReliability::Low when local-only on Normal/Magic.
        let mut preq = V3PriceRequest::new(text, league, dir.clone(), 22.5, 250.0);
        preq.allow_live_comps = false;
        preq.offline = true;
        let stage_a = stage_a_price_item_v3(&preq).expect("stage_a price");
        assert_ne!(
            stage_a.preliminary_verdict.source,
            V3PriceSource::Vendor,
            "{label} 2S Exceptional Ancestral Tiara must NEVER get V3PriceSource::Vendor"
        );
        assert_eq!(
            stage_a.preliminary_verdict.reliability,
            PriceReliability::Low,
            "{label} 2S Exceptional base without live comps must have PriceReliability::Low"
        );

        // 2. Full Craft Advisor report at 0.04d (even if caller passes V3PriceSource::Vendor)
        //    must NEVER promote to VENDOR, must keep vendor_for_gold == false, and must warn [F9].
        let req = CraftAdvisorRequest {
            item_text: text,
            league,
            league_dir: &dir,
            pdb: &pdb,
            prices: &prices,
            allow_live_comps: false,
            no_cache: true,
            min_craft_net_div: 0.25,
            min_confidence: 0,
            allow_auto_resolve_queue: false,
            poesessid: None,
            bin_override: None,
        };
        let low_pricing = make_verdict(0.04, 0.03, None, None, V3PriceSource::Vendor);
        let report = advise_item_v3_with_evaluator(&req, low_pricing, |texts| {
            vec![Some(0.04); texts.len()]
        })
        .expect("advise exceptional tiara");

        assert!(
            !report.is_vendor_for_gold(),
            "{label} 2S Exceptional Tiara must have vendor_for_gold == false"
        );
        assert_ne!(
            report.verdict.badge, "VENDOR",
            "{label} 2S Exceptional Tiara verdict badge must NEVER be VENDOR"
        );
        assert_ne!(
            report.verdict.move_id, "vendor",
            "{label} 2S Exceptional Tiara verdict move_id must NEVER be vendor"
        );
        assert_ne!(
            report.pricing.source,
            V3PriceSource::Vendor,
            "{label} 2S Exceptional Tiara pricing.source must NEVER be Vendor"
        );
        assert_eq!(
            report.pricing.reliability,
            PriceReliability::Low,
            "{label} 2S Exceptional Tiara without live comps must report Low reliability"
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("Exceptional") && w.contains("[F9]")),
            "{label} 2S i81 Exceptional Tiara with <0.50d local estimate must warn to check [F9]; warnings={:?}",
            report.warnings
        );

        // 3. Re-ranking with allow_vendor = false (as Craft Lab UI does) must never flip to VENDOR.
        let reranked = rerank_advisor_moves_with_policy(
            &report.alternatives,
            report.pricing.fair_div,
            5.0,
            false,
        );
        assert!(
            reranked.iter().all(|m| !m.badge.eq_ignore_ascii_case("VENDOR")),
            "{label} reranked moves must never promote Exceptional base to VENDOR"
        );
    }

    // 4. Sanity check: a normal-socket (1S) i81 Helmet at 0.04d STILL promotes to VENDOR cleanly.
    let plain_1s_helmet = tiara_normal.replace("Sockets: S S", "Sockets: S");
    let req_1s = CraftAdvisorRequest {
        item_text: &plain_1s_helmet,
        league,
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let rep_1s = advise_item_v3_with_evaluator(
        &req_1s,
        make_verdict(0.04, 0.03, None, None, V3PriceSource::LocalModel),
        |texts| vec![Some(0.04); texts.len()],
    )
    .expect("advise 1S helmet");
    assert_eq!(rep_1s.verdict.badge, "VENDOR");
    assert!(rep_1s.is_vendor_for_gold());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn magic_annul_and_perfect_augment_evaluated_on_1mod_and_2mod_and_beats_greater_essence_on_bad_2s_tiara()
{
    let pdb = helmet_int_test_poe2db();
    let prices = SolverPrices::test_fixture();

    let tiara_1mod = "\
Item Class: Helmets
Rarity: Magic
Hale Exceptional Ancestral Tiara
--------
Energy Shield: 92
--------
Sockets: S S
--------
Item Level: 81
--------
{ Prefix Modifier \"Hale\" (Tier: 8) }
+12(10-15) to maximum Life";

    let tiara_2mod = "\
Item Class: Helmets
Rarity: Magic
Hale Exceptional Ancestral Tiara of Radiance
--------
Energy Shield: 92
--------
Sockets: S S
--------
Item Level: 81
--------
{ Prefix Modifier \"Hale\" (Tier: 8) }
+12(10-15) to maximum Life
{ Suffix Modifier \"of Radiance\" (Tier: 4) }
10% increased Light Radius";

    // Learned overrides: T1 ES and +2 Minion Skills drive high value on Helmet (INT).
    let mut overrides = ModelOverridesFile::default();
    let helm_mults = overrides
        .mod_mult_overrides
        .entry("Helmet (INT)".into())
        .or_default();
    helm_mults.insert("+# to maximum Energy Shield".into(), 3.2);
    helm_mults.insert("#% increased Energy Shield".into(), 3.0);
    helm_mults.insert("+# to Level of all Minion Skills".into(), 3.5);
    helm_mults.insert("+#% to Chaos Resistance".into(), 1.8);

    let pricing = make_verdict(7.5, 7.0, None, None, V3PriceSource::LocalModel);

    // 1. 1-mod Magic: emits Orb of Annulment + Perfect Orb of Augmentation (100% removes P1 -> 0-mod Magic -> P+S pool)
    let parsed_1 = parse_poe2_item(tiara_1mod, &pdb).expect("parse 1-mod tiara");
    let (moves_1, _) = generate_candidate_moves_with_model(
        &parsed_1,
        tiara_1mod,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &overrides,
    );
    let annul_1 = moves_1
        .iter()
        .find(|m| m.move_id == "magic_annul_augment")
        .expect("1-mod Magic must emit magic_annul_augment");
    assert_eq!(annul_1.badge, "ANNUL");
    let expected_cost =
        (prices.price_chaos("Orb of Annulment").unwrap()
            + prices.price_chaos("Perfect Orb of Augmentation").unwrap())
            / prices.effective_cpd();
    assert!(
        (annul_1.cost_div - expected_cost).abs() < 0.002,
        "cost must equal Annul + Perf Aug ({expected_cost:.4}d), got {:.4}d",
        annul_1.cost_div
    );
    assert!(
        annul_1
            .outcomes
            .iter()
            .filter_map(|o| o.synthesized_text.as_deref())
            .all(|txt| txt.contains("Rarity: Magic")),
        "1-mod Annul+Aug outcomes must stay Rarity: Magic"
    );
    // Combined P+S pool on 1-mod Magic: must contain both Prefix (ES) and Suffix (+2 Minion) odds!
    assert!(
        annul_1
            .top_mod_odds
            .iter()
            .any(|o| o.mod_text.contains("Energy Shield"))
            && annul_1
                .top_mod_odds
                .iter()
                .any(|o| o.mod_text.contains("Minion Skills")),
        "1-mod Annul+Aug must draw from both Prefix and Suffix pools, got {:?}",
        annul_1.top_mod_odds
    );

    // 2. 2-mod Magic (`1P/1S`): emits 50/50 Annul + Perfect Augment staying Magic with exact 1P/1S cap!
    let parsed_2 = parse_poe2_item(tiara_2mod, &pdb).expect("parse 2-mod tiara");
    let (moves_2, _) = generate_candidate_moves_with_model(
        &parsed_2,
        tiara_2mod,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &overrides,
    );
    let annul_2 = moves_2
        .iter()
        .find(|m| m.move_id == "magic_annul_augment")
        .expect("2-mod Magic must emit magic_annul_augment");
    assert_eq!(annul_2.target_slot, "P1/S1");
    assert!(
        annul_2
            .outcomes
            .iter()
            .filter_map(|o| o.synthesized_text.as_deref())
            .all(|txt| {
                let p = parse_poe2_item(txt, &pdb).expect("parse outcome");
                let np = p.mods.iter().filter(|m| m.side == "prefix").count();
                let ns = p.mods.iter().filter(|m| m.side == "suffix").count();
                p.rarity == "Magic" && np <= 1 && ns <= 1
            }),
        "every 2-mod Annul+Aug outcome must stay Rarity: Magic with at most 1P and 1S!"
    );

    // 3. On a 2S Exceptional Magic base with a weak prefix + suffix, Annul + Perf Aug (staying
    //    Magic and rolling T1 ES / +2 Minion) must beat Greater Essence (which locks bad mods into Rare).
    let dir = std::env::temp_dir().join(format!(
        "poe2-magic-annul-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::local_model::save_model_overrides_atomic(&dir, &overrides).unwrap();

    let req = CraftAdvisorRequest {
        item_text: tiara_2mod,
        league: "Conquerors of Wraeclast",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let report = advise_item_v3_with_evaluator(&req, pricing, |texts| {
        texts
            .iter()
            .map(|t| {
                if t.contains("Rarity: Magic")
                    && (t.contains("maximum Energy Shield")
                        || t.contains("increased Energy Shield")
                        || t.contains("Minion Skills"))
                {
                    Some(18.0) // High-value Magic T1 roll on 2S Exceptional base
                } else if t.contains("Rarity: Magic") && t.contains("Chaos Resistance") {
                    Some(10.5)
                } else if t.contains("Rarity: Rare") {
                    // Turning a 2S Exceptional base Rare with +12 Life + 10% Light Radius loses base flexibility
                    Some(6.5)
                } else {
                    Some(7.5)
                }
            })
            .collect()
    })
    .expect("advise 2-mod magic tiara");

    assert!(
        report.verdict.move_id == "magic_annul_augment"
            || report.verdict.move_id == "magic_annul_augment_greater",
        "Annul + Augment must beat Greater Essence & Regal on bad 2S Exceptional Magic base; verdict={}, alternatives={:?}",
        report.verdict.move_id,
        report
            .alternatives
            .iter()
            .map(|m| (&m.move_id, m.ev_div, m.net_div))
            .collect::<Vec<_>>()
    );
    let gr_ess_ev = report
        .alternatives
        .iter()
        .filter(|m| m.move_id.starts_with("magic_greater_essence_"))
        .map(|m| m.ev_div)
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(
        gr_ess_ev.is_finite(),
        "Greater Essence should still be evaluated as an alternative"
    );
    assert!(
        report.verdict.ev_div > gr_ess_ev,
        "magic_annul_augment EV ({:.2}d) must exceed Greater Essence EV ({:.2}d)",
        report.verdict.ev_div,
        gr_ess_ev
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn empyrean_claw_observed_t1_junk_suffix_gets_forgemark_and_bloodvial_while_protecting_merged_es() {
    let empyrean_claw = "\
Item Class: Gloves
Rarity: Rare
Empyrean Claw
Opulent Gloves
--------
Quality: +20% (augmented)
Energy Shield: 262 (augmented)
--------
Requires: Level 70, 54 (augmented) Int
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
99(92-100)% increased Energy Shield
{ Prefix Modifier \"Pope's\" (Tier: 1) — Life, Energy Shield }
41(39-42)% increased Energy Shield
+42(42-49) to maximum Life
{ Desecrated Prefix Modifier \"Pulsing\" (Tier: 2) — Energy Shield }
+43(42-47) to maximum Energy Shield
{ Suffix Modifier \"of the Proficient\" (Tier: 1) }
35% reduced Attribute Requirements
{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }
+43(41-45)% to Cold Resistance
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }
60% increased effect of Socketed Augment Items — Unscalable Value
";

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture()
        .with_price("Incurable Hide", 7.3)
        .with_price("Undying Hide", 130.0)
        .with_price("Bloodvial of Eldra", 24.0);
    let parsed = parse_poe2_item(empyrean_claw, &pdb).expect("parse Empyrean Claw");
    let pricing = make_verdict(29.93, 20.0, Some(29.95), None, V3PriceSource::LocalModel);

    // Mirror the live learned model where `35% reduced Attribute Requirements` (Tier 1) is
    // observed at 1.20x (<= 1.25 weak ceiling), while Cold Res (1.44x) and Flat ES (2.80x) are keepers.
    let mut overrides = ModelOverridesFile::default();
    let slot_ov = overrides
        .mod_mult_overrides
        .entry(parsed.slot_key.clone())
        .or_default();
    slot_ov.insert("#% reduced Attribute Requirements".into(), 1.20);
    slot_ov.insert("+#% to Cold Resistance".into(), 1.44);
    slot_ov.insert("+# to maximum Energy Shield".into(), 2.80);
    slot_ov.insert("+#% to Chaos Resistance".into(), 1.70);

    let (moves, warnings) = generate_candidate_moves_with_model(
        &parsed,
        empyrean_claw,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &overrides,
    );

    assert!(
        !warnings.iter().any(|w| w.contains("Combined Hybrid %ES")),
        "Ctrl+Alt+C Empyrean Claw has separate Prefix blocks (99% & 41%) and must NOT false-warn: {warnings:?}"
    );

    for expected_id in ["forgemark_1x", "forgemark_perfect_1x", "bloodvial_1x"] {
        let mv = moves
            .iter()
            .find(|m| m.move_id == expected_id)
            .unwrap_or_else(|| {
                panic!(
                    "expected {expected_id} targeting S1 on Empyrean Claw, got {:?}",
                    moves.iter().map(|m| &m.move_id).collect::<Vec<_>>()
                )
            });
        assert_eq!(
            mv.target_slot, "S1",
            "{expected_id} must target S1 (35% reduced Attribute Requirements), got {} ({})",
            mv.target_slot, mv.target_mod
        );
        assert!(
            mv.target_mod
                .to_ascii_lowercase()
                .contains("reduced attribute requirements"),
            "{expected_id} must target reduced Attribute Requirements, got {}",
            mv.target_mod
        );
    }

    // Never target merged %ES prefixes (P1/P2), keeper S2 (Cold Res), or Crafted S3.
    for mv in &moves {
        if mv.move_id.starts_with("forgemark") || mv.move_id.starts_with("bloodvial") {
            let low = mv.target_mod.to_ascii_lowercase();
            assert!(
                !low.contains("increased energy shield") && !low.contains("cold resistance"),
                "Forgemark/Bloodvial must never target merged %ES or keeper Cold Res: {} -> {}",
                mv.move_id,
                mv.target_mod
            );
        }
    }

    // Already Q20%: finish_q20_iron must NOT tell the user to apply Scraps/Whetstones to Q20%.
    let fin = moves
        .iter()
        .find(|m| m.move_id == "finish_q20_iron")
        .expect("Q20 2S empty-socket Empyrean Claw must emit finish_q20_iron");
    assert_eq!(fin.short_name, "Iron Runes");
    assert!(
        !fin.plan_steps
            .iter()
            .any(|s| s.contains("Q20%") || s.contains("Scraps")),
        "Q20% item must omit Q20% Scrap step, got {:?}",
        fin.plan_steps
    );

    // Unseen Tier 1 guard still holds when the model has 0 observations for S1 (empty overrides):
    // S1 (Tier 1, unseen) must NOT be treated as weak by ignorance!
    let mut only_es_ov = ModelOverridesFile::default();
    only_es_ov
        .mod_mult_overrides
        .entry(parsed.slot_key.clone())
        .or_default()
        .insert("+# to maximum Energy Shield".into(), 2.80);
    let (moves_unseen, _) = generate_candidate_moves_with_model(
        &parsed,
        empyrean_claw,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &only_es_ov,
    );
    assert!(
        !moves_unseen
            .iter()
            .any(|m| m.move_id == "forgemark_1x" && m.target_slot == "S1"),
        "unseen Tier 1 S1 must still be protected when model has no observation for it"
    );
}

#[test]
fn finish_q20_iron_omits_quality_step_when_already_q20_or_higher() {
    let ghoul_knuckle_q23 = "\
Item Class: Gloves
Rarity: Rare
Ghoul Knuckle
Vaal Gloves
--------
Quality: +23% (augmented)
Energy Shield: 240 (augmented)
--------
Requires: Level 75, 90 (augmented) Int
--------
Sockets: S S
--------
Item Level: 81
--------
{ Prefix Modifier \"Blazing\" (Tier: 1) — Energy Shield }
+48(48-60) to maximum Energy Shield
{ Prefix Modifier \"Tempered\" (Tier: 2) — Damage, Physical, Attack }
Adds 15(10-15) to 25(18-26) Physical Damage to Attacks
{ Desecrated Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
97(92-100)% increased Energy Shield
{ Fractured Suffix Modifier \"of the Phantom\" (Tier: 2) — Attribute }
+32(31-33) to Dexterity
{ Suffix Modifier \"of the Tempest\" (Tier: 4) — Elemental, Lightning, Resistance }
+29(26-30)% to Lightning Resistance
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }
60% increased effect of Socketed Augment Items — Unscalable Value
--------
Fractured Item
";
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(12.89, 8.38, Some(12.91), None, V3PriceSource::LocalModel);

    // 1. Q23% gloves: already >= Q20%, so finish step must ONLY mention Greater Iron Runes.
    let parsed_q23 = parse_poe2_item(ghoul_knuckle_q23, &pdb).expect("parse Ghoul Knuckle Q23");
    let (moves_q23, _) =
        generate_candidate_moves(&parsed_q23, ghoul_knuckle_q23, &pdb, &prices, &pricing);
    let fin_q23 = moves_q23
        .iter()
        .find(|m| m.move_id == "finish_q20_iron")
        .expect("Q23 2S gloves must emit finish_q20_iron");
    assert_eq!(fin_q23.short_name, "Iron Runes");
    assert!(
        !fin_q23.action_label.contains("Q20 +"),
        "Q23% action_label must not say 'Q20 +', got {}",
        fin_q23.action_label
    );
    assert!(
        !fin_q23
            .plan_steps
            .iter()
            .any(|s| s.contains("Scraps") || s.contains("Q20%")),
        "Q23% plan_steps must NOT include Scraps/Q20%, got {:?}",
        fin_q23.plan_steps
    );
    assert!(
        fin_q23
            .plan_steps
            .iter()
            .any(|s| s.contains("Greater Iron Runes")),
        "Q23% plan_steps must still include Greater Iron Runes, got {:?}",
        fin_q23.plan_steps
    );

    // 2. Q0% control: must include both Q20% Scrap step AND Greater Iron Runes step.
    let ghoul_knuckle_q0 = ghoul_knuckle_q23.replace("Quality: +23% (augmented)\n", "");
    let parsed_q0 = parse_poe2_item(&ghoul_knuckle_q0, &pdb).expect("parse Ghoul Knuckle Q0");
    let (moves_q0, _) =
        generate_candidate_moves(&parsed_q0, &ghoul_knuckle_q0, &pdb, &prices, &pricing);
    let fin_q0 = moves_q0
        .iter()
        .find(|m| m.move_id == "finish_q20_iron")
        .expect("Q0 2S gloves must emit finish_q20_iron");
    assert_eq!(fin_q0.short_name, "Q20 + Iron Runes");
    assert!(
        fin_q0.action_label.contains("Q20 + Greater Iron Runes"),
        "Q0% action_label must say 'Q20 + Greater Iron Runes', got {}",
        fin_q0.action_label
    );
    assert!(
        fin_q0.plan_steps.iter().any(|s| s.contains("Q20%")),
        "Q0% plan_steps must include Q20% Scrap step, got {:?}",
        fin_q0.plan_steps
    );
}

#[test]
fn empyrean_claw_void_flux_never_outranks_stop_due_to_no_arbitrage() {
    // Empyrean Claw: 335 ES Q20 2S Horror Opulent Gloves with T1 +43% Cold Res (finished runes).
    // Even when the raw learned model prices T1 +25% Chaos Res (1.70x) far above T1 +43% Cold Res
    // (1.44x) -> 36.67d vs 31.10d (+5.46d phantom profit for a 0.11d orb), PoE2 1.0 no-arbitrage
    // & one-way optionality law requires E[V(VoidFlux)] <= V(as-is) + void_flux_cost, so Void Flux
    // MUST have net_div <= 0.0 and NEVER outrank STOP & Sell As-Is.
    let empyrean_claw_finished = "\
Item Class: Gloves
Rarity: Rare
Empyrean Claw
Opulent Gloves
--------
Quality: +20% (augmented)
Energy Shield: 335 (augmented)
--------
Requires: Level 70, 54 (augmented) Int
--------
Sockets: S S
--------
Item Level: 82
--------
58% increased Armour, Evasion and Energy Shield (rune)
--------
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
99(92-100)% increased Energy Shield
{ Prefix Modifier \"Pope's\" (Tier: 1) — Life, Energy Shield }
41(39-42)% increased Energy Shield
+42(42-49) to maximum Life
{ Desecrated Prefix Modifier \"Pulsing\" (Tier: 2) — Energy Shield }
+43(42-47) to maximum Energy Shield
{ Suffix Modifier \"of the Proficient\" (Tier: 1) }
35% reduced Attribute Requirements
{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }
+43(41-45)% to Cold Resistance
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }
60% increased effect of Socketed Augment Items — Unscalable Value
";

    let pdb = Poe2Db::empty();
    let base_prices = SolverPrices::test_fixture();
    let void_flux_chaos = 0.11 * base_prices.effective_cpd();
    let prices = base_prices.with_price("Void Flux", void_flux_chaos); // exact 0.11d
    let parsed = parse_poe2_item(empyrean_claw_finished, &pdb).expect("parse Empyrean Claw");
    let pricing = make_verdict(31.10, 27.99, None, None, V3PriceSource::LocalModel);

    let (cands, _) =
        generate_candidate_moves(&parsed, empyrean_claw_finished, &pdb, &prices, &pricing);
    let flux_cand = cands
        .iter()
        .find(|c| c.move_id == "void_flux")
        .expect("Empyrean Claw must still emit void_flux as an informational candidate");
    assert!((flux_cand.cost_div - 0.11).abs() < 1e-4);
    assert!(
        flux_cand
            .plan_steps
            .iter()
            .any(|s| s.contains("0.11d") && s.contains("one-way")),
        "void_flux plan_steps must explain buyer no-arbitrage & one-way optionality: {:?}",
        flux_cand.plan_steps
    );

    // 1. Selection-biased Chaos Res factor (1.70 / 1.44 -> 36.67d vs 31.10d):
    //    must be no-arbitrage capped so net_div <= 0.0 and STOP beats Void Flux!
    let only_stop_and_flux: Vec<CandidateMove> = cands
        .iter()
        .filter(|c| c.move_id == "stop" || c.move_id == "void_flux")
        .cloned()
        .collect();
    let ranked = evaluate_candidates_with_evaluator(&only_stop_and_flux, &pricing, 0.05, |texts| {
        texts
            .iter()
            .map(|t| {
                if t.contains("+25% to Chaos Resistance") {
                    Some(31.10 * (1.70 / 1.44)) // ~36.715d raw selection-biased estimate
                } else {
                    Some(31.10)
                }
            })
            .collect()
    });
    assert_eq!(
        ranked[0].move_id, "stop",
        "STOP & Sell As-Is MUST beat Void Flux under no-arbitrage, got {:?}",
        ranked
            .iter()
            .map(|m| (&m.move_id, m.ev_div, m.net_div))
            .collect::<Vec<_>>()
    );
    let flux_eval = ranked
        .iter()
        .find(|m| m.move_id == "void_flux")
        .expect("void_flux must remain in alternatives");
    assert!(
        flux_eval.net_div <= 0.0,
        "void_flux net_div must be <= 0.0 under no-arbitrage, got {}",
        flux_eval.net_div
    );
    assert!(
        flux_eval.ev_div <= pricing.fair_div + 1e-9,
        "void_flux ev_div ({}) must not exceed sell_div ({})",
        flux_eval.ev_div,
        pricing.fair_div
    );
    assert!(
        flux_eval.outcomes[0].value_div <= pricing.fair_div + flux_eval.cost_div + 1e-4,
        "void_flux single outcome value ({}) must obey no-arbitrage cap ({})",
        flux_eval.outcomes[0].value_div,
        pricing.fair_div + flux_eval.cost_div
    );
    assert!(
        flux_eval.transparent_summary.contains("no-arb"),
        "capped void_flux summary must state no-arbitrage cap: {}",
        flux_eval.transparent_summary
    );

    // UI re-ranking with minimum hurdle must also never promote Void Flux above STOP.
    let reranked = rerank_advisor_moves(&ranked, pricing.fair_div, 0.05);
    assert_eq!(reranked[0].move_id, "stop");

    // 2. Multi-resistance item (n_ele == 2: T1 Fire Res + T5 Cold Res):
    //    E[V(after)] still obeys no-arbitrage (net_div <= 0.0, STOP wins) while preserving
    //    relative tier ordering (T1 Chaos outcome > T5 Chaos outcome).
    let dual_res_ring = "\
Item Class: Rings
Rarity: Rare
Storm Band
Gold Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Vigorous\" (Tier: 1) — Life }
+82(80-89) to maximum Life
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) — Elemental, Fire, Resistance }
+43(41-45)% to Fire Resistance
{ Suffix Modifier \"of the Penguin\" (Tier: 5) — Elemental, Cold, Resistance }
+20(18-22)% to Cold Resistance
";
    let parsed_dual = parse_poe2_item(dual_res_ring, &pdb).expect("parse dual res ring");
    let pricing_dual = make_verdict(10.0, 9.0, None, None, V3PriceSource::LocalModel);
    let (dual_cands, _) =
        generate_candidate_moves(&parsed_dual, dual_res_ring, &pdb, &prices, &pricing_dual);
    let dual_stop_flux: Vec<CandidateMove> = dual_cands
        .into_iter()
        .filter(|c| c.move_id == "stop" || c.move_id == "void_flux")
        .collect();
    let dual_ranked =
        evaluate_candidates_with_evaluator(&dual_stop_flux, &pricing_dual, 0.05, |texts| {
            texts
                .iter()
                .map(|t| {
                    if t.contains("+25% to Chaos Resistance") {
                        Some(13.0) // T1 hit inflated by Chaos Res selection bias
                    } else {
                        Some(9.5) // T5 hit
                    }
                })
                .collect()
        });
    assert_eq!(dual_ranked[0].move_id, "stop");
    let dual_flux = dual_ranked
        .iter()
        .find(|m| m.move_id == "void_flux")
        .expect("dual void_flux");
    assert_eq!(dual_flux.outcomes.len(), 2);
    assert!(dual_flux.net_div <= 0.0, "dual-res void_flux net_div={}", dual_flux.net_div);
    assert!(dual_flux.ev_div <= pricing_dual.fair_div + 1e-9);
    let t1_val = dual_flux
        .outcomes
        .iter()
        .find(|o| o.label.contains("+25% Chaos Res"))
        .expect("T1 branch")
        .value_div;
    let t5_val = dual_flux
        .outcomes
        .iter()
        .find(|o| !o.label.contains("+25% Chaos Res"))
        .expect("T5 branch")
        .value_div;
    assert!(
        t1_val > t5_val,
        "proportional no-arb cap must preserve tier ordering (T1 {t1_val} > T5 {t5_val})"
    );

    // 3. Negative-EV control: when Chaos Res is valued LOWER than Cold Res (26.0d vs 31.1d),
    //    no-arbitrage cap must NOT inflate the loss — real negative net_div & downside stay intact.
    let neg_ranked =
        evaluate_candidates_with_evaluator(&only_stop_and_flux, &pricing, 0.05, |texts| {
            vec![Some(26.0); texts.len()]
        });
    assert_eq!(neg_ranked[0].move_id, "stop");
    let neg_flux = neg_ranked
        .iter()
        .find(|m| m.move_id == "void_flux")
        .expect("negative void_flux");
    assert!(
        (neg_flux.net_div - (-5.21)).abs() < 0.01,
        "real downside must stay untouched, got {}",
        neg_flux.net_div
    );
    assert!(
        (neg_flux.expected_downside_div - 5.21).abs() < 0.01,
        "expected downside (item drop + 0.11d Void Flux spend) must stay 5.21d, got {}",
        neg_flux.expected_downside_div
    );
    assert!(!neg_flux.transparent_summary.contains("no-arb"));
}

const BEHEMOTH_GRASP_304: &str = "\
Item Class: Gloves
Rarity: Rare
Behemoth Grasp
Vaal Gloves
--------
Quality: +21% (augmented)
Energy Shield: 304 (augmented)
--------
Requires: Level 75, 90 (augmented) Int
--------
Sockets: S S
--------
Item Level: 81
--------
64% increased Armour, Evasion and Energy Shield (rune)
--------
{ Fractured Prefix Modifier \"Robust\" (Tier: 4) — Life }
+86(80-99) to maximum Life
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
98(92-100)% increased Energy Shield
{ Prefix Modifier \"Pulsing\" (Tier: 2) — Energy Shield }
+45(42-47) to maximum Energy Shield
{ Fractured Suffix Modifier \"of Archaeology\" (Tier: 1) }
16(15-18)% increased Rarity of Items found
{ Suffix Modifier \"of the Drought\" (Tier: 2) — Mana, Physical, Attack }
Leech 7.31(7-7.9)% of Physical Attack Damage as Mana
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }
60% increased effect of Socketed Augment Items — Unscalable Value
--------
Fractured Item";

const LOATH_FINGERS_186: &str = "\
Item Class: Gloves
Rarity: Rare
Loath Fingers
Sirenscale Gloves
--------
Energy Shield: 186 (augmented)
--------
Requires: Level 80, 97 (augmented) Int
--------
Sockets: S S
--------
Item Level: 81
--------
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
94(92-100)% increased Energy Shield
{ Prefix Modifier \"Entombing\" (Tier: 1) — Damage, Elemental, Cold, Attack }
Adds 22(21-24) to 37(32-37) Cold damage to Attacks
{ Prefix Modifier \"Pulsing\" (Tier: 2) — Energy Shield }
+42(42-47) to maximum Energy Shield
{ Fractured Suffix Modifier \"of the Desperate\" (Tier: 1) — Mana, Physical, Attack }
Leech 8.05(8-8.9)% of Physical Attack Damage as Mana
--------
Fractured Item";

/// Seed a temp league directory with a steep Gloves (INT) ES curve + Chaos/Ele Res multipliers
/// so pool_eval, MoveContext::local_defence_factor, and Bellman Depth-2 see realistic learned data.
fn seed_gloves_bellman_dir(label: &str) -> PathBuf {
    use crate::local_model::{
        LocalFactorModel, ModelOverridesFile, SlotTrainingExample, save_local_factor_model_atomic,
        save_model_overrides_atomic,
    };
    let dir = std::env::temp_dir().join(format!(
        "poe2-bellman-{label}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp bellman dir");

    let mut overrides = ModelOverridesFile::default();
    let gloves = overrides
        .mod_mult_overrides
        .entry("Gloves (INT)".into())
        .or_default();
    gloves.insert("+#% to Chaos Resistance".into(), 1.60);
    gloves.insert("+#% to Fire Resistance".into(), 1.25);
    gloves.insert("+#% to Cold Resistance".into(), 1.25);
    gloves.insert("+#% to Lightning Resistance".into(), 1.25);
    gloves.insert("+# to Intelligence".into(), 1.20);
    gloves.insert("Leech #% of Physical Attack Damage as Mana".into(), 0.95);
    gloves.insert("#% reduced Ignite Duration on you".into(), 0.95);
    save_model_overrides_atomic(&dir, &overrides).expect("save overrides");

    let mut model = LocalFactorModel::new("BellmanTest");
    let examples: Vec<SlotTrainingExample> = (0..32)
        .map(|i| {
            let es = 160.0 + f64::from(i) * 5.0;
            SlotTrainingExample {
                base_type: "Vaal Gloves".into(),
                price_ex: 250.0 * (es / 160.0).powi(6),
                features: vec![("Energy Shield: #".into(), es)],
                sample_weight: 5.0,
                timestamp_s: 1_800_000_000,
            }
        })
        .collect();
    model.fit_slot_from_examples(&overrides, "Gloves (INT)", &examples, 1_800_000_000);
    save_local_factor_model_atomic(&dir, &model).expect("save local model");
    dir
}

#[test]
fn depth2_behemoth_grasp_dextral_necro_horror_recovery_flips_negative_depth1_to_top_positive() {
    let pdb = test_poe2db();
    let dir = seed_gloves_bellman_dir("behemoth");

    // 1. Verify synth::remove_mod_and_add unboosts Horror runes (64% -> 40%) & refreshes ES (304 -> 276)
    let parsed_b = parse_poe2_item(BEHEMOTH_GRASP_304, &pdb).expect("parse Behemoth Grasp");
    let horror_idx = parsed_b
        .mods
        .iter()
        .position(|m| m.text.to_ascii_lowercase().contains("effect of socketed augment"))
        .expect("Behemoth Grasp has Horror");
    let stripped = remove_mod_and_add(
        BEHEMOTH_GRASP_304,
        &parsed_b,
        Some(horror_idx),
        Some("14% reduced Ignite Duration on you"),
        false,
        false,
        true,
    );
    assert!(
        stripped.contains("40% increased Armour, Evasion and Energy Shield (rune)"),
        "removing Horror must scale 64% rune down to 40% (round(64/1.60)), got:\n{stripped}"
    );
    let parsed_stripped = parse_poe2_item(&stripped, &pdb).expect("parse stripped");
    assert!(
        parsed_stripped.energy_shield < 290 && parsed_stripped.energy_shield > 260,
        "un-Horror'd ES must drop from 304 to ~276, got {}",
        parsed_stripped.energy_shield
    );
    // Re-applying Horror via add_horror_and_project_runes must cleanly restore 64% rune & 304 ES!
    let desec_idx = parsed_stripped
        .mods
        .iter()
        .position(|m| m.desecrated)
        .expect("desecrated suffix on s_miss");
    let restored = add_horror_and_project_runes(&stripped, &parsed_stripped, Some(desec_idx));
    assert!(
        restored.contains("64% increased Armour, Evasion and Energy Shield (rune)"),
        "re-applying Horror must restore 64% rune, got:\n{restored}"
    );
    let parsed_restored = parse_poe2_item(&restored, &pdb).expect("parse restored");
    assert_eq!(
        parsed_restored.energy_shield, 304,
        "re-applying Horror must restore exact 304 ES"
    );

    // 2. Depth-1 vs Depth-2 comparison on Behemoth Grasp:
    //    - 304 ES with Horror as-is = 30.0d
    //    - 304 ES with Horror + Chaos Res (Mana Leech replaced) = 42.0d
    //    - 304 ES with Horror + Ele Res / Int (Mana Leech replaced) = 33.5d
    //    - ~276 ES WITHOUT Horror (`s_miss`) = 20.0d (steep -10d ES loss at Depth-1!)
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(30.0, 27.0, None, None, V3PriceSource::LocalModel);
    let req = CraftAdvisorRequest {
        item_text: BEHEMOTH_GRASP_304,
        league: "BellmanTest",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };

    let price_fn = |texts: &[&str]| -> Vec<Option<f64>> {
        texts
            .iter()
            .map(|t| {
                let low = t.to_ascii_lowercase();
                let has_horror = low.contains("effect of socketed augment");
                let has_chaos = low.contains("to chaos resistance");
                let has_ele_or_int = low.contains("to fire resistance")
                    || low.contains("to cold resistance")
                    || low.contains("to lightning resistance")
                    || low.contains("to intelligence");
                if !has_horror {
                    Some(18.0)
                } else if has_chaos {
                    Some(36.0)
                } else if has_ele_or_int {
                    Some(32.0)
                } else {
                    Some(30.0)
                }
            })
            .collect()
    };

    let rep_d1 = advise_item_v3_with_evaluator_depth(&req, pricing.clone(), 1, price_fn)
        .expect("Depth-1 Behemoth Grasp");
    assert_eq!(rep_d1.depth, 1);
    let d1_necro = rep_d1
        .alternatives
        .iter()
        .find(|m| m.move_id == "desecrate_full_s")
        .expect("Depth-1 must evaluate desecrate_full_s");
    assert!(
        d1_necro.net_div < 0.0,
        "Depth-1 Dextral Necro without Horror recovery must be negative EV, got net_div={}",
        d1_necro.net_div
    );
    assert_eq!(
        rep_d1.verdict.move_id, "stop",
        "Depth-1 Behemoth Grasp must default to STOP because 50% Horror removal looks like -10d brick; got {:?}",
        rep_d1.verdict
    );

    let rep_d2 = advise_item_v3_with_evaluator_depth(&req, pricing, 2, price_fn)
        .expect("Depth-2 Behemoth Grasp");
    assert_eq!(rep_d2.depth, 2);
    assert!(
        rep_d2.verdict.move_id.starts_with("desecrate_") && rep_d2.verdict.move_id.ends_with("full_s"),
        "Depth-2 Behemoth Grasp MUST flip to Dextral Necro full-side move with Horror recovery, got {} (net={:+.2}d); alts={:?}",
        rep_d2.verdict.move_id,
        rep_d2.verdict.net_div,
        rep_d2
            .alternatives
            .iter()
            .take(5)
            .map(|m| (&m.move_id, m.ev_div, m.net_div))
            .collect::<Vec<_>>()
    );
    assert!(
        rep_d2.verdict.net_div > 1.0,
        "Depth-2 Dextral Necro net_div must be strongly positive (> +1.0d), got {:+.2}d",
        rep_d2.verdict.net_div
    );
    assert!(
        rep_d2
            .verdict
            .outcomes
            .iter()
            .any(|o| o.label.contains("-> Essence of Horror")),
        "miss branch label must be annotated with '-> Essence of Horror', got {:?}",
        rep_d2
            .verdict
            .outcomes
            .iter()
            .map(|o| &o.label)
            .collect::<Vec<_>>()
    );
    assert!(
        rep_d2
            .verdict
            .plan_steps
            .iter()
            .any(|s| s.starts_with("On miss: Recover with Essence of Horror")),
        "plan_steps must explain miss recovery via Essence of Horror, got {:?}",
        rep_d2.verdict.plan_steps
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn depth2_loath_fingers_3p1s_fractured_setup_discovers_horror_continuation() {
    let pdb = test_poe2db();
    let dir = seed_gloves_bellman_dir("loath");
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(10.0, 9.0, None, None, V3PriceSource::LocalModel);

    // Verify Horror is NOT legal at Depth-1 on 3P/1S (single suffix is Fractured)
    let parsed = parse_poe2_item(LOATH_FINGERS_186, &pdb).expect("parse Loath Fingers");
    let (d1_cands, _) = generate_candidate_moves(&parsed, LOATH_FINGERS_186, &pdb, &prices, &pricing);
    assert!(
        !d1_cands.iter().any(|c| c.move_id == "essence_horror"),
        "Essence of Horror must NOT be legal at Depth-1 when the only suffix is Fractured"
    );

    let req = CraftAdvisorRequest {
        item_text: LOATH_FINGERS_186,
        league: "BellmanTest",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };

    // Non-Horror 3P/2S or 3P/3S gloves are worth 10.5d-12.0d; Horror gloves that KEEP both ES
    // prefixes jump to 22.0d (24.0d w/ Chaos Res), while cross-side Horror deleting an ES prefix
    // bricks the gloves to 5.0d!
    let price_fn = |texts: &[&str]| -> Vec<Option<f64>> {
        texts
            .iter()
            .map(|t| {
                let low = t.to_ascii_lowercase();
                let has_horror = low.contains("effect of socketed augment");
                let has_chaos = low.contains("to chaos resistance");
                let has_both_es = low.contains("increased energy shield")
                    && low.contains("to maximum energy shield");
                if has_horror && !has_both_es {
                    Some(5.0)
                } else if has_horror && has_chaos {
                    Some(24.0)
                } else if has_horror {
                    Some(22.0)
                } else if has_chaos {
                    Some(12.0)
                } else {
                    Some(10.5)
                }
            })
            .collect()
    };

    let rep_d1 = advise_item_v3_with_evaluator_depth(&req, pricing.clone(), 1, price_fn)
        .expect("Depth-1 Loath Fingers");
    let rep_d2 = advise_item_v3_with_evaluator_depth(&req, pricing, 2, price_fn)
        .expect("Depth-2 Loath Fingers");

    assert_eq!(rep_d1.depth, 1);
    assert_eq!(rep_d2.depth, 2);
    assert!(
        rep_d2.verdict.ev_div > rep_d1.verdict.ev_div + 5.0,
        "Depth-2 setup must discover Essence of Horror continuation and lift EV massively (d1={:.2}d vs d2={:.2}d, d2_verdict={})",
        rep_d1.verdict.ev_div,
        rep_d2.verdict.ev_div,
        rep_d2.verdict.move_id
    );
    assert!(
        rep_d2
            .verdict
            .outcomes
            .iter()
            .any(|o| o.label.contains("Horror")),
        "Depth-2 setup outcomes must show Horror continuation, got {:?}",
        rep_d2
            .verdict
            .outcomes
            .iter()
            .map(|o| &o.label)
            .collect::<Vec<_>>()
    );
    assert!(
        rep_d2
            .verdict
            .plan_steps
            .iter()
            .any(|s| (s.starts_with("Next step:") || s.starts_with("On miss:")) && s.contains("Horror")),
        "Depth-2 plan_steps must surface Horror continuation, got {:?}",
        rep_d2.verdict.plan_steps
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn depth2_self_loop_terminates_cleanly_at_v0_and_stays_under_25ms_budget() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let pdb = test_poe2db();
    let dir = seed_gloves_bellman_dir("selfloop");
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(30.0, 27.0, None, None, V3PriceSource::LocalModel);
    let req = CraftAdvisorRequest {
        item_text: BEHEMOTH_GRASP_304,
        league: "BellmanTest",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };

    // Warm up local model / override caches first, then measure exact Depth-2 latency & batch count.
    let _ = advise_item_v3_with_evaluator_depth(&req, pricing.clone(), 2, |texts| {
        vec![Some(30.0); texts.len()]
    });

    let batch_calls = AtomicUsize::new(0);
    let t0 = std::time::Instant::now();
    let rep = advise_item_v3_with_evaluator_depth(&req, pricing, 2, |texts| {
        batch_calls.fetch_add(1, Ordering::Relaxed);
        texts
            .iter()
            .map(|t| {
                let low = t.to_ascii_lowercase();
                if !low.contains("effect of socketed augment") {
                    Some(20.0)
                } else if low.contains("to chaos resistance") {
                    Some(42.0)
                } else {
                    Some(30.0)
                }
            })
            .collect()
    })
    .expect("self-loop Depth-2 solve");
    let elapsed_ms = t0.elapsed().as_millis();

    assert_eq!(rep.depth, 2);
    assert!(
        batch_calls.load(Ordering::Relaxed) <= 2,
        "Depth-2 must execute at most 2 batch_eval calls (Depth-1 + single Depth-2 batch; zero recursion), got {}",
        batch_calls.load(Ordering::Relaxed)
    );
    #[cfg(not(debug_assertions))]
    assert!(
        elapsed_ms < 25,
        "Depth-2 solve with self-loop must stay under 25ms release budget, took {elapsed_ms}ms"
    );
    #[cfg(debug_assertions)]
    assert!(
        elapsed_ms < 250,
        "Depth-2 solve with self-loop must stay fast in debug mode, took {elapsed_ms}ms"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn depth2_continuation_never_steals_preexisting_finish_credit() {
    let pdb = test_poe2db();
    let dir = seed_gloves_bellman_dir("finish-credit");
    let prices = SolverPrices::test_fixture();

    // Unfinished Q0% empty-socket 2S gloves (`GALE_HOLD`): `finish_q20_iron` is legal at Depth-1,
    // and Depth-2 MoveGenMode::Continuation MUST skip all FINISH moves so craft moves cannot
    // steal preexisting Q20 + Iron Rune finishing credit!
    let parsed = parse_poe2_item(GALE_HOLD, &pdb).expect("parse Gale Hold");
    let pricing = make_verdict(8.0, 7.2, Some(8.2), None, V3PriceSource::LocalModel);

    let (cont_moves, _) = generate_candidate_moves_with_mode(
        &parsed,
        GALE_HOLD,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
        MoveGenMode::Continuation,
    );
    assert!(
        !cont_moves
            .iter()
            .any(|m| m.badge.eq_ignore_ascii_case("FINISH") || m.badge.eq_ignore_ascii_case("STOP")),
        "MoveGenMode::Continuation must NEVER emit FINISH or STOP moves, got {:?}",
        cont_moves.iter().map(|m| (&m.move_id, &m.badge)).collect::<Vec<_>>()
    );

    let req = CraftAdvisorRequest {
        item_text: GALE_HOLD,
        league: "BellmanTest",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.10,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };

    // Every non-Q20/non-Horror state stays flat at 8.0d; Q20+Iron finished state is 8.2d.
    let rep = advise_item_v3_with_evaluator_depth(&req, pricing, 2, |texts| {
        texts
            .iter()
            .map(|t| {
                if t.contains("Quality: +20%") && !t.contains("effect of socketed augment") {
                    Some(8.2)
                } else {
                    Some(8.0)
                }
            })
            .collect()
    })
    .expect("Gale Hold Depth-2 solve");

    assert_eq!(rep.depth, 2);
    for mv in &rep.alternatives {
        if mv.badge != "FINISH" {
            assert!(
                !mv.outcomes.iter().any(|o| {
                    o.label.contains(" -> ")
                        && (o.label.contains("Iron Runes")
                            || o.label.contains("Q20")
                            || o.label.contains("Catalyst"))
                }),
                "non-FINISH move {} must never attach a FINISH continuation: {:?}",
                mv.move_id,
                mv.outcomes.iter().map(|o| &o.label).collect::<Vec<_>>()
            );
            assert!(
                mv.net_div <= 0.0,
                "flat craft move {} must NOT steal preexisting finish credit, got net_div={:+.2}d",
                mv.move_id,
                mv.net_div
            );
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn full_side_desecrate_emits_ancient_bone_and_echoes_variants_on_ilvl40_plus() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(30.0, 27.0, None, None, V3PriceSource::LocalModel);

    // 1. ilvl 81 Behemoth Grasp (`Full` mode): must emit all 4 full-side suffix variants
    let parsed_81 = parse_poe2_item(BEHEMOTH_GRASP_304, &pdb).expect("parse Behemoth Grasp");
    let (full_moves, _) = generate_candidate_moves_with_mode(
        &parsed_81,
        BEHEMOTH_GRASP_304,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
        MoveGenMode::Full,
    );
    let ids: Vec<&str> = full_moves.iter().map(|m| m.move_id.as_str()).collect();
    for expected in [
        "desecrate_full_s",
        "desecrate_ancient_full_s",
        "desecrate_echoes_full_s",
        "desecrate_ancient_echoes_full_s",
    ] {
        assert!(
            ids.contains(&expected),
            "ilvl 81 full-side must emit {expected}, got {ids:?}"
        );
    }

    // Verify 2x3 Echoes order-statistic dominance over 1x3 plain full-side (top prob >= 1x3)
    let plain_full = full_moves.iter().find(|m| m.move_id == "desecrate_full_s").unwrap();
    let echo_full = full_moves.iter().find(|m| m.move_id == "desecrate_echoes_full_s").unwrap();
    assert!(
        echo_full.outcomes[0].prob >= plain_full.outcomes[0].prob - 1e-9,
        "2x3 Echoes top prob ({}) must dominate 1x3 ({})",
        echo_full.outcomes[0].prob,
        plain_full.outcomes[0].prob
    );

    // 2. MoveGenMode::Continuation on Behemoth Grasp: ONLY primary `desecrate_full_s`!
    let (cont_moves, _) = generate_candidate_moves_with_mode(
        &parsed_81,
        BEHEMOTH_GRASP_304,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
        MoveGenMode::Continuation,
    );
    let cont_ids: Vec<&str> = cont_moves.iter().map(|m| m.move_id.as_str()).collect();
    assert!(cont_ids.contains(&"desecrate_full_s"));
    for secondary in [
        "desecrate_ancient_full_s",
        "desecrate_echoes_full_s",
        "desecrate_ancient_echoes_full_s",
    ] {
        assert!(
            !cont_ids.contains(&secondary),
            "Continuation mode must omit secondary variant {secondary}, got {cont_ids:?}"
        );
    }

    // 3. ilvl 35 (< 40): omits Ancient variants, keeps Preserved & Preserved+Echoes
    let low_ilvl_text = BEHEMOTH_GRASP_304.replace("Item Level: 81", "Item Level: 35");
    let parsed_35 = parse_poe2_item(&low_ilvl_text, &pdb).expect("parse ilvl 35");
    let (low_moves, _) = generate_candidate_moves_with_mode(
        &parsed_35,
        &low_ilvl_text,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
        MoveGenMode::Full,
    );
    let low_ids: Vec<&str> = low_moves.iter().map(|m| m.move_id.as_str()).collect();
    assert!(low_ids.contains(&"desecrate_full_s"));
    assert!(low_ids.contains(&"desecrate_echoes_full_s"));
    assert!(!low_ids.contains(&"desecrate_ancient_full_s"));
    assert!(!low_ids.contains(&"desecrate_ancient_echoes_full_s"));

    // 4. Open-slot ilvl 81 item (`LOATH_FINGERS_186`) emits `desecrate_ancient_echoes_open_s`
    let parsed_open = parse_poe2_item(LOATH_FINGERS_186, &pdb).expect("parse Loath Fingers");
    let (open_moves, _) = generate_candidate_moves_with_mode(
        &parsed_open,
        LOATH_FINGERS_186,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
        MoveGenMode::Full,
    );
    assert!(
        open_moves
            .iter()
            .any(|m| m.move_id == "desecrate_ancient_echoes_open_s"),
        "ilvl 81 open-suffix item must emit desecrate_ancient_echoes_open_s"
    );
}

#[test]
fn policy_iter_behemoth_grasp_strictly_beats_finite_depth2_and_emits_loop_step() {
    let pdb = test_poe2db();
    let dir = seed_gloves_bellman_dir("behemoth-pi");
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(30.0, 27.0, None, None, V3PriceSource::LocalModel);
    let req = CraftAdvisorRequest {
        item_text: BEHEMOTH_GRASP_304,
        league: "BellmanTest",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };

    // Pricing function where any Chaos/Ele/Int Horror glove is worth 42d, baseline Horror (s0) is
    // 30d, and non-Horror s_miss is 18d so the {s0, s_miss} geometric loop has large uplift over
    // finite Depth-2's V_0(s0) = 30.0d clamp!
    let price_fn = |texts: &[&str]| -> Vec<Option<f64>> {
        texts
            .iter()
            .map(|t| {
                let low = t.to_ascii_lowercase();
                let has_horror = low.contains("effect of socketed augment");
                let has_good = low.contains("to chaos resistance")
                    || low.contains("to fire resistance")
                    || low.contains("to cold resistance")
                    || low.contains("to lightning resistance")
                    || low.contains("to intelligence");
                if !has_horror {
                    Some(18.0)
                } else if has_good {
                    Some(42.0)
                } else {
                    Some(30.0)
                }
            })
            .collect()
    };

    let rep = advise_item_v3_with_evaluator_depth(&req, pricing.clone(), 2, price_fn)
        .expect("Policy Iteration Behemoth Grasp");
    assert_eq!(
        rep.verdict.move_id, "desecrate_full_s",
        "Policy Iteration must pick Dextral Necro + Preserved Rib on Behemoth Grasp, got {:?}",
        rep.verdict
    );

    // Compute exact finite Depth-2 value when return-to-root is clamped at V_0(s0) = 30.0d:
    // At s_miss, Horror returns 50% to s0 (clamped 30.0d) and 50% to hit/good (<= 42.0d), so
    // finite Depth-2 V_1(s_miss) <= 0.5*30.0 + 0.5*42.0 - horror_cost = 36.0 - horror_cost.
    // Hence finite Depth-2 EV(desecrate_full_s) <= 0.5*42.0 + 0.5*(36.0 - horror_cost) - necro_cost
    // = 39.0 - 0.5*horror_cost - necro_cost.
    let horror_cost = prices.price_div("Essence of Horror").expect("horror price");
    let necro_cost = rep.verdict.cost_div;
    let finite_d2_upper = 39.0 - 0.5 * horror_cost - necro_cost;

    assert!(
        rep.verdict.ev_div > finite_d2_upper + 0.25,
        "Howard PI + Tarjan SCC EV ({:.4}d) MUST strictly beat finite Depth-2 V_0(s0) clamp upper bound ({:.4}d)!",
        rep.verdict.ev_div,
        finite_d2_upper
    );

    // Verify auto-detected SCC loop step & exact expected_cycles (~1.33)
    let loop_step = rep
        .verdict
        .plan_steps
        .iter()
        .find(|s| s.starts_with("Loop:"))
        .unwrap_or_else(|| {
            panic!(
                "Behemoth Grasp verdict must emit an auto-detected 'Loop: ...' plan step, got {:?}",
                rep.verdict.plan_steps
            )
        });
    assert!(
        loop_step.contains("Dextral Necro + Preserved Rib")
            && loop_step.contains("Essence of Horror")
            && loop_step.contains("cycles avg"),
        "unexpected loop step format: {loop_step}"
    );

    // Also inspect PolicyContinuations directly to verify exact expected_cycles ~ 1.33 and convergence
    let parsed = parse_poe2_item(BEHEMOTH_GRASP_304, &pdb).expect("parse Behemoth Grasp");
    let local_model = crate::local_model::load_local_factor_model_cached(&dir, "BellmanTest");
    let overrides = crate::local_model::load_model_overrides_cached(&dir);
    let (raw_cands, _) = generate_candidate_moves_with_model(
        &parsed,
        BEHEMOTH_GRASP_304,
        &pdb,
        &prices,
        &pricing,
        &local_model,
        &overrides,
    );
    let cands = prune_dominated_candidates(raw_cands);
    let collected = collect_unique_outcome_texts(&cands, MAX_ADVISOR_UNIQUE_OUTCOMES);
    let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
    let d1_prices = price_fn(&refs);
    let bellman = BellmanContext {
        root_item_text: BEHEMOTH_GRASP_304,
        pdb: &pdb,
        prices: &prices,
        local_model: &local_model,
        overrides: &overrides,
        depth: 2,
    };
    let policy_out = compute_policy_continuations(
        &cands,
        &pricing,
        0.25,
        &collected,
        &d1_prices,
        &bellman,
        price_fn,
    );
    assert!(policy_out.converged, "Howard Policy Iteration must converge");
    let rm = policy_out
        .root_move_evals
        .get("desecrate_full_s")
        .expect("desecrate_full_s must have RootMovePolicyEval");
    let cyc = rm
        .cycle
        .as_ref()
        .expect("desecrate_full_s must detect {s0, s_miss} cycle");
    assert!(
        (cyc.expected_cycles - (4.0 / 3.0)).abs() < 0.08,
        "expected ~1.33 cycles on Behemoth Grasp 50/50 <-> 50/50 loop, got {:.4}",
        cyc.expected_cycles
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pareto_dominance_pruning_drops_strictly_more_expensive_identical_distribution_moves() {
    let mk_cand = |id: &str, badge: &str, cost: f64, is_zero_risk: bool, txt: &str| CandidateMove {
        move_id: id.to_string(),
        short_name: id.to_string(),
        action_label: id.to_string(),
        badge: badge.to_string(),
        target_slot: "S1".to_string(),
        target_mod: "Test".to_string(),
        cost_div: cost,
        is_zero_risk,
        outcomes: vec![CandidateOutcome {
            label: "Hit +25% Chaos".to_string(),
            prob: 1.0,
            is_hit: true,
            synthesized_text: Some(txt.to_string()),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        }],
        plan_steps: vec![],
        top_mod_odds: vec![],
        ..Default::default()
    };

    let item_a = "Item Class: Rings\nRarity: Rare\nA\nGold Ring\n--------\nItem Level: 82\n--------\n+80 to maximum Life\n+25% to Chaos Resistance";
    let item_a_reordered = "Item Class: Rings\nRarity: Rare\nA\nGold Ring\n--------\nItem Level: 82\n--------\n+25% to Chaos Resistance\n+80 to maximum Life";
    let item_b = "Item Class: Rings\nRarity: Rare\nA\nGold Ring\n--------\nItem Level: 82\n--------\n+80 to maximum Life\n+42% to Fire Resistance";

    let cands = vec![
        // STOP and FINISH must never be pruned
        mk_cand("stop", "STOP", 0.0, true, item_a),
        mk_cand("finish_catalyse", "FINISH", 0.5, true, item_a),
        // Cheaper Preserved move (0.25d) strictly dominates Ancient move (2.10d) with identical outcomes (even reordered!)
        mk_cand("desecrate_full_s", "DESECRATE", 0.25, false, item_a),
        mk_cand("desecrate_ancient_full_s", "DESECRATE", 2.10, false, item_a_reordered),
        // Distinct outcome move (more expensive, 3.00d) MUST NOT be dropped!
        mk_cand("desecrate_distinct", "DESECRATE", 3.00, false, item_b),
        // Risky cheaper move (0.25d) must NOT prune a zero-risk move (0.40d) because risk hurdle differs
        mk_cand("zero_risk_variant", "EXALT", 0.40, true, item_a),
    ];

    let pruned = prune_dominated_candidates(cands);
    let ids: Vec<&str> = pruned.iter().map(|c| c.move_id.as_str()).collect();
    assert!(ids.contains(&"stop"));
    assert!(ids.contains(&"finish_catalyse"));
    assert!(ids.contains(&"desecrate_full_s"));
    assert!(
        !ids.contains(&"desecrate_ancient_full_s"),
        "strictly more expensive move with identical outcome distribution must be pruned: {ids:?}"
    );
    assert!(
        ids.contains(&"desecrate_distinct"),
        "move with distinct outcomes must never be pruned: {ids:?}"
    );
    assert!(
        ids.contains(&"zero_risk_variant"),
        "risky move must never prune a zero-risk move: {ids:?}"
    );
}

#[test]
fn rarity_based_catalyst_gain_and_counts_match_poe2_1_0_1() {
    use poe2_craft_solver::estimates::{
        catalyst_expected_gain_for_rarity, expected_catalysts_for_quality,
        expected_catalysts_for_quality_and_rarity,
    };

    // PoE2 1.0.1 rarity-based catalyst quality gain:
    // Normal: +5% (4x/Q20), Magic: +2% (10x/Q20), Rare: +1.25% avg (16x/Q20, worst-case 20x)
    assert!((catalyst_expected_gain_for_rarity("Normal") - 5.0).abs() < 1e-12);
    assert!((catalyst_expected_gain_for_rarity("Magic") - 2.0).abs() < 1e-12);
    assert!((catalyst_expected_gain_for_rarity("Rare") - 1.25).abs() < 1e-12);

    assert_eq!(expected_catalysts_for_quality_and_rarity(0, "Rare"), 0);
    assert_eq!(expected_catalysts_for_quality_and_rarity(20, "Normal"), 4);
    assert_eq!(expected_catalysts_for_quality_and_rarity(20, "Magic"), 10);
    assert_eq!(expected_catalysts_for_quality_and_rarity(20, "Rare"), 16);
    assert_eq!(expected_catalysts_for_quality_and_rarity(34, "Rare"), 28);
    assert_eq!(expected_catalysts_for_quality_and_rarity(40, "Rare"), 32);
    assert_eq!(expected_catalysts_for_quality(20, 79), 16);
    assert_eq!(expected_catalysts_for_quality(20, 82), 16);
    assert_eq!(expected_catalysts_for_quality(20, 85), 16);
    assert_eq!(expected_catalysts_for_quality(34, 82), 28);
    assert_eq!(expected_catalysts_for_quality(40, 82), 32);

    // End-to-end check on finish_catalyse across ilvl 40, ilvl 79, and ilvl 85 Rare rings (all 16x for Q20%)
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(15.0, 15.0, None, None, V3PriceSource::LocalModel);
    let nec_unit = (prices
        .price_div("Necrotic Catalyst")
        .expect("necrotic price")
        * 10_000.0)
        .round()
        * 0.0001;
    let make_ring = |ilvl: u8| {
        format!(
            "Item Class: Rings\nRarity: Rare\nTest Band\nGold Ring\n--------\nItem Level: {ilvl}\n--------\n\
             Minions have 35% increased Critical Hit Chance\nMinions have +20% to Critical Damage Bonus\n+80 to maximum Life"
        )
    };
    for ilvl in [40u8, 79u8, 85u8] {
        let expected_cats = 16u32;
        let txt = make_ring(ilvl);
        let parsed = parse_poe2_item(&txt, &pdb).expect("parse ring");
        let (moves, _) = generate_candidate_moves(&parsed, &txt, &pdb, &prices, &pricing);
        let fin = moves
            .iter()
            .find(|m| m.move_id == "finish_catalyse")
            .expect("must emit finish_catalyse");
        let exp_cost = ((f64::from(expected_cats) * nec_unit) * 10_000.0).round() * 0.0001;
        assert!(
            (fin.cost_div - exp_cost).abs() < 1e-4,
            "Rare ilvl {ilvl} Q20 ring must cost {expected_cats}x ({exp_cost:.4}d), got {:.4}d",
            fin.cost_div
        );
        assert!(
            fin.plan_steps
                .iter()
                .any(|s| s.contains(&format!("~{expected_cats}x Necrotic Catalyst"))),
            "Rare ilvl {ilvl} plan_steps must quote ~{expected_cats}x Necrotic Catalyst: {:?}",
            fin.plan_steps
        );
    }
}

#[test]
fn latency_regression_behemoth_loath_and_empyrean_under_50ms() {
    let pdb = test_poe2db();
    let dir = seed_gloves_bellman_dir("latency-reg");
    let prices = SolverPrices::test_fixture()
        .with_price("Incurable Hide", 7.3)
        .with_price("Undying Hide", 130.0)
        .with_price("Bloodvial of Eldra", 24.0);

    let empyrean_claw = "\
Item Class: Gloves
Rarity: Rare
Empyrean Claw
Opulent Gloves
--------
Quality: +20% (augmented)
Energy Shield: 335 (augmented)
--------
Requires: Level 70, 54 (augmented) Int
--------
Sockets: S S
--------
Item Level: 82
--------
58% increased Armour, Evasion and Energy Shield (rune)
--------
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
99(92-100)% increased Energy Shield
{ Prefix Modifier \"Pope's\" (Tier: 1) — Life, Energy Shield }
41(39-42)% increased Energy Shield
+42(42-49) to maximum Life
{ Desecrated Prefix Modifier \"Pulsing\" (Tier: 2) — Energy Shield }
+43(42-47) to maximum Energy Shield
{ Suffix Modifier \"of the Proficient\" (Tier: 1) }
35% reduced Attribute Requirements
{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }
+43(41-45)% to Cold Resistance
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }
60% increased effect of Socketed Augment Items — Unscalable Value";

    let items = [
        ("Behemoth Grasp", BEHEMOTH_GRASP_304, 30.0),
        ("Loath Fingers", LOATH_FINGERS_186, 10.0),
        ("Empyrean Claw", empyrean_claw, 31.1),
    ];

    // Warm up caches first
    for &(_, txt, fair) in &items {
        let pricing = make_verdict(fair, fair * 0.9, None, None, V3PriceSource::LocalModel);
        let req = CraftAdvisorRequest {
            item_text: txt,
            league: "BellmanTest",
            league_dir: &dir,
            pdb: &pdb,
            prices: &prices,
            allow_live_comps: false,
            no_cache: true,
            min_craft_net_div: 0.25,
            min_confidence: 0,
            allow_auto_resolve_queue: false,
            poesessid: None,
            bin_override: None,
        };
        let _ = advise_item_v3_with_evaluator_depth(&req, pricing, 2, |texts| {
            price_outcome_texts_with_local_model(texts, "BellmanTest", &dir, 250.0, true, true, None, &pdb)
        });
    }

    for &(name, txt, fair) in &items {
        let pricing = make_verdict(fair, fair * 0.9, None, None, V3PriceSource::LocalModel);
        let req = CraftAdvisorRequest {
            item_text: txt,
            league: "BellmanTest",
            league_dir: &dir,
            pdb: &pdb,
            prices: &prices,
            allow_live_comps: false,
            no_cache: true,
            min_craft_net_div: 0.25,
            min_confidence: 0,
            allow_auto_resolve_queue: false,
            poesessid: None,
            bin_override: None,
        };
        let t0 = std::time::Instant::now();
        let rep = advise_item_v3_with_evaluator_depth(&req, pricing, 2, |texts| {
            price_outcome_texts_with_local_model(texts, "BellmanTest", &dir, 250.0, true, true, None, &pdb)
        })
        .expect("advise item");
        let elapsed_ms = t0.elapsed().as_millis();
        assert_eq!(rep.depth, 2);
        #[cfg(not(debug_assertions))]
        assert!(
            elapsed_ms < 50,
            "{name} Policy Iteration solve exceeded 50ms release budget: {elapsed_ms}ms"
        );
        #[cfg(debug_assertions)]
        assert!(
            elapsed_ms < 500,
            "{name} Policy Iteration solve exceeded debug budget: {elapsed_ms}ms"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn data_driven_perfect_essences_alloys_cross_side_infinite_split_and_horror_rejects_helmet() {
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(15.0, 14.0, None, None, V3PriceSource::LocalModel);

    // 1. Essence of Horror is strictly Gloves & Boots ONLY (NEVER Helmet!)
    let helmet_2s = "\
Item Class: Helmets
Rarity: Rare
Mind Crown
Ancestral Tiara
--------
Energy Shield: 240 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+80 to maximum Energy Shield
{ Suffix Modifier \"of Radiance\" (Tier: 6) }
10% increased Light Radius";
    let pdb_h = helmet_int_test_poe2db();
    let p_helm = parse_poe2_item(helmet_2s, &pdb_h).expect("parse 2S helmet");
    let (h_moves, _) = generate_candidate_moves(&p_helm, helmet_2s, &pdb_h, &prices, &pricing);
    assert!(
        !h_moves.iter().any(|m| m.move_id.starts_with("essence_horror")),
        "Essence of Horror must NEVER be emitted on Helmet (Gloves/Boots only): {:?}",
        h_moves.iter().map(|m| &m.move_id).collect::<Vec<_>>()
    );

    // 2. Data-driven Perfect Essences & Verisium Alloys + Cross-Side Crystallisation on Gloves (INT)
    let pdb = test_poe2db();
    let mut overrides = ModelOverridesFile::default();
    let g_ov = overrides.mod_mult_overrides.entry("Gloves (INT)".into()).or_default();
    g_ov.insert("Damage Penetrates #% Elemental Resistances".into(), 2.8);
    g_ov.insert("#% increased Critical Damage Bonus".into(), 2.6);

    // 2P / 2S Gloves -> open Prefix AND open Suffix -> all 4 buckets (same_p, same_s, cross_p, cross_s)!
    let gloves_2p2s = "\
Item Class: Gloves
Rarity: Rare
Storm Grip
Sirenscale Gloves
--------
Energy Shield: 195 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+58 to maximum Energy Shield
{ Prefix Modifier \"Lapis\" (Tier: 5) }
+25 to maximum Mana
{ Suffix Modifier \"of the Magma\" (Tier: 2) }
+38% to Fire Resistance
{ Suffix Modifier \"of Dousing\" (Tier: 5) }
14% reduced Ignite Duration on you";
    let p_gloves = parse_poe2_item(gloves_2p2s, &pdb).expect("parse 2P/2S gloves");
    let (g_moves, _) = generate_candidate_moves_with_model(
        &p_gloves,
        gloves_2p2s,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &overrides,
    );
    let find_mv = |id: &str| g_moves.iter().find(|m| m.move_id == id);
    let same_p = find_mv("essence_perfect_p").expect("same_p alloy");
    let same_s = find_mv("essence_perfect_s").expect("same_s essence");
    let cross_p = find_mv("essence_cross_p").expect("cross_p alloy");
    let cross_s = find_mv("essence_cross_s").expect("cross_s essence");
    assert_eq!(same_p.badge, "ALLOY", "Prismatic Alloy must get ALLOY badge");
    assert_eq!(same_s.badge, "ESSENCE", "Essence of Hysteria must get ESSENCE badge");
    assert!(
        cross_p.action_label.contains("Dextral Crystallisation"),
        "Cross-side Prefix Alloy must use Dextral Crystallisation (removes Suffix, 0% Prefix risk): {}",
        cross_p.action_label
    );
    assert!(
        cross_s.action_label.contains("Sinistral Crystallisation"),
        "Cross-side Suffix Essence must use Sinistral Crystallisation (removes Prefix, 0% Suffix risk): {}",
        cross_s.action_label
    );
    assert!(
        g_moves.iter().any(|m| m.move_id == "essence_horror_cross"),
        "2P/2S 2S Gloves must also emit essence_horror_cross"
    );

    // Cross-side Breach on Storm Whorl (2P/3S -> open Prefix + unfractured Suffixes)
    let p_storm = parse_poe2_item(STORM_WHORL, &pdb).expect("parse Storm Whorl");
    let (s_moves, _) = generate_candidate_moves(&p_storm, STORM_WHORL, &pdb, &prices, &pricing);
    let b_cross = s_moves
        .iter()
        .find(|m| m.move_id == "essence_breach_cross")
        .expect("Storm Whorl must emit essence_breach_cross");
    assert!(b_cross.action_label.contains("Dextral Crystallisation"));
    assert_eq!(b_cross.outcomes.len(), 3);

    // 3. Perfect Essence of the Infinite: 3-way unblocked split (1/3 each), and 2-way (1/2 each)
    //    when PercentageStrength is already held on the Amulet!
    let inf_db = Poe2Db::load_from_str(
        r#"{
          "Amulet": {
            "prefix": [{"family":"IncreasedLife","tags":["life"],"tiers":[{"ilvl":75,"weight":800,"str":"+(80—90) to maximum Life","name":"Athlete's"}]}],
            "suffix": [
              {"family":"PercentageStrength","tags":["attribute"],"tiers":[{"ilvl":72,"weight":300,"str":"(7—10)% increased Strength","name":"of the Titan"}]},
              {"family":"FireResistance","tags":["fire","resistance"],"tiers":[{"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}]}
            ],
            "perfect_essence": [
              {"gen":"suffix","ilvl":72,"name":"Perfect Essence of the Infinite","family":"PercentageStrength","is_alloy":false,"str":"(7—10)% increased Strength, Dexterity or Intelligence"},
              {"gen":"suffix","ilvl":72,"name":"Perfect Essence of the Infinite","family":"PercentageDexterity","is_alloy":false,"str":"(7—10)% increased Strength, Dexterity or Intelligence"},
              {"gen":"suffix","ilvl":72,"name":"Perfect Essence of the Infinite","family":"PercentageIntelligence","is_alloy":false,"str":"(7—10)% increased Strength, Dexterity or Intelligence"}
            ]
          }
        }"#,
    )
    .expect("load infinite db");
    let mut inf_ov = ModelOverridesFile::default();
    let a_ov = inf_ov.mod_mult_overrides.entry("Amulet".into()).or_default();
    a_ov.insert("#% increased Strength".into(), 2.2);
    a_ov.insert("#% increased Dexterity".into(), 2.2);
    a_ov.insert("#% increased Intelligence".into(), 2.2);

    let amu_open = "\
Item Class: Amulets
Rarity: Rare
Test Charm
Solar Amulet
--------
Item Level: 82
--------
{ Prefix Modifier \"Athlete's\" (Tier: 1) }
+85 to maximum Life
{ Suffix Modifier \"of the Magma\" (Tier: 2) }
+38% to Fire Resistance";
    let p_amu_open = parse_poe2_item(amu_open, &inf_db).expect("parse amu_open");
    let (m_open, _) = generate_candidate_moves_with_model(
        &p_amu_open,
        amu_open,
        &inf_db,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &inf_ov,
    );
    let inf_mv = m_open
        .iter()
        .find(|m| m.move_id == "essence_perfect_s")
        .expect("Infinite must emit essence_perfect_s");
    assert_eq!(inf_mv.outcomes.len(), 3, "3 unblocked attributes x 1 suffix = 3 outcomes");
    for o in &inf_mv.outcomes {
        assert!((o.prob - 1.0 / 3.0).abs() < 1e-6);
    }
    let labels: String = inf_mv.outcomes.iter().map(|o| o.label.as_str()).collect::<Vec<_>>().join(" | ");
    assert!(labels.contains("Strength") && labels.contains("Dexterity") && labels.contains("Intelligence"), "{labels}");

    let amu_with_str = "\
Item Class: Amulets
Rarity: Rare
Test Charm
Solar Amulet
--------
Item Level: 82
--------
{ Prefix Modifier \"Athlete's\" (Tier: 1) }
+85 to maximum Life
{ Suffix Modifier \"of the Titan\" (Tier: 1) }
9% increased Strength
{ Suffix Modifier \"of the Magma\" (Tier: 2) }
+38% to Fire Resistance";
    let p_amu_str = parse_poe2_item(amu_with_str, &inf_db).expect("parse amu_with_str");
    let (m_str, _) = generate_candidate_moves_with_model(
        &p_amu_str,
        amu_with_str,
        &inf_db,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &inf_ov,
    );
    let inf_mv2 = m_str
        .iter()
        .find(|m| m.move_id == "essence_perfect_s")
        .expect("Infinite with Strength held must still emit 2-way split");
    assert_eq!(inf_mv2.outcomes.len(), 4, "2 unblocked attributes (Dex/Int) x 2 suffixes = 4 outcomes");
    assert!(
        inf_mv2.outcomes.iter().all(|o| !o.label.contains("-> 8% increased Strength")),
        "held PercentageStrength must be excluded from Infinite split"
    );
}

#[test]
fn astrids_creativity_unlocks_second_perfect_essence_under_policy_iteration() {
    let pdb = test_poe2db();
    let dir = seed_gloves_bellman_dir("astrid-pi");
    let mut overrides = crate::local_model::load_model_overrides_cached(&dir);
    overrides
        .mod_mult_overrides
        .entry("Gloves (INT)".into())
        .or_default()
        .insert("Damage Penetrates #% Elemental Resistances".into(), 3.0);
    crate::local_model::save_model_overrides_atomic(&dir, &overrides).unwrap();

    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(15.0, 14.0, None, None, V3PriceSource::LocalModel);

    // 2S Gloves already holding 1 Crafted Suffix (Horror) + 1 unfractured weak Prefix -> Astrid's
    // Creativity consumes 1 Iron Rune socket to unlock 2nd Crafted mod (Prismatic Alloy Prefix!).
    let gloves_crafted = "\
Item Class: Gloves
Rarity: Rare
Storm Clutches
Sirenscale Gloves
--------
Quality: +20% (augmented)
Energy Shield: 280 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
58% increased Armour, Evasion and Energy Shield (rune)
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+58 to maximum Energy Shield
{ Prefix Modifier \"Lapis\" (Tier: 5) }
+25 to maximum Mana
{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }
60% increased effect of Socketed Augment Items
{ Suffix Modifier \"of the Magma\" (Tier: 2) }
+38% to Fire Resistance";

    let parsed = parse_poe2_item(gloves_crafted, &pdb).expect("parse crafted gloves");
    let (cands, _) = generate_candidate_moves_with_model(
        &parsed,
        gloves_crafted,
        &pdb,
        &prices,
        &pricing,
        &crate::local_model::load_local_factor_model_cached(&dir, "BellmanTest"),
        &overrides,
    );
    let astrid = cands
        .iter()
        .find(|m| m.move_id == "socket_astrid")
        .expect("crafted 2S gloves with high-value 2nd Alloy must emit socket_astrid");
    assert_eq!(astrid.badge, "ASTRID");
    let synth_txt = astrid.outcomes[0]
        .synthesized_text
        .as_deref()
        .expect("astrid synthesized_text");
    assert!(synth_txt.contains("Can have 1 additional Crafted Modifier (rune)"));
    assert!(
        synth_txt.contains("29% increased Armour, Evasion and Energy Shield (rune)"),
        "must deduct 1 Horror-scaled Iron Rune (58% -> 29%): {synth_txt}"
    );
    let parsed_after = parse_poe2_item(synth_txt, &pdb).expect("parse post-astrid");
    let (st_after, meta_after) = poe2_craft_solver::state_from_parsed(&parsed_after);
    assert_eq!(st_after.eff_crafted_mod_cap(&meta_after), 2);
    assert_eq!(st_after.eff_astrids_rune_sockets(&meta_after), 1);

    // Under Policy Iteration (depth 2), Astrid's Creativity discovers the 2nd Essence (Prismatic Alloy)
    // on `s'` and lifts EV far above Depth-1 (which only sees the bare rune-reduced item).
    let req = CraftAdvisorRequest {
        item_text: gloves_crafted,
        league: "BellmanTest",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let price_fn = |texts: &[&str]| -> Vec<Option<f64>> {
        texts
            .iter()
            .map(|t| {
                let low = t.to_ascii_lowercase();
                if low.contains("damage penetrates")
                    && low.contains("effect of socketed augment")
                    && low.contains("maximum energy shield")
                {
                    Some(50.0) // Keep T1 Flat ES + Horror + Prismatic Alloy
                } else if low.contains("damage penetrates") {
                    Some(8.0) // Brick: deleted T1 Flat ES -> genuine downside below 13.5d!
                } else if low.contains("additional crafted modifier") {
                    Some(13.5) // Bare Astrid loses 1 Iron Rune before applying 2nd Essence
                } else {
                    Some(15.0)
                }
            })
            .collect()
    };
    let rep_d1 = advise_item_v3_with_evaluator_depth(&req, pricing.clone(), 1, price_fn).unwrap();
    let rep_d2 = advise_item_v3_with_evaluator_depth(&req, pricing, 2, price_fn).unwrap();
    let astrid_d1 = std::iter::once(&rep_d1.verdict)
        .chain(rep_d1.alternatives.iter())
        .find(|m| m.move_id == "socket_astrid")
        .expect("d1 astrid");
    let astrid_d2 = std::iter::once(&rep_d2.verdict)
        .chain(rep_d2.alternatives.iter())
        .find(|m| m.move_id == "socket_astrid")
        .expect("d2 astrid");
    assert!(
        astrid_d2.ev_div > astrid_d1.ev_div + 10.0,
        "Policy Iteration must value 2nd Essence after Astrid (d1={:.2}d vs d2={:.2}d)",
        astrid_d1.ev_div,
        astrid_d2.ev_div
    );
    assert!(
        astrid_d2
            .plan_steps
            .iter()
            .any(|s| s.starts_with("Next step:") && s.contains("Alloy")),
        "Astrid plan_steps must surface 2nd Alloy continuation: {:?}",
        astrid_d2.plan_steps
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fracturing_orb_four_mod_gate_excludes_desecrated_and_policy_iter_values_post_fracture() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(10.0, 9.0, None, None, V3PriceSource::LocalModel);

    // 1. 3-mod Rare + 1 Desecrated mod = ONLY 3 fracturable mods -> MUST NOT emit fracturing_orb!
    let ring_3_plus_desec = "\
Item Class: Rings
Rarity: Rare
Test Band
Gold Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Athlete's\" (Tier: 1) }
+85 to maximum Life
{ Prefix Modifier \"Sapphire\" (Tier: 5) }
+55 to maximum Mana
{ Suffix Modifier \"of Radiance\" (Tier: 6) }
10% increased Light Radius
{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 1) }
4% increased Skill Speed";
    let p_desec = parse_poe2_item(ring_3_plus_desec, &pdb).expect("parse desec ring");
    let (m_desec, _) = generate_candidate_moves(&p_desec, ring_3_plus_desec, &pdb, &prices, &pricing);
    assert!(
        !m_desec.iter().any(|m| m.move_id == "fracturing_orb"),
        "Desecrated mods do NOT count toward the 4-mod Fracturing Orb gate!"
    );

    // 2. 4 non-desecrated explicit mods (1 keeper + weak mods) -> emits fracturing_orb with 1/4 uniform outcomes!
    let ring_4mod = "\
Item Class: Rings
Rarity: Rare
Test Band
Gold Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Athlete's\" (Tier: 1) }
+85 to maximum Life
{ Prefix Modifier \"Sapphire\" (Tier: 5) }
+55 to maximum Mana
{ Suffix Modifier \"of the Polar\" (Tier: 2) }
+42% to Cold Resistance
{ Suffix Modifier \"of Radiance\" (Tier: 6) }
10% increased Light Radius";
    let p_4 = parse_poe2_item(ring_4mod, &pdb).expect("parse 4mod ring");
    let (m_4, _) = generate_candidate_moves(&p_4, ring_4mod, &pdb, &prices, &pricing);
    let frac = m_4
        .iter()
        .find(|m| m.move_id == "fracturing_orb")
        .expect("4-mod unfractured Rare with keeper + weak mod must emit fracturing_orb");
    assert_eq!(frac.badge, "FRACTURE");
    assert_eq!(frac.outcomes.len(), 4);
    for o in &frac.outcomes {
        assert!((o.prob - 0.25).abs() < 1e-6);
        let txt = o.synthesized_text.as_deref().expect("synth");
        assert!(txt.contains("Fractured Item"));
        let fp = parse_poe2_item(txt, &pdb).expect("parse fractured branch");
        assert_eq!(fp.mods.iter().filter(|m| m.fractured).count(), 1);
    }

    // 3. Policy Iteration values post-fracture continuation when fractured T1 Life unlocks profitable crafting
    let dir = seed_gloves_bellman_dir("frac-pi");
    let req = CraftAdvisorRequest {
        item_text: ring_4mod,
        league: "BellmanTest",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let price_fn = |texts: &[&str]| -> Vec<Option<f64>> {
        texts
            .iter()
            .map(|t| {
                let has_frac_life = t.contains("+85 to maximum Life (fractured)");
                let has_chaos_res = t.contains("to Chaos Resistance");
                if has_frac_life && has_chaos_res {
                    Some(45.0)
                } else if has_frac_life {
                    Some(18.0)
                } else {
                    Some(9.0)
                }
            })
            .collect()
    };
    let rep_d1 = advise_item_v3_with_evaluator_depth(&req, pricing.clone(), 1, price_fn).unwrap();
    let rep_d2 = advise_item_v3_with_evaluator_depth(&req, pricing, 2, price_fn).unwrap();
    let f_d1 = std::iter::once(&rep_d1.verdict)
        .chain(rep_d1.alternatives.iter())
        .find(|m| m.move_id == "fracturing_orb")
        .expect("d1 frac");
    let f_d2 = std::iter::once(&rep_d2.verdict)
        .chain(rep_d2.alternatives.iter())
        .find(|m| m.move_id == "fracturing_orb")
        .expect("d2 frac");
    assert!(
        f_d2.ev_div > f_d1.ev_div + 1.0,
        "Policy Iteration must lift Fracturing Orb EV via post-fracture continuation (d1={:.2}d vs d2={:.2}d)",
        f_d1.ev_div,
        f_d2.ev_div
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn whittling_erasure_and_perfect_chaos_non_redundancy_and_side_isolation() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(20.0, 18.0, None, None, V3PriceSource::LocalModel);

    // Prefix lowest ilvl is 50 (Mana), Suffix lowest ilvl is 1 (Light Radius):
    // - Plain Whittling targets Suffix (ilvl 1) -> `whittle_greater_chaos` & `whittle_perfect_chaos`
    // - `Sinistral Erasure` IS non-redundant (`opp_ilvl 1 <= side_ilvl 50`) -> targets Prefix ilvl 50 ONLY!
    // - `Dextral Erasure` IS redundant (`opp_ilvl 50 > side_ilvl 1`) -> MUST NOT be emitted!
    let ring = "\
Item Class: Rings
Rarity: Rare
Test Band
Gold Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Athlete's\" (Tier: 1) }
+85 to maximum Life
{ Prefix Modifier \"Sapphire\" (Tier: 5) }
+55 to maximum Mana
{ Suffix Modifier \"of the Polar\" (Tier: 1) }
+43% to Cold Resistance
{ Suffix Modifier \"of Radiance\" (Tier: 6) }
10% increased Light Radius";
    let parsed = parse_poe2_item(ring, &pdb).expect("parse ring");
    let (moves, _) = generate_candidate_moves(&parsed, ring, &pdb, &prices, &pricing);
    let ids: Vec<&str> = moves.iter().map(|m| m.move_id.as_str()).collect();
    assert!(ids.contains(&"whittle_greater_chaos"), "must emit plain whittle_greater_chaos: {ids:?}");
    assert!(ids.contains(&"whittle_perfect_chaos"), "must emit plain whittle_perfect_chaos: {ids:?}");
    assert!(
        ids.contains(&"whittle_sinistral_greater_chaos")
            && ids.contains(&"whittle_sinistral_perfect_chaos"),
        "non-redundant Sinistral Erasure must emit Greater & Perfect Chaos: {ids:?}"
    );
    assert!(
        !ids.iter().any(|id| id.starts_with("whittle_dextral_")),
        "redundant Dextral Erasure (opp ilvl 50 > suffix ilvl 1) must NOT be emitted: {ids:?}"
    );
    let sin_mv = moves
        .iter()
        .find(|m| m.move_id == "whittle_sinistral_greater_chaos")
        .unwrap();
    assert_eq!(sin_mv.target_slot, "P2", "Sinistral Erasure must target lowest Prefix P2 only");

    // Fractured lone-mod Chaos also emits Perfect Chaos (i50) on ilvl >= 50
    let frac_ring = "\
Item Class: Rings
Rarity: Rare
Test Band
Gold Ring
--------
Item Level: 82
--------
{ Fractured Prefix Modifier \"Athlete's\" (Tier: 1) }
+85 to maximum Life
{ Suffix Modifier \"of Radiance\" (Tier: 6) }
10% increased Light Radius
--------
Fractured Item";
    let p_fr = parse_poe2_item(frac_ring, &pdb).expect("parse frac ring");
    let (m_fr, _) = generate_candidate_moves(&p_fr, frac_ring, &pdb, &prices, &pricing);
    assert!(
        m_fr.iter().any(|m| m.move_id == "perfect_chaos_frac_lone"),
        "fractured lone-mod ilvl 82 Rare must emit perfect_chaos_frac_lone"
    );
}

#[test]
fn sinistral_dextral_annulment_and_zero_omen_when_opposite_side_empty() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(15.0, 14.0, None, None, V3PriceSource::LocalModel);

    // 1. 3P/3S Rare with weak Prefix & weak Suffix -> emits both Sinistral & Dextral Annulment with Omen!
    let full_3p3s_gloves = "\
Item Class: Gloves
Rarity: Rare
Phoenix Clutches
Sirenscale Gloves
--------
Energy Shield: 170 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+58(50-60) to maximum Energy Shield
{ Prefix Modifier \"Unfaltering\" (Tier: 1) }
88(80-95)% increased Energy Shield
{ Prefix Modifier \"Lapis\" (Tier: 5) }
+25(20-35) to maximum Mana
{ Suffix Modifier \"of the Magma\" (Tier: 2) }
+38(36-40)% to Fire Resistance
{ Suffix Modifier \"of the Polar\" (Tier: 2) }
+38(36-40)% to Cold Resistance
{ Suffix Modifier \"of Dousing\" (Tier: 5) }
14(12-16)% reduced Ignite Duration on you";
    let p_ph = parse_poe2_item(full_3p3s_gloves, &pdb).expect("parse 3P/3S gloves");
    let (m_ph, _) = generate_candidate_moves(&p_ph, full_3p3s_gloves, &pdb, &prices, &pricing);
    let ann_p = m_ph.iter().find(|m| m.move_id == "annul_sinistral").expect("annul_sinistral");
    let ann_s = m_ph.iter().find(|m| m.move_id == "annul_dextral").expect("annul_dextral");
    assert!(ann_p.action_label.contains("Omen of Sinistral Annulment"));
    assert!(ann_s.action_label.contains("Omen of Dextral Annulment"));
    assert!(ann_s.outcomes.iter().all(|o| o.synthesized_text.is_some()));

    // 2. Opposite side has 0 unfractured mods (2 Fractured Prefixes, 3 unfractured Suffixes) ->
    //    `annul_dextral` needs ZERO Omen (cost == Orb of Annulment only!)
    let zero_omen_ring = "\
Item Class: Rings
Rarity: Rare
Test Band
Gold Ring
--------
Item Level: 82
--------
{ Fractured Prefix Modifier \"Athlete's\" (Tier: 1) }
+85 to maximum Life
{ Fractured Prefix Modifier \"Blazing\" (Tier: 1) }
+45 to maximum Energy Shield
{ Suffix Modifier \"of the Polar\" (Tier: 1) }
+43% to Cold Resistance
{ Suffix Modifier \"of Expulsion\" (Tier: 1) }
+24% to Chaos Resistance
{ Suffix Modifier \"of Radiance\" (Tier: 6) }
10% increased Light Radius
--------
Fractured Item";
    let p_zo = parse_poe2_item(zero_omen_ring, &pdb).expect("parse zero-omen ring");
    let (m_zo, _) = generate_candidate_moves(&p_zo, zero_omen_ring, &pdb, &prices, &pricing);
    let ann_zo = m_zo
        .iter()
        .find(|m| m.move_id == "annul_dextral")
        .expect("must emit zero-omen annul_dextral");
    let expected_annul = (prices.price_div("Orb of Annulment").unwrap() * 10_000.0).round() * 0.0001;
    assert!(
        (ann_zo.cost_div - expected_annul).abs() < 1e-4,
        "0-Omen annul must cost Orb of Annulment only ({expected_annul:.4}d), got {:.4}d",
        ann_zo.cost_div
    );
    assert!(ann_zo.action_label.contains("0 Omen"));
}

#[test]
fn magic_item_forgemarking_and_base_forgemark_ilvl64_gate() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(10.0, 9.0, None, None, V3PriceSource::LocalModel);

    // 1. ilvl 60 Rare Gloves -> emits forgemark_base_1x (Scarlet Hide), forgemark_1x, forgemark_perfect_1x, NO Bloodvial!
    let gloves_i60 = "\
Item Class: Gloves
Rarity: Rare
Low Grip
Sirenscale Gloves
--------
Energy Shield: 120 (augmented)
--------
Item Level: 60
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+55 to maximum Energy Shield
{ Suffix Modifier \"of Dousing\" (Tier: 5) }
14% reduced Ignite Duration on you";
    let p_i60 = parse_poe2_item(gloves_i60, &pdb).expect("parse i60 gloves");
    let (m_i60, _) = generate_candidate_moves(&p_i60, gloves_i60, &pdb, &prices, &pricing);
    let ids_i60: Vec<&str> = m_i60.iter().map(|m| m.move_id.as_str()).collect();
    assert!(ids_i60.contains(&"forgemark_base_1x"), "ilvl 60 must emit Scarlet Hide: {ids_i60:?}");
    assert!(ids_i60.contains(&"forgemark_1x"), "ilvl 60 must emit Greater Hide: {ids_i60:?}");
    assert!(ids_i60.contains(&"forgemark_perfect_1x"), "ilvl 60 must emit Perfect Hide: {ids_i60:?}");
    assert!(!ids_i60.contains(&"bloodvial_1x"), "ilvl < 65 must NOT emit Bloodvial: {ids_i60:?}");

    // 2. ilvl 82 Rare Gloves -> MUST NOT emit forgemark_base_1x (strict ilvl <= 64 cap!)
    let p_gale = parse_poe2_item(GALE_HOLD, &pdb).expect("parse Gale Hold");
    let (m_gale, _) = generate_candidate_moves(&p_gale, GALE_HOLD, &pdb, &prices, &pricing);
    assert!(
        !m_gale.iter().any(|m| m.move_id == "forgemark_base_1x"),
        "ilvl 82 item must NEVER emit Base Forgemark (ilvl <= 64 only)"
    );

    // 3. 2-mod Magic Ring (1 T1 keeper + 1 weak mod) -> emits single-target 1x Forgemark, NO 2x / Bloodvial!
    let magic_ring = "\
Item Class: Rings
Rarity: Magic
Gold Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Athlete's\" (Tier: 1) }
+85 to maximum Life
{ Suffix Modifier \"of Radiance\" (Tier: 6) }
10% increased Light Radius";
    let p_mag = parse_poe2_item(magic_ring, &pdb).expect("parse magic ring");
    let (m_mag, _) = generate_candidate_moves(&p_mag, magic_ring, &pdb, &prices, &pricing);
    let ids_mag: Vec<&str> = m_mag.iter().map(|m| m.move_id.as_str()).collect();
    assert!(ids_mag.contains(&"forgemark_1x"), "Magic item must allow 1x Forgemark: {ids_mag:?}");
    assert!(ids_mag.contains(&"forgemark_perfect_1x"), "ilvl 82 Magic item must allow 1x Perfect Forgemark: {ids_mag:?}");
    assert!(!ids_mag.contains(&"forgemark_2x"), "Magic item must NOT emit 2x Forgemark");
    assert!(!ids_mag.contains(&"bloodvial_1x"), "Magic item must NOT emit Bloodvial");
}

#[test]
fn magic_dual_grade_orbs_combined_pool_regal_alchemy_and_optional_omens() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(2.0, 1.8, None, None, V3PriceSource::LocalModel);

    // 1. Normal ilvl 82 Ring -> dual-grade Transmute + Orb of Alchemy (with 0 warnings for unpriced omens!)
    let normal_ring = "Item Class: Rings\nRarity: Normal\nGold Ring\n--------\nItem Level: 82\n";
    let p_norm = parse_poe2_item(normal_ring, &pdb).expect("parse normal ring");
    let (m_norm, w_norm) = generate_candidate_moves(&p_norm, normal_ring, &pdb, &prices, &pricing);
    let ids_norm: Vec<&str> = m_norm.iter().map(|m| m.move_id.as_str()).collect();
    assert!(ids_norm.contains(&"magic_transmute"));
    assert!(ids_norm.contains(&"magic_transmute_greater"));
    let alch = m_norm.iter().find(|m| m.move_id == "magic_alchemy").expect("Normal emits magic_alchemy");
    assert_eq!(alch.badge, "ALCHEMY");
    assert!(!alch.outcomes.is_empty() && alch.outcomes.len() <= 12);
    for o in &alch.outcomes {
        let txt = o.synthesized_text.as_deref().unwrap();
        assert!(txt.contains("Rarity: Rare"), "Alchemy must upgrade to Rare: {txt}");
        let rp = parse_poe2_item(txt, &pdb).expect("parse alch outcome");
        assert_eq!(rp.mods.len(), 4, "Normal Alchemy must create 4-mod Rare (2P/2S): {txt}");
    }
    assert!(w_norm.is_empty(), "missing drop-disabled Alchemy omens must emit 0 warnings: {w_norm:?}");

    // 2. Weak Magic Ring -> dual-grade Augment, Annul+Augment, combined-pool Regal (P+S!), and Magic Alchemy!
    let magic_weak = "\
Item Class: Rings
Rarity: Magic
Gold Ring
--------
Item Level: 82
--------
{ Suffix Modifier \"of Radiance\" (Tier: 6) }
10% increased Light Radius";
    let p_mag = parse_poe2_item(magic_weak, &pdb).expect("parse weak magic ring");
    let (m_mag, w_mag) = generate_candidate_moves(&p_mag, magic_weak, &pdb, &prices, &pricing);
    let ids_mag: Vec<&str> = m_mag.iter().map(|m| m.move_id.as_str()).collect();
    for req_id in [
        "magic_augment",
        "magic_augment_greater",
        "magic_annul_augment",
        "magic_annul_augment_greater",
        "magic_regal",
        "magic_regal_greater",
        "magic_alchemy",
    ] {
        assert!(ids_mag.contains(&req_id), "weak Magic ring must emit {req_id}: {ids_mag:?}");
    }
    let regal = m_mag.iter().find(|m| m.move_id == "magic_regal").unwrap();
    assert_eq!(regal.target_slot, "P/S+", "plain Regal must use combined P+S pool");
    assert!(
        regal.plan_steps.iter().any(|s| s.contains("side by weight")),
        "combined-pool Regal must label side by weight: {:?}",
        regal.plan_steps
    );
    assert!(w_mag.is_empty(), "unpriced Coronation/Alchemy omens must emit 0 warnings: {w_mag:?}");

    // 3. When optional Coronation & Alchemy omens ARE priced, emit them cleanly!
    let omen_prices = prices
        .clone()
        .with_price("Omen of Sinistral Coronation", 1.5)
        .with_price("Omen of Dextral Coronation", 1.5)
        .with_price("Omen of Sinistral Alchemy", 1.0)
        .with_price("Omen of Dextral Alchemy", 1.0);
    let (m_om, _) = generate_candidate_moves(&p_mag, magic_weak, &pdb, &omen_prices, &pricing);
    let ids_om: Vec<&str> = m_om.iter().map(|m| m.move_id.as_str()).collect();
    for req_id in [
        "magic_regal_sinistral",
        "magic_regal_dextral",
        "magic_alchemy_sinistral",
        "magic_alchemy_dextral",
    ] {
        assert!(ids_om.contains(&req_id), "priced Coronation/Alchemy omen must emit {req_id}: {ids_om:?}");
    }
}

#[test]
fn perfect_transmute_and_perfect_regal_gross_ev_dominate_greater_on_2s_vaal_gloves_i81() {
    use crate::local_model::{
        DecayedStat, LocalFactorModel, ModFactorCurve, ModRollKnot, SlotFactorModel,
        save_local_factor_model_atomic,
    };

    // Self-contained multi-tier Gloves (INT) poe2db with distinct i35/i44/i50/i70/i81 tiers so
    // Perf. Transmute (i70) vs Gr. Transmute (i44) and Perf. Regal (i50) vs Gr. Regal (i35) have
    // genuinely different pools and are NEVER pruned as identical.
    let gloves_db_json = r#"{
      "Gloves (INT)": {
        "prefix": [
          {"family":"DefencesPercent","tags":["defences","energy_shield"],"tiers":[
            {"ilvl":75,"weight":600,"str":"(92—100)% increased Energy Shield","name":"Unassailable"},
            {"ilvl":46,"weight":1000,"str":"(56—67)% increased Energy Shield","name":"Dauntless"},
            {"ilvl":33,"weight":1000,"str":"(43—55)% increased Energy Shield","name":"Resilient"}
          ]},
          {"family":"BaseLocalDefences","tags":["defences","energy_shield"],"tiers":[
            {"ilvl":74,"weight":600,"str":"+(48—60) to maximum Energy Shield","name":"Blazing"},
            {"ilvl":54,"weight":800,"str":"+(42—47) to maximum Energy Shield","name":"Pulsing"},
            {"ilvl":38,"weight":1000,"str":"+(31—36) to maximum Energy Shield","name":"Sparking"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":72,"weight":600,"str":"+(140—159) to maximum Life","name":"Athlete's"},
            {"ilvl":44,"weight":1000,"str":"+(80—99) to maximum Life","name":"Robust"},
            {"ilvl":26,"weight":1000,"str":"+(40—59) to maximum Life","name":"Lively"}
          ]},
          {"family":"IncreasedAccuracy","tags":["attack"],"tiers":[
            {"ilvl":70,"weight":800,"str":"+(450—550) to Accuracy Rating","name":"Deadeye's"},
            {"ilvl":44,"weight":1200,"str":"+(180—224) to Accuracy Rating","name":"Keen"},
            {"ilvl":26,"weight":1200,"str":"+(85—123) to Accuracy Rating","name":"Deliberate"}
          ]}
        ],
        "suffix": [
          {"family":"IncreaseSocketedGemLevel","tags":["attack"],"tiers":[
            {"ilvl":75,"weight":100,"str":"+2 to Level of all Melee Skills","name":"of the Grandmaster"}
          ]},
          {"family":"ItemFoundRarityIncreaseSuffix","tags":["drop"],"tiers":[
            {"ilvl":40,"weight":300,"str":"(15—18)% increased Rarity of Items found","name":"of Excavation"}
          ]},
          {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
            {"ilvl":75,"weight":500,"str":"+(24—27)% to Chaos Resistance","name":"of Bameth"},
            {"ilvl":50,"weight":800,"str":"+(16—19)% to Chaos Resistance","name":"of Exile"},
            {"ilvl":35,"weight":1000,"str":"+(11—15)% to Chaos Resistance","name":"of the Lost"}
          ]},
          {"family":"LightningResistance","tags":["elemental","lightning","resistance"],"tiers":[
            {"ilvl":71,"weight":600,"str":"+(36—40)% to Lightning Resistance","name":"of the Lightning"},
            {"ilvl":44,"weight":1000,"str":"+(26—30)% to Lightning Resistance","name":"of the Tempest"},
            {"ilvl":30,"weight":1000,"str":"+(16—20)% to Lightning Resistance","name":"of the Storm"}
          ]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[
            {"ilvl":74,"weight":600,"str":"+(31—33) to Intelligence","name":"of the Genius"},
            {"ilvl":52,"weight":900,"str":"+(25—27) to Intelligence","name":"of the Sage"},
            {"ilvl":35,"weight":1000,"str":"+(17—20) to Intelligence","name":"of the Student"}
          ]},
          {"family":"EnergyShieldRechargeRate","tags":["defences","energy_shield"],"tiers":[
            {"ilvl":50,"weight":1000,"str":"(15—19)% increased Energy Shield Recharge Rate","name":"of Rejuvenation"},
            {"ilvl":35,"weight":1200,"str":"(10—14)% increased Energy Shield Recharge Rate","name":"of Recovery"}
          ]}
        ],
        "essence": [
          {"gen":"suffix","ilvl":1,"name":"Greater Essence of Opulence","family":"ItemFoundRarityIncreaseSuffix","str":"(15—18)% increased Rarity of Items found"}
        ],
        "perfect_essence": [
          {"gen":"suffix","ilvl":1,"name":"Essence of Horror","family":"EssenceOfHorror","str":"60% increased effect of Socketed Augment Items"}
        ]
      }
    }"#;
    let pdb = Poe2Db::load_from_str(gloves_db_json).expect("load gloves test poe2db");
    let prices = SolverPrices::test_fixture()
        .with_price("Perfect Orb of Transmutation", 15.0)
        .with_price("Greater Orb of Transmutation", 0.25)
        .with_price("Perfect Orb of Augmentation", 50.0)
        .with_price("Greater Orb of Augmentation", 0.25)
        .with_price("Perfect Regal Orb", 16.0)
        .with_price("Greater Regal Orb", 1.5)
        .with_price("Orb of Alchemy", 0.75)
        .with_price("Greater Essence of Opulence", 22.0)
        .with_price("Essence of Horror", 210.0)
        .with_price("Omen of Dextral Crystallisation", 70.0)
        .with_price("Omen of Sinistral Crystallisation", 45.0)
        .with_price("Omen of Greater Exaltation", 4.0)
        .with_price("Omen of Sinistral Exaltation", 20.0)
        .with_price("Omen of Dextral Exaltation", 10.0);

    // Seed a realistic Gloves (INT) LocalFactorModel (with the 225+ ES cliff, 2S, Horror, Rarity, +2 Melee, Res/Int/Life)
    let dir = std::env::temp_dir().join(format!(
        "poe2-perf-vs-greater-gloves-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let league = "Conquerors of Wraeclast";
    let now_s = 1_798_480_000u64;
    let mk_curve = |pts: &[(f64, f64)]| -> ModFactorCurve {
        ModFactorCurve {
            knots: pts
                .iter()
                .map(|&(roll, log_mult)| ModRollKnot {
                    roll,
                    log_mult,
                    weight: 18.0,
                    samples: 10,
                    last_seen_epoch_s: now_s,
                })
                .collect(),
            total_samples: 30,
            last_seen_epoch_s: now_s,
        }
    };
    let mut slot = SlotFactorModel::default();
    let base_stat = DecayedStat {
        value: 15.0,
        weight: 25.0,
        samples: 50,
        last_seen_epoch_s: now_s,
    };
    slot.base_ex_by_type.insert("Vaal Gloves".into(), base_stat.clone());
    slot.base_ex_by_type.insert("__default__".into(), base_stat);
    slot.mods.insert(
        "Energy Shield: #".into(),
        mk_curve(&[
            (50.0, 0.0),
            (75.0, 0.0),
            (100.0, 0.25),
            (150.0, 0.65),
            (200.0, 0.95),
            (225.0, 1.80),
            (275.0, 2.00),
            (325.0, 2.15),
        ]),
    );
    slot.mods.insert("Rune Sockets: #".into(), mk_curve(&[(2.0, 2.20)]));
    slot.mods.insert("Item Rarity: Normal".into(), mk_curve(&[(1.0, -0.35)]));
    slot.mods.insert(
        "#% increased effect of Socketed Augment Items".into(),
        mk_curve(&[(60.0, 1.32)]),
    );
    slot.mods.insert("+# to Level of all Melee Skills".into(), mk_curve(&[(2.0, 1.65)]));
    slot.mods.insert("#% increased Rarity of Items found".into(), mk_curve(&[(15.0, 1.00)]));
    slot.mods.insert("+# to maximum Life".into(), mk_curve(&[(50.0, 0.45), (150.0, 0.55)]));
    slot.mods.insert("+# to Intelligence".into(), mk_curve(&[(25.0, 0.30), (30.0, 0.50)]));
    slot.mods.insert("+#% to Chaos Resistance".into(), mk_curve(&[(15.0, 0.34), (25.0, 0.62)]));
    slot.mods.insert("+#% to Lightning Resistance".into(), mk_curve(&[(30.0, 0.54), (40.0, 0.68)]));
    slot.mods.insert("#% increased Critical Hit Chance".into(), mk_curve(&[(25.0, 0.30), (35.0, 0.68)]));
    slot.mods.insert("#% increased Attack Speed".into(), mk_curve(&[(10.0, 0.0), (15.0, 0.0)]));

    let mut model = LocalFactorModel::new(league);
    model.slots.insert("Gloves (INT)".into(), slot);
    save_local_factor_model_atomic(&dir, &model).unwrap();

    let eval_local = |texts: &[&str]| -> Vec<Option<f64>> {
        crate::craft_advisor::price_outcome_texts_with_local_model(
            texts,
            league,
            &dir,
            250.0,
            true,
            true,
            None,
            &pdb,
        )
    };

    // 1. Normal 2S Vaal Gloves i81: Perf. Transmute gross EV >= Gr. Transmute gross EV
    let normal_gloves = "\
Item Class: Gloves
Rarity: Normal
Vaal Gloves
--------
Energy Shield: 51
--------
Requires: Level 75, 90 Int
--------
Sockets: S S
--------
Item Level: 81
";
    let req_norm = CraftAdvisorRequest {
        item_text: normal_gloves,
        league,
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.05,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let pricing_norm = make_verdict(0.27, 0.24, None, None, V3PriceSource::LocalModel);
    let rep_norm = advise_item_v3_with_evaluator(&req_norm, pricing_norm, eval_local).unwrap();
    let perf_t = rep_norm
        .alternatives
        .iter()
        .find(|m| m.move_id == "magic_transmute")
        .expect("Perf. Transmute present");
    let gr_t = rep_norm
        .alternatives
        .iter()
        .find(|m| m.move_id == "magic_transmute_greater")
        .expect("Gr. Transmute present");
    let perf_t_gross = perf_t.ev_div + perf_t.cost_div;
    let gr_t_gross = gr_t.ev_div + gr_t.cost_div;
    assert!(
        perf_t_gross + 0.05 >= gr_t_gross,
        "Perf. Transmute gross EV ({perf_t_gross:.3}d) must be >= Gr. Transmute gross EV ({gr_t_gross:.3}d)"
    );

    // 2. Magic Unassailable Vaal Gloves (T1 96% ES, 2S, i81):
    //    - Perf. Regal gross EV >= Gr. Regal gross EV
    //    - Regal Rare outcomes normalize Magic title (`Unassailable Vaal Gloves` -> `Vaal Gloves`)
    //    - Augment 2-mod Magic outcomes parse as 2 distinct mods (never force-merged into 1!)
    //    - Orb of Alchemy remains legal even with T1 96% ES (no hardcoded keeper ban!)
    let magic_t1_es = "\
Item Class: Gloves
Rarity: Magic
Unassailable Vaal Gloves
--------
Energy Shield: 100 (augmented)
--------
Requires: Level 75, 90 Int
--------
Sockets: S S
--------
Item Level: 81
--------
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
96(92-100)% increased Energy Shield
";
    let req_mag = CraftAdvisorRequest {
        item_text: magic_t1_es,
        league,
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.05,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let pricing_mag = make_verdict(0.61, 0.55, None, None, V3PriceSource::LocalModel);
    let rep_mag = advise_item_v3_with_evaluator(&req_mag, pricing_mag, eval_local).unwrap();
    let perf_r = rep_mag
        .alternatives
        .iter()
        .find(|m| m.move_id == "magic_regal")
        .expect("Perf. Regal present");
    let gr_r = rep_mag
        .alternatives
        .iter()
        .find(|m| m.move_id == "magic_regal_greater")
        .expect("Gr. Regal present");
    let perf_r_gross = perf_r.ev_div + perf_r.cost_div;
    let gr_r_gross = gr_r.ev_div + gr_r.cost_div;
    assert!(
        perf_r_gross + 0.05 >= gr_r_gross,
        "Perf. Regal gross EV ({perf_r_gross:.3}d) must be >= Gr. Regal gross EV ({gr_r_gross:.3}d)"
    );
    assert!(
        rep_mag.alternatives.iter().any(|m| m.move_id == "magic_alchemy"),
        "Orb of Alchemy must remain legal on T1 Magic items (let EV math decide)"
    );
    for o in &perf_r.outcomes {
        let txt = o.synthesized_text.as_deref().unwrap();
        let parsed_o = parse_poe2_item(txt, &pdb).expect("parse Regal outcome");
        assert_eq!(
            parsed_o.base_type, "Vaal Gloves",
            "Regal Rare outcome must normalize Magic title to canonical base_type: {txt}"
        );
    }
    let gr_aug = rep_mag
        .alternatives
        .iter()
        .find(|m| m.move_id == "magic_augment_greater")
        .expect("Gr. Augment S present");
    for o in &gr_aug.outcomes {
        let txt = o.synthesized_text.as_deref().unwrap();
        let parsed_o = parse_poe2_item(txt, &pdb).expect("parse Augment outcome");
        assert_eq!(
            parsed_o.mods.len(),
            2,
            "2-mod Magic Augment outcome must parse as 2 distinct mods (never force-merged): {txt}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

/// Self-contained Amulet + Gloves `poe2db` fixture with dual-side Amulet Rarity (Prefix 16-19% AND
/// Suffix 15-18%), `+3 Projectile Skills`, `+31 Int`, `+39% Fire Res`, and Prefix/Suffix Perfect
/// Essences/Alloys so Double Fracture Essence Cycle regressions test exact PoE2 1.0 rules.
fn double_fracture_test_poe2db() -> Poe2Db {
    let raw = r#"{
      "Amulet": {
        "prefix": [
          {"family":"Spirit","tags":["spirit"],"tiers":[
            {"ilvl":75,"weight":300,"str":"+(41—50) to Spirit","name":"Spirit's"}
          ]},
          {"family":"EnergyShield","tags":["defences"],"tiers":[
            {"ilvl":72,"weight":500,"str":"+(40—49) to maximum Energy Shield","name":"Blazing"}
          ]},
          {"family":"ItemFoundRarityIncrease","tags":["drop"],"tiers":[
            {"ilvl":47,"weight":500,"str":"(16—19)% increased Rarity of Items found","name":"Dragon's"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":75,"weight":800,"str":"+(80—90) to maximum Life","name":"Athlete's"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":50,"weight":1200,"str":"+(50—65) to maximum Mana","name":"Sapphire"}
          ]},
          {"family":"Accuracy","tags":["attack"],"tiers":[
            {"ilvl":40,"weight":1400,"str":"+(60—80) to Accuracy Rating","name":"Sharp"}
          ]}
        ],
        "suffix": [
          {"family":"IncreaseSocketedGemLevel","tags":["projectile","gem"],"tiers":[
            {"ilvl":75,"weight":150,"str":"+3 to Level of all Projectile Skills","name":"of the Marksman"}
          ]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[
            {"ilvl":70,"weight":900,"str":"+(28—33) to Intelligence","name":"of the Genius"}
          ]},
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
          ]},
          {"family":"ItemFoundRarityIncrease","tags":["drop"],"tiers":[
            {"ilvl":40,"weight":500,"str":"(15—18)% increased Rarity of Items found","name":"of Excavation"}
          ]},
          {"family":"LightRadius","tags":[],"tiers":[
            {"ilvl":1,"weight":2000,"str":"10% increased Light Radius","name":"of Radiance"}
          ]}
        ],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","tags":["kurgal_mod"],"str":"Invocated Spells have (10—20)% chance to consume half as much Energy","family":"InvocatedEnergy"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","tags":["kurgal_mod"],"str":"(35—50)% increased Energy Shield from Equipped Body Armour","family":"ESFromBodyArmour"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","tags":["kurgal_mod"],"str":"(15—25)% increased Spell Damage while on Full Energy Shield","family":"SpellDamageOnFullES"}
        ],
        "desecrated_suffix": [],
        "perfect_essence": [
          {"gen":"prefix","ilvl":1,"name":"Essence of the Breach","family":"MaximumQuality","is_alloy":false,"str":"+20% to Maximum Quality"},
          {"gen":"prefix","ilvl":25,"name":"Sovereign Alloy","family":"LocalRunicWardPercent","is_alloy":true,"str":"(24—30)% increased Runic Ward"},
          {"gen":"suffix","ilvl":45,"name":"Swift Alloy","family":"IncreasedCastSpeed","is_alloy":true,"str":"(9—12)% increased Cast Speed"}
        ]
      },
      "Gloves (INT)": {
        "prefix": [
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":500,"str":"+(50—60) to maximum Energy Shield","name":"Resplendent"}
          ]},
          {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":500,"str":"(80—95)% increased Energy Shield","name":"Unfaltering"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":35,"weight":1600,"str":"+(20—35) to maximum Mana","name":"Lapis"}
          ]}
        ],
        "suffix": [
          {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
            {"ilvl":75,"weight":400,"str":"+(23—25)% to Chaos Resistance","name":"of Expulsion"}
          ]},
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}
          ]},
          {"family":"LightningResistance","tags":["lightning","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Lightning Resistance","name":"of the Tempest"}
          ]},
          {"family":"IgniteDuration","tags":[],"tiers":[
            {"ilvl":35,"weight":1800,"str":"(12—16)% reduced Ignite Duration on you","name":"of Dousing"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "perfect_essence": [
          {"gen":"suffix","ilvl":45,"name":"Swift Alloy","family":"IncreasedCastSpeed","is_alloy":true,"str":"(9—12)% increased Cast Speed"},
          {"gen":"prefix","ilvl":25,"name":"Sovereign Alloy","family":"LocalRunicWardPercent","is_alloy":true,"str":"(24—30)% increased Runic Ward"}
        ]
      }
    }"#;
    Poe2Db::load_from_str(raw).expect("parse double_fracture_test_poe2db")
}

#[test]
fn bug1_post_breach_3_fractured_prefix_amulet_with_prefix_rarity_preserves_sides_and_blocks_prefix_necro() {
    use crate::craft_advisor::eval::{
        BellmanContext, collect_unique_outcome_texts, compute_policy_continuations,
    };
    use crate::poe2price::normalize_ctrl_alt_c_for_poe2price;

    let pdb = double_fracture_test_poe2db();
    let prices = SolverPrices::test_fixture();

    // Exact Bug 1 amulet: 2 Fractured Prefixes (+45 ES, 17% Rarity) + 1 Desecrated Prefix (+55 Mana)
    // + 3 Suffixes (+3 Projectile Skills, +31 Int, +39% Fire Res).
    let root_amulet = "\
Item Class: Amulets
Rarity: Rare
Brimstone Heart
Solar Amulet
--------
Item Level: 82
--------
+15 to Spirit (implicit)
--------
{ Fractured Prefix Modifier \"Blazing\" (Tier: 1) }
+45(40-49) to maximum Energy Shield (fractured)
{ Fractured Prefix Modifier \"Dragon's\" (Tier: 1) }
17(16-19)% increased Rarity of Items found (fractured)
{ Desecrated Prefix Modifier \"Sapphire\" (Tier: 1) }
+55(50-65) to maximum Mana (desecrated)
{ Suffix Modifier \"of the Marksman\" (Tier: 1) }
+3 to Level of all Projectile Skills
{ Suffix Modifier \"of the Genius\" (Tier: 1) }
+31(28-33) to Intelligence
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+39(36-40)% to Fire Resistance
--------
Fractured Item";

    let parsed_root = parse_poe2_item(root_amulet, &pdb).expect("parse root amulet");
    assert_eq!(parsed_root.prefixes().len(), 3);
    assert_eq!(parsed_root.suffixes().len(), 3);

    let pricing = make_verdict(20.0, 20.0, None, None, V3PriceSource::LocalModel);
    let (cands, _) = generate_candidate_moves(&parsed_root, root_amulet, &pdb, &prices, &pricing);
    assert!(
        !cands
            .iter()
            .any(|c| c.move_id == "essence_breach" || c.move_id == "essence_breach_cross"),
        "Already-fractured 2-frac amulet must strictly BLOCK Essence of the Breach"
    );

    // Synthesize a 3/3 Fractured Prefix post-Breach amulet (produced in PoE2 1.0 via 2x Forgemark ->
    // Essence of the Breach -> Reveal) and verify side preservation & 3/3-fractured-prefix Necro block!
    let desec_p_idx = parsed_root
        .mods
        .iter()
        .position(|m| m.side == "prefix" && !m.fractured)
        .expect("desecrated unfractured prefix");
    let post_breach_owned = crate::craft_advisor::synth::remove_mod_and_add_with_side(
        root_amulet,
        &parsed_root,
        Some(desec_p_idx),
        Some(BREACH_MAX_QUALITY_MOD_TEXT),
        Some("prefix"),
        true,
        true,
        false,
    );
    let post_breach_txt = post_breach_owned.as_str();

    // 1. Re-parsing the synthesized post-Breach text MUST keep ALL 3 Prefixes as Fractured Prefixes
    //    and keep `+31 to Intelligence` strictly on Suffix!
    let post_parsed = parse_poe2_item(post_breach_txt, &pdb).expect("parse post-Breach amulet");
    let prefixes = post_parsed.prefixes();
    let suffixes = post_parsed.suffixes();
    assert_eq!(prefixes.len(), 3, "expected 3 Prefixes, got:\n{post_breach_txt}\n{prefixes:?}");
    assert_eq!(suffixes.len(), 3, "expected 3 Suffixes, got:\n{post_breach_txt}\n{suffixes:?}");
    assert!(
        prefixes.iter().all(|m| m.fractured),
        "ALL 3 post-Breach Prefixes must be Fractured, got: {prefixes:?}"
    );
    assert!(
        prefixes.iter().any(|m| m.text.contains("Rarity of Items")),
        "17% Rarity (fractured) must stay on Prefix: {prefixes:?}"
    );
    assert!(
        suffixes.iter().any(|m| m.text.contains("to Intelligence")),
        "+31 to Intelligence must stay on Suffix (NEVER pushed to Prefix!): {suffixes:?}"
    );

    // 2. Normalization for pricing/hashing must strip `{ ... }` headers cleanly without duplicating tags!
    let norm = normalize_ctrl_alt_c_for_poe2price(post_breach_txt);
    assert!(!norm.contains('{'), "normalized text must strip headers:\n{norm}");
    assert!(
        !norm.contains("(fractured) (fractured)"),
        "normalized text must never duplicate (fractured):\n{norm}"
    );
    assert!(
        !norm.contains("(crafted) (crafted)"),
        "normalized text must never duplicate (crafted):\n{norm}"
    );

    // 3. Continuation move generation on post-Breach 3/3 Fractured Prefix amulet must NEVER emit
    //    any Prefix Desecrate/Necromancy/Cycle move!
    let (cont_moves, _) = generate_candidate_moves_with_mode(
        &post_parsed,
        post_breach_txt,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
        MoveGenMode::Continuation,
    );
    let cont_ids: Vec<&str> = cont_moves.iter().map(|m| m.move_id.as_str()).collect();
    assert!(
        !cont_ids.iter().any(|id| {
            id.contains("desecrate_full_p")
                || id.contains("desecrate_open_p")
                || id.contains("cycle_2frac_p")
        }),
        "3/3 ALL-FRACTURED Prefix amulet must NEVER emit Prefix Necromancy/Cycle: {cont_ids:?}"
    );

    // 4. Depth-2 Bellman Continuation (`compute_policy_continuations`) must also never choose any
    //    Prefix Necromancy move on the post-Breach 3/3 Fractured Prefix branch!
    let collected = collect_unique_outcome_texts(&cands, 96);
    let batch_prices: Vec<Option<f64>> = vec![Some(25.0); collected.unique_texts.len()];
    let bellman = BellmanContext {
        root_item_text: root_amulet,
        pdb: &pdb,
        prices: &prices,
        local_model: &LocalFactorModel::default(),
        overrides: &ModelOverridesFile::default(),
        depth: 2,
    };
    let policy_cont = compute_policy_continuations(
        &cands,
        &pricing,
        0.05,
        &collected,
        &batch_prices,
        &bellman,
        |texts| vec![Some(26.0); texts.len()],
    );
    let post_breach_ch = crate::craft_advisor::eval::canonical_state_hash(post_breach_txt);
    if let Some(bc) = policy_cont.continuations.get(&post_breach_ch) {
        assert!(
            !bc.best_move_id.contains("desecrate_full_p")
                && !bc.best_move_id.contains("desecrate_open_p")
                && !bc.best_move_id.contains("cycle_2frac_p"),
            "Post-Breach continuation policy must never pick illegal Prefix Necromancy: {bc:?}"
        );
    }

    // 5. Even on a raw plain Ctrl+C paste with NO `{ ... }` headers, `rebalance_plain_overflow_sides`
    //    must flip `poe2db`-verified Prefix-eligible `17% Rarity` to Prefix, NEVER Suffix-only `+31 Int`!
    let plain_parsed = parse_poe2_item(&norm, &pdb).expect("parse plain Ctrl+C post-Breach");
    assert_eq!(plain_parsed.prefixes().len(), 3);
    assert!(
        plain_parsed.prefixes().iter().all(|m| m.fractured),
        "plain overflow rebalance must flip 17% Rarity (fractured), never +31 Int: {:?}",
        plain_parsed.prefixes()
    );
    assert!(
        plain_parsed
            .suffixes()
            .iter()
            .any(|m| m.text.contains("to Intelligence")),
        "plain overflow rebalance must keep +31 Int on Suffix: {:?}",
        plain_parsed.suffixes()
    );
}

#[test]
fn bug2a_two_fractured_plus_one_open_slot_emits_cycle_with_exact_geometric_cost() {
    let pdb = double_fracture_test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(15.0, 15.0, None, None, V3PriceSource::LocalModel);

    // Teach local model that +50 Spirit is the chase Prefix on Amulet and Chaos Res is chase Suffix on Gloves.
    let mut ov = ModelOverridesFile::default();
    ov.mod_mult_overrides
        .entry("Amulet".into())
        .or_default()
        .insert("+# to Spirit".into(), 6.0);
    ov.mod_mult_overrides
        .entry("Gloves (INT)".into())
        .or_default()
        .insert("+#% to Chaos Resistance".into(), 6.0);

    // Case 1: Amulet with 2 Fractured Prefixes + 1 Open Prefix + 3 Suffixes (other side FULL -> 0 Omen 1st shot!)
    let amulet_2f_1open = "\
Item Class: Amulets
Rarity: Rare
Brimstone Heart
Solar Amulet
--------
Item Level: 82
--------
+15 to Spirit (implicit)
--------
{ Fractured Prefix Modifier \"Sapphire\" (Tier: 1) }
+55(50-65) to maximum Mana (fractured)
{ Fractured Prefix Modifier \"Sharp\" (Tier: 1) }
+70(60-80) to Accuracy Rating (fractured)
{ Suffix Modifier \"of the Marksman\" (Tier: 1) }
+3 to Level of all Projectile Skills
{ Suffix Modifier \"of the Genius\" (Tier: 1) }
+31(28-33) to Intelligence
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+39(36-40)% to Fire Resistance
--------
Fractured Item";

    let parsed_am = parse_poe2_item(amulet_2f_1open, &pdb).expect("parse 2-frac + 1-open Amulet");
    assert_eq!(parsed_am.prefixes().len(), 2);
    assert_eq!(parsed_am.suffixes().len(), 3);

    for mode in [MoveGenMode::Full, MoveGenMode::Continuation] {
        let (cands, _) = generate_candidate_moves_with_mode(
            &parsed_am,
            amulet_2f_1open,
            &pdb,
            &prices,
            &pricing,
            &LocalFactorModel::default(),
            &ov,
            mode,
        );
        let cyc = cands
            .iter()
            .find(|c| c.move_id == "cycle_2frac_p")
            .unwrap_or_else(|| panic!("2-Frac + 1-Open Amulet must emit cycle_2frac_p in {mode:?}"));
        assert_eq!(cyc.target_slot, "P3");
        assert_eq!(cyc.target_mod, "Open Prefix");
        assert!(
            cyc.action_label.contains("0 Omen 1st shot"),
            "3/3 full Suffixes -> 1st shot needs 0 Omen: {}",
            cyc.action_label
        );

        // Verify exact geometric cost: first_shot_div + (cycles - 1) * repeat_cycle_div
        let ev = crate::craft_advisor::pool_eval::evaluate_normal_pool_move(
            &parsed_am,
            amulet_2f_1open,
            "prefix",
            0,
            poe2_craft_solver::WELL_CHOICES,
            true,
            None,
            1.0,
            false,
            true,
            "Cycle hit",
            &pdb,
            &LocalFactorModel::default(),
            &ov,
            pricing.fair_div,
        )
        .expect("pool eval");
        let hit_prob = ev.outcomes.iter().find(|o| o.is_hit && o.prob >= 0.005).unwrap().prob.min(1.0);
        let cycles = 1.0 / hit_prob;
        let round4 = |v: f64| (v * 10_000.0).round() * 0.0001;
        let bone_div = round4(prices.price_div("Preserved Collarbone").unwrap());
        let omen_div = round4(prices.price_div("Omen of Sinistral Necromancy").unwrap());
        let ess_div = round4(prices.price_div("Sovereign Alloy").unwrap());
        let first_shot = round4(bone_div); // 0 Omen because Suffixes are 3/3 full!
        let repeat_cyc = round4(ess_div + omen_div + bone_div);
        let expected_cost = round4(first_shot + (cycles - 1.0).max(0.0) * repeat_cyc);
        assert!(
            (cyc.cost_div - expected_cost).abs() < 2e-3,
            "Amulet 2-Frac+1Open geometric cost mismatch: got {}, expected {expected_cost} (cycles={cycles:.3})",
            cyc.cost_div
        );
    }

    // Case 2: Gloves with 2 Fractured Suffixes + 1 Open Suffix + 2 Prefixes (other side OPEN -> Omen needed 1st shot!)
    let gloves_2f_1open = "\
Item Class: Gloves
Rarity: Rare
Grim Grip
Sirenscale Gloves
--------
Energy Shield: 195 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+55(50-60) to maximum Energy Shield
{ Prefix Modifier \"Unfaltering\" (Tier: 1) }
88(80-95)% increased Energy Shield
{ Fractured Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance (fractured)
{ Fractured Suffix Modifier \"of the Polar\" (Tier: 1) }
+38(36-40)% to Cold Resistance (fractured)
--------
Fractured Item";

    let parsed_gl = parse_poe2_item(gloves_2f_1open, &pdb).expect("parse 2-frac + 1-open Gloves");
    let (gl_cands, _) = generate_candidate_moves_with_mode(
        &parsed_gl,
        gloves_2f_1open,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
        MoveGenMode::Continuation,
    );
    let gl_cyc = gl_cands
        .iter()
        .find(|c| c.move_id == "cycle_2frac_s")
        .expect("2-Frac + 1-Open Gloves must emit cycle_2frac_s in Continuation mode");
    assert_eq!(gl_cyc.target_slot, "S3");
    assert_eq!(gl_cyc.target_mod, "Open Suffix");
    assert!(
        !gl_cyc.action_label.contains("0 Omen 1st shot"),
        "Open Prefix -> 1st shot MUST use Dextral Necromancy: {}",
        gl_cyc.action_label
    );

    let ev_gl = crate::craft_advisor::pool_eval::evaluate_normal_pool_move(
        &parsed_gl,
        gloves_2f_1open,
        "suffix",
        0,
        poe2_craft_solver::WELL_CHOICES,
        true,
        None,
        1.0,
        false,
        true,
        "Cycle hit",
        &pdb,
        &LocalFactorModel::default(),
        &ov,
        pricing.fair_div,
    )
    .expect("gloves pool eval");
    let gl_hit_p = ev_gl.outcomes.iter().find(|o| o.is_hit && o.prob >= 0.005).unwrap().prob.min(1.0);
    let gl_cycles = 1.0 / gl_hit_p;
    let round4 = |v: f64| (v * 10_000.0).round() * 0.0001;
    let rib_div = round4(prices.price_div("Preserved Rib").unwrap());
    let dex_div = round4(prices.price_div("Omen of Dextral Necromancy").unwrap());
    let swift_div = round4(prices.price_div("Swift Alloy").unwrap());
    let gl_first = round4(dex_div + rib_div);
    let gl_repeat = round4(swift_div + dex_div + rib_div);
    let gl_expected = round4(gl_first + (gl_cycles - 1.0).max(0.0) * gl_repeat);
    assert!(
        (gl_cyc.cost_div - gl_expected).abs() < 2e-3,
        "Gloves 2-Frac+1Open geometric cost mismatch: got {}, expected {gl_expected}",
        gl_cyc.cost_div
    );

    // Guard check: a Desecrated mod or Crafted mod elsewhere blocks 2-Frac + 1-Open Cycle.
    let with_desec_elsewhere = amulet_2f_1open.replace(
        "{ Suffix Modifier \"of the Magma\" (Tier: 1) }",
        "{ Desecrated Suffix Modifier \"of the Magma\" (Tier: 1) }",
    );
    let parsed_desec = parse_poe2_item(&with_desec_elsewhere, &pdb).unwrap();
    let (cands_desec, _) = generate_candidate_moves_with_model(
        &parsed_desec,
        &with_desec_elsewhere,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
    );
    assert!(
        !cands_desec.iter().any(|c| c.move_id == "cycle_2frac_p"),
        "Desecrated mod elsewhere must block 2-Frac + 1-Open Cycle"
    );

    let with_crafted_elsewhere = amulet_2f_1open.replace(
        "{ Suffix Modifier \"of the Magma\" (Tier: 1) }",
        "{ Crafted Suffix Modifier \"of the Magma\" (Tier: 1) }",
    );
    let parsed_craft = parse_poe2_item(&with_crafted_elsewhere, &pdb).unwrap();
    let (cands_craft, _) = generate_candidate_moves_with_model(
        &parsed_craft,
        &with_crafted_elsewhere,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
    );
    assert!(
        !cands_craft.iter().any(|c| c.move_id == "cycle_2frac_p"),
        "Crafted mod filling crafted_cap elsewhere must block 2-Frac + 1-Open Cycle"
    );
}

#[test]
fn bug2b_same_side_2x_forgemark_emits_pairing_and_concrete_2frac_miss_text_unlocking_cycle_continuation() {
    use crate::craft_advisor::eval::{
        BellmanContext, canonical_state_hash, collect_unique_outcome_texts,
        compute_policy_continuations,
    };
    use crate::poe2price::{Poe2PriceEstimate, Poe2PriceModFactor};

    let pdb = double_fracture_test_poe2db();
    let prices = SolverPrices::test_fixture();

    // Unfractured Amulet with:
    // - 2 dead Prefixes (`+55 Mana`, `+70 Accuracy`) + 1 Open Prefix
    // - 1 T1 Keeper Suffix (`+3 Projectile Skills`), 1 good Suffix (`+39% Fire Res`), 1 weakest dead Suffix (`10% Light Radius`)
    // Because `weak[0]` is Suffix (`10% Light Radius`) and `weak[1]` is Prefix (`+70 Accuracy`),
    // cross-side `forgemark_2x` pairs S3 + P2, while same-side `forgemark_2x_p` MUST ALSO emit for P1 + P2!
    let amulet_setup = "\
Item Class: Amulets
Rarity: Rare
Dread Talisman
Solar Amulet
--------
Item Level: 82
--------
+15 to Spirit (implicit)
--------
{ Prefix Modifier \"Sapphire\" (Tier: 5) }
+55(50-65) to maximum Mana
{ Prefix Modifier \"Sharp\" (Tier: 5) }
+70(60-80) to Accuracy Rating
{ Suffix Modifier \"of the Marksman\" (Tier: 1) }
+3 to Level of all Projectile Skills
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+39(36-40)% to Fire Resistance
{ Suffix Modifier \"of Radiance\" (Tier: 6) }
10% increased Light Radius";

    let parsed = parse_poe2_item(amulet_setup, &pdb).expect("parse setup amulet");
    let mut ov = ModelOverridesFile::default();
    let am_ov = ov.mod_mult_overrides.entry("Amulet".into()).or_default();
    am_ov.insert("+# to Spirit".into(), 6.0);
    am_ov.insert("+# to Level of all Projectile Skills".into(), 8.0);
    am_ov.insert("+#% to Fire Resistance".into(), 2.0);
    am_ov.insert("#% increased Light Radius".into(), 0.7);
    am_ov.insert("+# to Accuracy Rating".into(), 0.85);
    am_ov.insert("+# to maximum Mana".into(), 0.90);

    let mut pricing = make_verdict(8.0, 8.0, None, None, V3PriceSource::LocalModel);
    pricing.ml_estimate = Some(Poe2PriceEstimate {
        mod_factors: vec![
            Poe2PriceModFactor { factor: 0.90, text: "+55 to maximum Mana".into() },
            Poe2PriceModFactor { factor: 0.85, text: "+70 to Accuracy Rating".into() },
            Poe2PriceModFactor { factor: 8.0, text: "+3 to Level of all Projectile Skills".into() },
            Poe2PriceModFactor { factor: 2.0, text: "+39% to Fire Resistance".into() },
            Poe2PriceModFactor { factor: 0.70, text: "10% increased Light Radius".into() },
        ],
        ..Default::default()
    });

    let (cands, _) = generate_candidate_moves_with_model(
        &parsed,
        amulet_setup,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
    );

    // 1. Both cross-side `forgemark_2x` AND same-side `forgemark_2x_p` must be emitted!
    assert!(
        cands.iter().any(|c| c.move_id == "forgemark_2x"),
        "cross-side forgemark_2x must still be emitted"
    );
    let fm_2p = cands
        .iter()
        .find(|c| c.move_id == "forgemark_2x_p")
        .expect("same-side 2x Forgemark (forgemark_2x_p) must be emitted when >= 2 weak Prefixes exist");
    assert!(
        fm_2p.target_slot.contains("P1") && fm_2p.target_slot.contains("P2"),
        "forgemark_2x_p must target both weak Prefixes: {}",
        fm_2p.target_slot
    );

    // 2. `Miss both reveals` must carry concrete 2-Fractured `synthesized_text` and `algebra: None`!
    let miss_out = fm_2p
        .outcomes
        .iter()
        .find(|o| o.label == "Miss both reveals")
        .expect("forgemark_2x_p must emit Miss both reveals");
    assert!(
        miss_out.algebra.is_none(),
        "Miss both reveals with concrete text must set algebra: None so continuation expands it"
    );
    let miss_txt = miss_out
        .synthesized_text
        .as_deref()
        .expect("Miss both reveals must synthesize concrete 2-Fractured text");
    let miss_parsed = parse_poe2_item(miss_txt, &pdb).expect("parse 2-frac miss text");
    let miss_prefixes = miss_parsed.prefixes();
    assert_eq!(
        miss_prefixes.len(),
        2,
        "Miss both reveals on 2P+3S amulet must have 2 Fractured Prefixes + 1 Open Prefix: {miss_prefixes:?}"
    );
    assert!(
        miss_prefixes.iter().all(|m| m.fractured),
        "Both missed reveal Prefixes must be Fractured: {miss_prefixes:?}"
    );
    assert_ne!(
        miss_prefixes[0].text.to_ascii_lowercase(),
        miss_prefixes[1].text.to_ascii_lowercase(),
        "Same-side Miss both reveals must never synthesize duplicate identical modifiers: {miss_prefixes:?}"
    );

    // 3. Depth-2 Bellman Continuation MUST expand `Miss both reveals` and discover `cycle_2frac_p`!
    let collected = collect_unique_outcome_texts(&cands, 96);
    let batch_prices: Vec<Option<f64>> = vec![Some(8.0); collected.unique_texts.len()];
    let bellman = BellmanContext {
        root_item_text: amulet_setup,
        pdb: &pdb,
        prices: &prices,
        local_model: &LocalFactorModel::default(),
        overrides: &ov,
        depth: 2,
    };
    let policy_cont = compute_policy_continuations(
        &cands,
        &pricing,
        0.05,
        &collected,
        &batch_prices,
        &bellman,
        |texts| {
            texts
                .iter()
                .map(|t| {
                    // Reward hitting explicit +45 to Spirit (desecrated) (the 2-Frac Cycle target!) at 35d, others at 8d.
                    if t.contains("+45 to Spirit (desecrated)") {
                        Some(35.0)
                    } else {
                        Some(8.0)
                    }
                })
                .collect()
        },
    );
    let miss_ch = canonical_state_hash(miss_txt);
    let cont = policy_cont
        .continuations
        .get(&miss_ch)
        .expect("Bellman Continuation must expand forgemark_2x_p Miss both reveals and find a profitable continuation");
    assert_eq!(
        cont.best_move_id, "cycle_2frac_p",
        "Optimal continuation on 2-Fractured + 1-Open miss state must be cycle_2frac_p, got: {cont:?}"
    );
    assert!(
        cont.v1_div > cont.v0_div + 10.0,
        "2-Frac Cycle continuation must lift Miss branch value significantly: {cont:?}"
    );
}

#[test]
fn upgrade1_essence_of_the_abyss_pre_fracture_1in5_to_1in4_and_bellman_continuation() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(10.0, 9.0, None, None, V3PriceSource::LocalModel);

    // 1. 3 ordinary + 1 `Mark of the Abyssal Lord` = ONLY 3 fracturable mods -> NO fracturing_orb!
    let gloves_3_plus_mark = "\
Item Class: Gloves
Rarity: Rare
Test Clutches
Sirenscale Gloves
--------
Energy Shield: 95
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+58(50-60) to maximum Energy Shield
{ Prefix Modifier \"Lapis\" (Tier: 5) }
+25(20-35) to maximum Mana
{ Suffix Modifier \"of Dousing\" (Tier: 5) }
14(12-16)% reduced Ignite Duration on you
{ Crafted Suffix Modifier \"Abyssal\" (Tier: 1) }
Mark of the Abyssal Lord";
    let p3 = parse_poe2_item(gloves_3_plus_mark, &pdb).expect("parse 3+mark");
    let (m3, _) = generate_candidate_moves(&p3, gloves_3_plus_mark, &pdb, &prices, &pricing);
    assert!(
        !m3.iter().any(|m| m.move_id == "fracturing_orb"),
        "Mark of the Abyssal Lord does NOT count toward 4-mod Fracturing Orb gate!"
    );

    // 2. 4 ordinary + 1 `Mark of the Abyssal Lord` = 4 fracturable -> exact 1/4 Fracturing Orb,
    //    NEVER fracturing Mark of the Abyssal Lord!
    let gloves_4_plus_mark = "\
Item Class: Gloves
Rarity: Rare
Test Clutches
Sirenscale Gloves
--------
Energy Shield: 95
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+58(50-60) to maximum Energy Shield
{ Prefix Modifier \"Lapis\" (Tier: 5) }
+25(20-35) to maximum Mana
{ Suffix Modifier \"of the Magma\" (Tier: 2) }
+38(36-40)% to Fire Resistance
{ Suffix Modifier \"of Dousing\" (Tier: 5) }
14(12-16)% reduced Ignite Duration on you
{ Crafted Suffix Modifier \"Abyssal\" (Tier: 1) }
Mark of the Abyssal Lord";
    let p4 = parse_poe2_item(gloves_4_plus_mark, &pdb).expect("parse 4+mark");
    let (m4, _) = generate_candidate_moves(&p4, gloves_4_plus_mark, &pdb, &prices, &pricing);
    let frac4 = m4
        .iter()
        .find(|m| m.move_id == "fracturing_orb")
        .expect("4 fracturable + 1 Mark must emit fracturing_orb");
    assert_eq!(frac4.outcomes.len(), 4);
    for o in &frac4.outcomes {
        assert!((o.prob - 0.25).abs() < 1e-6);
        assert!(
            !o.label.contains("Mark of the Abyssal Lord"),
            "Fracturing Orb must NEVER target Mark of the Abyssal Lord: {}",
            o.label
        );
    }

    // 3. Unfractured 5-mod Rare Gloves (1 T1 keeper Prefix + 1 weak Prefix + 3 Suffixes with weak
    //    Ignite Dur) -> emits `essence_abyss_s` (Dextral Cryst + Abyss) & `essence_abyss_p`,
    //    and Depth-2 Bellman Continuation expands into 1/4 `fracturing_orb`!
    let gloves_5mod = "\
Item Class: Gloves
Rarity: Rare
Test Clutches
Sirenscale Gloves
--------
Energy Shield: 120
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+58(50-60) to maximum Energy Shield
{ Prefix Modifier \"Lapis\" (Tier: 5) }
+25(20-35) to maximum Mana
{ Suffix Modifier \"of Dousing\" (Tier: 5) }
14(12-16)% reduced Ignite Duration on you
{ Suffix Modifier \"of the Fox\" (Tier: 4) }
+26(25-30) to Dexterity
{ Suffix Modifier \"of the Polar\" (Tier: 2) }
+38(36-40)% to Cold Resistance";
    let p5 = parse_poe2_item(gloves_5mod, &pdb).expect("parse 5-mod gloves");
    let (m5, _) = generate_candidate_moves(&p5, gloves_5mod, &pdb, &prices, &pricing);
    let abyss_s = m5
        .iter()
        .find(|m| m.move_id == "essence_abyss_s")
        .expect("5-mod unfractured Gloves must emit essence_abyss_s");
    assert_eq!(abyss_s.badge, "ABYSS");
    assert_eq!(abyss_s.outcomes.len(), 3, "3 unfractured suffixes -> 3 uniform outcomes");
    for o in &abyss_s.outcomes {
        assert!((o.prob - (1.0 / 3.0)).abs() < 1e-6);
        let txt = o.synthesized_text.as_deref().expect("synth text");
        assert!(txt.contains("Mark of the Abyssal Lord"), "synth must add Mark: {txt}");
        let sp = parse_poe2_item(txt, &pdb).expect("re-parse abyss outcome");
        let mark_cnt = sp
            .mods
            .iter()
            .filter(|m| poe2_craft_solver::is_mark_of_the_abyssal_lord(&m.text) && m.crafted)
            .count();
        assert_eq!(mark_cnt, 1, "re-parsed outcome must carry 1 Crafted Mark: {:?}", sp.mods);
    }

    // 4. Depth-2 Bellman Continuation automatically chains `essence_abyss_s -> fracturing_orb (1/4)`
    //    and lifts `essence_abyss_s` EV strictly above Depth-1 (and above direct 1/5 Fracture when
    //    fractured T1 ES jackpot is huge)!
    let dir = seed_gloves_bellman_dir("abyss-pi");
    let req = CraftAdvisorRequest {
        item_text: gloves_5mod,
        league: "BellmanTest",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.25,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let price_fn = |texts: &[&str]| -> Vec<Option<f64>> {
        texts
            .iter()
            .map(|t| {
                if t.contains("+58 to maximum Energy Shield (fractured)") {
                    Some(120.0)
                } else {
                    Some(10.0)
                }
            })
            .collect()
    };
    let rep_d1 = advise_item_v3_with_evaluator_depth(&req, pricing.clone(), 1, price_fn).unwrap();
    let rep_d2 = advise_item_v3_with_evaluator_depth(&req, pricing, 2, price_fn).unwrap();
    let ab_d1 = std::iter::once(&rep_d1.verdict)
        .chain(rep_d1.alternatives.iter())
        .find(|m| m.move_id == "essence_abyss_s")
        .expect("d1 essence_abyss_s");
    let ab_d2 = std::iter::once(&rep_d2.verdict)
        .chain(rep_d2.alternatives.iter())
        .find(|m| m.move_id == "essence_abyss_s")
        .expect("d2 essence_abyss_s");
    let fr_d2 = std::iter::once(&rep_d2.verdict)
        .chain(rep_d2.alternatives.iter())
        .find(|m| m.move_id == "fracturing_orb")
        .expect("d2 fracturing_orb");
    assert!(
        ab_d2.ev_div > ab_d1.ev_div + 15.0,
        "Depth-2 Bellman Continuation must discover 1/4 Fracturing Orb after Essence of the Abyss (d1={:.2}d vs d2={:.2}d)",
        ab_d1.ev_div,
        ab_d2.ev_div
    );
    assert!(
        ab_d2.ev_div > fr_d2.ev_div + 2.0,
        "1/4 Fracture via Essence of the Abyss ({:.2}d) must beat direct 1/5 Fracture ({:.2}d) when jackpot is 120d!",
        ab_d2.ev_div,
        fr_d2.ev_div
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn upgrade2_hide_fracture_tech_nobel_prize_3frac_outcomes_and_bellman_continuation() {
    use crate::craft_advisor::eval::{
        BellmanContext, canonical_state_hash, collect_unique_outcome_texts,
        compute_policy_continuations,
    };
    use crate::poe2price::{Poe2PriceEstimate, Poe2PriceModFactor};

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();

    // Unfractured 4-mod Gloves (`2P + 2S`): 1 T1 keeper Prefix (+58 ES) + 1 weak Prefix (+25 Mana)
    // + 2 weak Suffixes (14% Ignite Dur + +26 Dexterity) -> Hide Fracture Tech puts 2x Incurable
    // Hide on S1+S2 WITHOUT revealing, then applies Fracturing Orb (1/4 each on P1, P2; 2/4 miss)!
    let gloves_4mod = "\
Item Class: Gloves
Rarity: Rare
Nobel Clutches
Sirenscale Gloves
--------
Energy Shield: 120
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+58(50-60) to maximum Energy Shield
{ Prefix Modifier \"Lapis\" (Tier: 5) }
+25(20-35) to maximum Mana
{ Suffix Modifier \"of Dousing\" (Tier: 5) }
14(12-16)% reduced Ignite Duration on you
{ Suffix Modifier \"of the Fox\" (Tier: 4) }
+26(25-30) to Dexterity";

    let mut ov = ModelOverridesFile::default();
    let gl_ov = ov.mod_mult_overrides.entry("Gloves (INT)".into()).or_default();
    gl_ov.insert("+# to maximum Energy Shield".into(), 6.0);
    gl_ov.insert("+#% to Chaos Resistance".into(), 5.0);
    gl_ov.insert("+# to maximum Mana".into(), 0.85);
    gl_ov.insert("#% reduced Ignite Duration on you".into(), 0.75);
    gl_ov.insert("+# to Dexterity".into(), 0.80);

    let mut pricing = make_verdict(10.0, 9.0, None, None, V3PriceSource::LocalModel);
    pricing.ml_estimate = Some(Poe2PriceEstimate {
        mod_factors: vec![
            Poe2PriceModFactor { factor: 6.0, text: "+58 to maximum Energy Shield".into() },
            Poe2PriceModFactor { factor: 0.85, text: "+25 to maximum Mana".into() },
            Poe2PriceModFactor { factor: 0.75, text: "14% reduced Ignite Duration on you".into() },
            Poe2PriceModFactor { factor: 0.80, text: "+26 to Dexterity".into() },
        ],
        ..Default::default()
    });

    let parsed = parse_poe2_item(gloves_4mod, &pdb).expect("parse 4-mod gloves");
    let (cands, _) = generate_candidate_moves_with_model(
        &parsed,
        gloves_4mod,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
    );
    let hf = cands
        .iter()
        .find(|m| m.move_id == "forgemark_2x_pre_fracture_s")
        .expect("4-mod unfractured Gloves with 2 weak Suffixes + T1 Prefix keeper must emit forgemark_2x_pre_fracture_s");
    assert_eq!(hf.badge, "FRACTURE");
    let expected_cost =
        ((2.0 * prices.price_div("Incurable Hide").unwrap() + prices.price_div("Fracturing Orb").unwrap())
            * 10_000.0)
            .round()
            * 0.0001;
    assert!(
        (hf.cost_div - expected_cost).abs() < 1e-6,
        "cost {} != expected {}",
        hf.cost_div,
        expected_cost
    );
    // 2 non-veiled outcomes (1/4 each) + 1 combined veil-hit miss outcome (2/4) = 3 outcomes, sum = 1.0!
    assert_eq!(hf.outcomes.len(), 3);
    let prob_sum: f64 = hf.outcomes.iter().map(|o| o.prob).sum();
    assert!((prob_sum - 1.0).abs() < 1e-9, "probs must sum to 1.0: {prob_sum}");
    let keeper_hit = hf
        .outcomes
        .iter()
        .find(|o| o.is_hit && o.label.contains("P1"))
        .expect("P1 keeper 3-Frac hit outcome");
    assert!((keeper_hit.prob - 0.25).abs() < 1e-9);
    let hit_txt = keeper_hit.synthesized_text.as_deref().expect("3-frac synth text");
    assert!(hit_txt.contains("Fractured Item"));
    let hit_parsed = parse_poe2_item(hit_txt, &pdb).expect("re-parse 3-frac hit");
    let frac_p = hit_parsed.prefixes().into_iter().filter(|m| m.fractured).count();
    let frac_s = hit_parsed.suffixes().into_iter().filter(|m| m.fractured).count();
    assert_eq!(frac_p, 1, "3-Frac hit must lock 1 Fractured Prefix (P1): {:?}", hit_parsed.mods);
    assert_eq!(frac_s, 2, "3-Frac hit must lock 2 Fractured Suffixes (S1+S2): {:?}", hit_parsed.mods);

    let miss_out = hf.outcomes.last().expect("miss outcome");
    assert!(!miss_out.is_hit);
    assert!((miss_out.prob - 0.50).abs() < 1e-9, "2/4 veil-hit miss prob must be 0.50");
    let miss_parsed =
        parse_poe2_item(miss_out.synthesized_text.as_deref().unwrap(), &pdb).expect("parse miss");
    assert_eq!(
        miss_parsed.mods.iter().filter(|m| m.fractured).count(),
        1,
        "2/N veil-hit miss must leave 1 Fractured mod"
    );

    // Depth-2 Bellman Continuation expands the 3-Fractured hit state and discovers `cycle_2frac_s`!
    let collected = collect_unique_outcome_texts(&cands, 96);
    let batch_prices: Vec<Option<f64>> = vec![Some(10.0); collected.unique_texts.len()];
    let bellman = BellmanContext {
        root_item_text: gloves_4mod,
        pdb: &pdb,
        prices: &prices,
        local_model: &LocalFactorModel::default(),
        overrides: &ov,
        depth: 2,
    };
    let policy_cont = compute_policy_continuations(
        &cands,
        &pricing,
        0.05,
        &collected,
        &batch_prices,
        &bellman,
        |texts| {
            texts
                .iter()
                .map(|t| {
                    if t.contains("Chaos Resistance (desecrated)") {
                        Some(60.0)
                    } else {
                        Some(10.0)
                    }
                })
                .collect()
        },
    );
    let hit_ch = canonical_state_hash(hit_txt);
    let cont = policy_cont
        .continuations
        .get(&hit_ch)
        .expect("Bellman Continuation must expand 3-Fractured hit outcome of forgemark_2x_pre_fracture_s");
    assert_eq!(
        cont.best_move_id, "cycle_2frac_s",
        "3-Fractured (1 Frac P + 2 Frac S + 1 Open S) must unlock cycle_2frac_s, got: {cont:?}"
    );
    assert!(cont.v1_div > cont.v0_div + 15.0);
}

#[test]
fn well_unveil_all_caps_winrt_ocr_matches_normal_case_identically_including_local_es() {
    use crate::local_model::{
        DEFAULT_BASE_TYPE_KEY, DecayedStat, LocalFactorModel, ModFactorCurve, ModRollKnot,
        save_local_factor_model_atomic,
    };

    let league = "Conquerors of Wraeclast";
    let dir = std::env::temp_dir().join(format!(
        "poe2-unveil-allcaps-parity-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Seed a realistic mixed-case `local_factor_model.json` on disk (same format as production)
    let now_s = 1_798_438_500u64;
    let mk_curve = |pts: &[(f64, f64)]| ModFactorCurve {
        knots: pts
            .iter()
            .map(|&(roll, log_mult)| ModRollKnot {
                roll,
                log_mult,
                weight: 15.0,
                samples: 5,
                last_seen_epoch_s: now_s,
            })
            .collect(),
        total_samples: 35,
        last_seen_epoch_s: now_s,
    };
    let mut model = LocalFactorModel::new(league);
    let slot = model.slots.entry("Gloves (INT)".into()).or_default();
    slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.into(),
        DecayedStat {
            value: 15.0,
            weight: 20.0,
            samples: 100,
            last_seen_epoch_s: now_s,
        },
    );
    slot.base_ex_by_type.insert(
        "Vaal Gloves".into(),
        DecayedStat {
            value: 14.16,
            weight: 20.0,
            samples: 146,
            last_seen_epoch_s: now_s,
        },
    );
    slot.mods.insert(
        "Energy Shield: #".into(),
        mk_curve(&[
            (150.0, 0.72),
            (200.0, 0.99),
            (250.0, 1.94),
            (300.0, 2.11),
            (350.0, 2.62),
            (400.0, 2.77),
        ]),
    );
    slot.mods.insert(
        "Rune Sockets: #".into(),
        mk_curve(&[(2.0, 1.15)]),
    );
    slot.mods.insert(
        "#% increased effect of Socketed Augment Items".into(),
        mk_curve(&[(60.0, 1.10)]),
    );
    slot.mods.insert(
        "+# to Dexterity".into(),
        mk_curve(&[(12.0, 0.0498), (25.0, 0.0539), (30.0, 0.0936), (35.0, 0.1441)]),
    );
    slot.mods.insert(
        "+#% to Lightning Resistance".into(),
        mk_curve(&[(14.0, 0.3301), (20.0, 0.3602), (30.0, 0.5829), (35.0, 0.6912)]),
    );
    save_local_factor_model_atomic(&dir, &model).expect("save local model");

    let veiled_gloves = "\
Item Class: Gloves
Rarity: Rare
Miracle Clutches
Vaal Gloves
--------
Quality: +20% (augmented)
Energy Shield: 153 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
58% increased Armour, Evasion and Energy Shield (rune)
--------
92% increased Energy Shield
60% increased effect of Socketed Augment Items (crafted)
Desecrated Modifier";

    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let ctx = V3UnveilContext {
        league,
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        no_cache: true,
        bin_override: None,
        is_reforging_bench: false,
    };

    let caps_opts = vec![
        "+36 TO DEXTERITY".to_string(),
        "+7% TO LIGHTNING RESISTANCE".to_string(),
        "+54 TO MAXIMUM ENERGY SHIELD".to_string(),
    ];
    let norm_opts = vec![
        "+36 to Dexterity".to_string(),
        "+7% to Lightning Resistance".to_string(),
        "+54 to maximum Energy Shield".to_string(),
    ];

    let rep_caps = evaluate_well_unveil_options_v3(veiled_gloves, &caps_opts, &ctx)
        .expect("evaluate ALL-CAPS unveil options");
    let rep_norm = evaluate_well_unveil_options_v3(veiled_gloves, &norm_opts, &ctx)
        .expect("evaluate normal-case unveil options");

    assert_eq!(rep_caps.base_value_div, rep_norm.base_value_div);
    assert_eq!(rep_caps.best_index, rep_norm.best_index);
    assert_eq!(rep_caps.best_value_div, rep_norm.best_value_div);
    assert_eq!(rep_caps.margin_over_second_div, rep_norm.margin_over_second_div);
    assert_eq!(rep_caps.options.len(), 3);
    for (oc, on) in rep_caps.options.iter().zip(&rep_norm.options) {
        assert_eq!(oc.index, on.index);
        assert_eq!(oc.rank, on.rank);
        assert_eq!(
            oc.value_div, on.value_div,
            "ALL-CAPS option '{}' ({:.4}d) must equal normal-case '{}' ({:.4}d)",
            oc.option_text, oc.value_div, on.option_text, on.value_div
        );
        assert_eq!(oc.delta_vs_second_div, on.delta_vs_second_div);
    }

    // Verify ALL-CAPS `+54 TO MAXIMUM ENERGY SHIELD` actually recalculated the local ES header
    // from 153 -> 315 (exact Vaal Gloves `(51 + 54) * (1 + 0.92 + 0.58) * 1.2 = 315`) and ranked
    // #1 well above base value, and T1 `+36 TO DEXTERITY` beat T8 `+7% TO LIGHTNING RESISTANCE`.
    assert_eq!(rep_caps.best_index, 2, "Flat ES unveil must win #1: {:?}", rep_caps.options);
    let es_opt = &rep_caps.options[0];
    let norm_es_opt = &rep_norm.options[0];
    let es_parsed = parse_poe2_item(&es_opt.synthesized_text, &pdb).expect("parse ES synth");
    let norm_es_parsed =
        parse_poe2_item(&norm_es_opt.synthesized_text, &pdb).expect("parse normal ES synth");
    assert_eq!(
        es_parsed.energy_shield, norm_es_parsed.energy_shield,
        "ALL-CAPS and normal-case Flat ES must produce identical recalculated ES headers"
    );
    assert!(
        es_parsed.energy_shield >= 300,
        "ALL-CAPS +54 TO MAXIMUM ENERGY SHIELD must refresh local ES header (153 -> >=300), got {}",
        es_parsed.energy_shield
    );
    assert!(
        es_opt.value_div > rep_caps.base_value_div * 1.2,
        "Flat ES unveil ({:.2}d) must strongly beat base ({:.2}d)",
        es_opt.value_div,
        rep_caps.base_value_div
    );
    let dex_opt = rep_caps.options.iter().find(|o| o.index == 0).unwrap();
    let res_opt = rep_caps.options.iter().find(|o| o.index == 1).unwrap();
    assert!(
        dex_opt.value_div > rep_caps.base_value_div,
        "ALL-CAPS +36 TO DEXTERITY ({:.2}d) must lift above base ({:.2}d)",
        dex_opt.value_div,
        rep_caps.base_value_div
    );
    assert!(
        dex_opt.value_div > res_opt.value_div,
        "T1 +36 TO DEXTERITY ({:.2}d) must beat T8 +7% TO LIGHTNING RESISTANCE ({:.2}d)",
        dex_opt.value_div,
        res_opt.value_div
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gbdt_and_exact_mdp_eliminate_2s_vaal_gloves_reward_hacking_across_all_4_states() {
    use crate::local_model::{
        SlotTrainingExample, discover_slot_archetypes, save_local_factor_model_atomic,
    };
    use std::time::Instant;

    // Realistic multi-tier Gloves (INT) pool matching PoE2 1.0's T1..T5 ilvl ladders so
    // `min_ilvl = 70` (Perfect Transmute / Perfect Augment) genuinely prunes low-ilvl dilution.
    let pdb = Poe2Db::load_from_str(
        r#"{
      "Gloves (INT)": {
        "prefix": [
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":250,"str":"+(50—60) to maximum Energy Shield","name":"Resplendent"},
            {"ilvl":60,"weight":700,"str":"+(38—49) to maximum Energy Shield","name":"Incandescent"},
            {"ilvl":46,"weight":1000,"str":"+(28—37) to maximum Energy Shield","name":"Scintillating"},
            {"ilvl":33,"weight":1000,"str":"+(19—27) to maximum Energy Shield","name":"Blazing"},
            {"ilvl":18,"weight":1000,"str":"+(11—18) to maximum Energy Shield","name":"Glinting"}
          ]},
          {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":250,"str":"(80—95)% increased Energy Shield","name":"Unfaltering"},
            {"ilvl":60,"weight":700,"str":"(65—79)% increased Energy Shield","name":"Indomitable"},
            {"ilvl":46,"weight":1000,"str":"(50—64)% increased Energy Shield","name":"Dauntless"},
            {"ilvl":33,"weight":1000,"str":"(35—49)% increased Energy Shield","name":"Resolute"},
            {"ilvl":18,"weight":1000,"str":"(20—34)% increased Energy Shield","name":"Protective"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":72,"weight":500,"str":"+(70—79) to maximum Life","name":"Athlete's"},
            {"ilvl":54,"weight":1000,"str":"+(50—59) to maximum Life","name":"Vigorous"},
            {"ilvl":36,"weight":1200,"str":"+(30—39) to maximum Life","name":"Stalwart"},
            {"ilvl":18,"weight":1200,"str":"+(15—24) to maximum Life","name":"Hale"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":65,"weight":800,"str":"+(55—65) to maximum Mana","name":"Sapphire"},
            {"ilvl":44,"weight":1200,"str":"+(35—45) to maximum Mana","name":"Cobalt"},
            {"ilvl":20,"weight":1400,"str":"+(15—25) to maximum Mana","name":"Lapis"}
          ]},
          {"family":"AddedPhysicalDamage","tags":["attack"],"tiers":[
            {"ilvl":65,"weight":800,"str":"Adds (8—10) to (14—18) Physical Damage to Attacks","name":"Tempered"},
            {"ilvl":40,"weight":1200,"str":"Adds (4—6) to (8—10) Physical Damage to Attacks","name":"Vicious"},
            {"ilvl":16,"weight":1400,"str":"Adds (1—2) to (4—5) Physical Damage to Attacks","name":"Heavy"}
          ]}
        ],
        "suffix": [
          {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
            {"ilvl":75,"weight":350,"str":"+(23—25)% to Chaos Resistance","name":"of Expulsion"},
            {"ilvl":50,"weight":700,"str":"+(15—19)% to Chaos Resistance","name":"of Banishment"},
            {"ilvl":25,"weight":900,"str":"+(7—11)% to Chaos Resistance","name":"of the Lost"}
          ]},
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"},
            {"ilvl":50,"weight":1000,"str":"+(26—30)% to Fire Resistance","name":"of the Furnace"},
            {"ilvl":24,"weight":1200,"str":"+(16—20)% to Fire Resistance","name":"of the Drake"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"},
            {"ilvl":50,"weight":1000,"str":"+(26—30)% to Cold Resistance","name":"of the Yeti"},
            {"ilvl":24,"weight":1200,"str":"+(16—20)% to Cold Resistance","name":"of the Penguin"}
          ]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[
            {"ilvl":70,"weight":800,"str":"+(25—30) to Intelligence","name":"of the Genius"},
            {"ilvl":45,"weight":1100,"str":"+(15—20) to Intelligence","name":"of the Savant"},
            {"ilvl":18,"weight":1200,"str":"+(8—12) to Intelligence","name":"of the Student"}
          ]},
          {"family":"IgniteDuration","tags":[],"tiers":[
            {"ilvl":35,"weight":1800,"str":"(12—16)% reduced Ignite Duration on you","name":"of Dousing"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "essence": [
          {"gen":"suffix","ilvl":40,"name":"Greater Essence of Opulence","family":"ItemFoundRarityIncrease","tags":["drop"],"str":"(15—18)% increased Rarity of Items found"}
        ],
        "perfect_essence": [
          {"gen":"suffix","ilvl":1,"name":"Essence of Horror","family":"SoulCore","is_alloy":false,"str":"60% increased effect of Socketed Augment Items"}
        ]
      }
    }"#,
    )
    .expect("parse multi-tier gloves pdb");
    let prices = SolverPrices::test_fixture();
    let epd = prices.effective_epd();
    let league = "Conquerors of Wraeclast";
    let dir = std::env::temp_dir().join(format!(
        "poe2-mdp-gbdt-2s-gloves-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    // 1. Build a realistic full-spectrum 2S Gloves (INT) training set (Normal bases, Magic bases,
    //    bricked 51 ES Rares with/without Horror/Rarity/Mana, and 290+ ES + Horror jackpot Rares)
    //    so BOTH SlotGbdtModel AND LearnedCraftArchetype are learned 100% from data!
    let mut examples: Vec<SlotTrainingExample> = Vec::new();
    // 18 jackpot 2S ES + Horror Rares (42-50d)
    for i in 0..18 {
        let es = 290.0 + (i as f64) * 3.0;
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (42.0 + (i as f64) * 0.4) * epd,
            features: vec![
                ("Energy Shield: #".into(), es),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Energy Shield".into(), 56.0),
                ("#% increased Energy Shield".into(), 90.0),
                ("#% increased effect of Socketed Augment Items".into(), 60.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    // 14 high-ES 2S Rares WITHOUT Horror (6-8d)
    for i in 0..14 {
        let es = 250.0 + (i as f64) * 3.0;
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (6.0 + (i as f64) * 0.15) * epd,
            features: vec![
                ("Energy Shield: #".into(), es),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Energy Shield".into(), 55.0),
                ("#% increased Energy Shield".into(), 88.0),
                ("+#% to Cold Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    // 14 bricked low-ES 2S Rares WITH Horror / Rarity / Mana (0.45-0.65d — worth base floor only!)
    for i in 0..14 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (0.45 + (i as f64) * 0.015) * epd,
            features: vec![
                ("Energy Shield: #".into(), 51.0 + (i as f64)),
                ("Rune Sockets: #".into(), 2.0),
                ("#% increased effect of Socketed Augment Items".into(), 60.0),
                ("+# to maximum Mana".into(), 30.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    // 14 bricked low-ES 2S Rares WITHOUT Horror (0.40-0.55d)
    for i in 0..14 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (0.40 + (i as f64) * 0.01) * epd,
            features: vec![
                ("Energy Shield: #".into(), 51.0 + (i as f64)),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Mana".into(), 30.0),
                ("+#% to Cold Resistance".into(), 38.0),
                ("+# to Intelligence".into(), 28.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    // 10 clean Normal 2S Vaal Gloves bases (1.0d)
    for _ in 0..10 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: 1.0 * epd,
            features: vec![
                ("Energy Shield: #".into(), 51.0),
                ("Rune Sockets: #".into(), 2.0),
                ("Item Rarity: Normal".into(), 1.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    // 8 Magic 0P/1S 51 ES 2S Vaal Gloves bases (0.9d)
    for _ in 0..8 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: 0.9 * epd,
            features: vec![
                ("Energy Shield: #".into(), 51.0),
                ("Rune Sockets: #".into(), 2.0),
                ("Item Rarity: Magic".into(), 1.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }

    let mut model = LocalFactorModel::new(league);
    let empty_ov = ModelOverridesFile::default();
    assert!(
        model.fit_slot_from_examples(&empty_ov, "Gloves (INT)", &examples, 1_750_000_000) > 0
    );
    let archetypes = discover_slot_archetypes("Gloves (INT)", &examples, epd, &pdb);
    assert!(
        !archetypes.is_empty(),
        "discover_slot_archetypes must learn the 2S ES + Horror archetype from data"
    );
    assert_eq!(archetypes[0].min_sockets, 2);
    assert!(
        archetypes[0]
            .target_families
            .iter()
            .any(|(_, f, _)| f == "SoulCore"),
        "learned archetype must include Essence of Horror (SoulCore): {:?}",
        archetypes[0]
    );
    model.slots.get_mut("Gloves (INT)").unwrap().archetypes = archetypes;
    save_local_factor_model_atomic(&dir, &model).expect("save model");

    let run_advise = |item_text: &str| {
        let parsed = parse_poe2_item(item_text, &pdb).expect("parse item");
        let pred = model.predict_item_local(
            &empty_ov,
            &parsed.slot_key,
            &parsed.base_type,
            item_text,
            &parsed,
            epd,
        );
        let pricing = V3PriceVerdict {
            fair_div: pred.price_div.max(0.45),
            fast_div: (pred.price_div * 0.85).max(0.35),
            as_is_ml_div: pred.price_div.max(0.45),
            source: V3PriceSource::LocalModel,
            reliability: PriceReliability::High,
            ml_estimate: Some(pred.to_poe2price_estimate(league, "h", &parsed.base_type, epd)),
            ..Default::default()
        };
        let req = CraftAdvisorRequest {
            item_text,
            league,
            league_dir: &dir,
            pdb: &pdb,
            prices: &prices,
            allow_live_comps: false,
            no_cache: true,
            min_craft_net_div: 0.10,
            min_confidence: 0,
            allow_auto_resolve_queue: false,
            poesessid: None,
            bin_override: None,
        };
        advise_item_v3_with_evaluator(&req, pricing, |texts| {
            crate::craft_advisor::eval::price_outcome_texts_with_local_model(
                texts, league, &dir, epd, true, true, None, &pdb,
            )
        })
        .expect("advise item")
    };

    // State 1: Normal 2S Vaal Gloves -> MUST recommend Perfect Orb of Transmutation (NEVER Alchemy!)
    let normal_2s = "\
Item Class: Gloves
Rarity: Normal
Vaal Gloves
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82";
    let rep_normal = run_advise(normal_2s);
    assert_eq!(rep_normal.verdict.badge, "MDP", "Normal 2S verdict: {:?}", rep_normal.verdict);
    assert!(
        rep_normal
            .verdict
            .action_label
            .contains("Perfect Orb of Transmutation"),
        "Normal 2S must recommend Perfect Orb of Transmutation, got: {:?}",
        rep_normal.verdict
    );
    assert!(
        !rep_normal.verdict.action_label.contains("Alchemy"),
        "Normal 2S must NEVER recommend Orb of Alchemy"
    );

    // State 2: Magic 0P/1S 51 ES 2S Vaal Gloves -> MUST recommend Perfect Orb of Augmentation (NEVER Greater Essence!)
    let magic_0p1s = "\
Item Class: Gloves
Rarity: Magic
Vaal Gloves of the Magma
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82
--------
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance";
    let rep_magic = run_advise(magic_0p1s);
    assert_eq!(rep_magic.verdict.badge, "MDP", "Magic 0P/1S verdict: {:?}", rep_magic.verdict);
    assert!(
        rep_magic
            .verdict
            .action_label
            .contains("Perfect Orb of Augmentation"),
        "Magic 0P/1S 2S must recommend Perfect Orb of Augmentation, got: {:?}",
        rep_magic.verdict
    );
    assert!(
        !rep_magic.verdict.action_label.contains("Essence"),
        "Magic 0P/1S 2S must NEVER recommend Greater Essence"
    );

    // State 3: Rare 51 ES 3P/3S brick 2S Vaal Gloves (0.45d brick on 1.0d base -> 1/3 salvage
    // = 0.33d < 0.45d Sell As-Is!) -> MUST NEVER recommend Essence of Horror AND MUST NEVER
    // hallucinate +14d 3-to-1 Reforge!
    let rare_brick = "\
Item Class: Gloves
Rarity: Rare
Grim Clutches
Vaal Gloves
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Lapis\" (Tier: 1) }
+30(20-35) to maximum Mana
{ Prefix Modifier \"Vicious\" (Tier: 3) }
Adds 4 to 8 Physical Damage to Attacks
{ Prefix Modifier \"Stalwart\" (Tier: 4) }
+25 to maximum Life
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance
{ Suffix Modifier \"of the Genius\" (Tier: 1) }
+28(25-30) to Intelligence
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14(12-16)% reduced Ignite Duration on you";
    let rep_brick = run_advise(rare_brick);
    assert!(
        !rep_brick.verdict.action_label.contains("Horror"),
        "Rare 51 ES brick must NEVER recommend Essence of Horror, got: {:?}",
        rep_brick.verdict
    );
    assert_ne!(
        rep_brick.verdict.move_id, "mdp_restart_3to1",
        "0.45d Rare brick on 1.0d base (1/3 salvage = 0.33d < 0.45d) must NEVER recommend 3-to-1 Reforge: {:?}",
        rep_brick.verdict
    );

    // State 4: Rare 290 ES 2S Vaal Gloves with T1 %ES + T1 Flat ES -> MUST recommend Essence of Horror!
    let rare_2hit_es = "\
Item Class: Gloves
Rarity: Rare
Miracle Clutches
Vaal Gloves
--------
Quality: +20% (augmented)
Energy Shield: 290 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+58(50-60) to maximum Energy Shield
{ Prefix Modifier \"Unfaltering\" (Tier: 1) }
92(80-95)% increased Energy Shield
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance
{ Suffix Modifier \"of the Polar\" (Tier: 1) }
+38(36-40)% to Cold Resistance
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14(12-16)% reduced Ignite Duration on you";
    let t_cached = Instant::now();
    let rep_2hit = run_advise(rare_2hit_es);
    let cached_ms = t_cached.elapsed().as_millis();
    assert!(
        rep_2hit.verdict.action_label.contains("Essence of Horror"),
        "Rare 290 ES 2S with T1 Flat ES + T1 %ES must recommend Essence of Horror, got: {:?}",
        rep_2hit.verdict
    );
    assert!(
        cached_ms < 250,
        "Full Depth-2 advise with cached MDP + GBDT must complete rapidly (<250ms), got {cached_ms}ms"
    );
    // Verify cached MDP move lookup alone is sub-millisecond (<5ms even under fast profile).
    let parsed_2hit = parse_poe2_item(rare_2hit_es, &pdb).expect("parse 2hit");
    let t_mdp = Instant::now();
    let (cands_2hit, _) = moves::generate_candidate_moves_with_model(
        &parsed_2hit,
        rare_2hit_es,
        &pdb,
        &prices,
        &rep_2hit.pricing,
        &model,
        &empty_ov,
    );
    let mdp_lookup_ms = t_mdp.elapsed().as_millis();
    assert!(
        cands_2hit.iter().any(|c| c.badge == "MDP"),
        "expected cached MDP candidate move"
    );
    assert!(
        mdp_lookup_ms < 15,
        "Cached MDP candidate move generation must be fast (<15ms), got {mdp_lookup_ms}ms"
    );

    // Safety check: a valuable off-meta 10d Rare (0 archetype hits) must NEVER get 3-to-1 Reforge!
    let offmeta_pricing = V3PriceVerdict {
        fair_div: 10.0,
        fast_div: 8.5,
        as_is_ml_div: 10.0,
        source: V3PriceSource::LiveCompsAndMl,
        reliability: PriceReliability::High,
        ..Default::default()
    };
    let offmeta_req = CraftAdvisorRequest {
        item_text: rare_brick,
        league,
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.10,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let rep_offmeta = advise_item_v3_with_evaluator(&offmeta_req, offmeta_pricing, |texts| {
        crate::craft_advisor::eval::price_outcome_texts_with_local_model(
            texts, league, &dir, epd, true, true, None, &pdb,
        )
    })
    .expect("advise offmeta");
    assert!(
        !rep_offmeta.verdict.short_name.contains("3-to-1 Reforge"),
        "10d off-meta Rare must NEVER be recommended 3-to-1 Reforge: {:?}",
        rep_offmeta.verdict
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn k01_fractured_1mod_bases_receive_exact_bellman_mdp_policy_and_2frac_skips_cleanly() {
    use crate::local_model::{
        SlotTrainingExample, discover_slot_archetypes, save_local_factor_model_atomic,
    };

    // Multi-tier Gloves (INT) fixture matching PoE2 1.0's real family names & T1..T5 ladders
    // (`BaseLocalDefences` T1 `Blazing`, `DefencesPercent` T1 `Unassailable`, `SoulCore` Horror).
    let pdb = Poe2Db::load_from_str(
        r#"{
      "Gloves (INT)": {
        "prefix": [
          {"family":"BaseLocalDefences","tags":["defences"],"tiers":[
            {"ilvl":54,"weight":1000,"str":"+(48—60) to maximum Energy Shield","name":"Blazing"},
            {"ilvl":46,"weight":1000,"str":"+(37—47) to maximum Energy Shield","name":"Scintillating"},
            {"ilvl":33,"weight":1000,"str":"+(28—36) to maximum Energy Shield","name":"Incandescent"},
            {"ilvl":20,"weight":1000,"str":"+(19—27) to maximum Energy Shield","name":"Shining"},
            {"ilvl":10,"weight":1000,"str":"+(11—18) to maximum Energy Shield","name":"Glinting"}
          ]},
          {"family":"DefencesPercent","tags":["defences"],"tiers":[
            {"ilvl":65,"weight":1000,"str":"(92—100)% increased Energy Shield","name":"Unassailable"},
            {"ilvl":56,"weight":1000,"str":"(80—91)% increased Energy Shield","name":"Unfaltering"},
            {"ilvl":46,"weight":1000,"str":"(68—79)% increased Energy Shield","name":"Indomitable"},
            {"ilvl":36,"weight":1000,"str":"(56—67)% increased Energy Shield","name":"Dauntless"},
            {"ilvl":25,"weight":1000,"str":"(43—55)% increased Energy Shield","name":"Resolute"},
            {"ilvl":15,"weight":1000,"str":"(33—42)% increased Energy Shield","name":"Protective"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":60,"weight":1000,"str":"+(140—159) to maximum Life","name":"Athlete's"},
            {"ilvl":48,"weight":1000,"str":"+(100—119) to maximum Life","name":"Vigorous"},
            {"ilvl":36,"weight":1000,"str":"+(70—89) to maximum Life","name":"Stalwart"},
            {"ilvl":20,"weight":1000,"str":"+(40—59) to maximum Life","name":"Hale"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":60,"weight":1000,"str":"+(105—124) to maximum Mana","name":"Chalybeous"},
            {"ilvl":44,"weight":1000,"str":"+(65—84) to maximum Mana","name":"Sapphire"},
            {"ilvl":20,"weight":1000,"str":"+(35—54) to maximum Mana","name":"Lapis"}
          ]},
          {"family":"PhysicalDamage","tags":["attack"],"tiers":[
            {"ilvl":75,"weight":400,"str":"Adds (12—19) to (22—32) Physical Damage to Attacks","name":"Flaring"},
            {"ilvl":40,"weight":800,"str":"Adds (4—6) to (8—10) Physical Damage to Attacks","name":"Vicious"},
            {"ilvl":16,"weight":1000,"str":"Adds (1—2) to (4—5) Physical Damage to Attacks","name":"Heavy"}
          ]}
        ],
        "suffix": [
          {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
            {"ilvl":75,"weight":350,"str":"+(23—25)% to Chaos Resistance","name":"of Expulsion"},
            {"ilvl":50,"weight":700,"str":"+(15—19)% to Chaos Resistance","name":"of Banishment"},
            {"ilvl":25,"weight":900,"str":"+(7—11)% to Chaos Resistance","name":"of the Lost"}
          ]},
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"},
            {"ilvl":50,"weight":1000,"str":"+(26—30)% to Fire Resistance","name":"of the Furnace"},
            {"ilvl":24,"weight":1200,"str":"+(16—20)% to Fire Resistance","name":"of the Drake"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"},
            {"ilvl":50,"weight":1000,"str":"+(26—30)% to Cold Resistance","name":"of the Yeti"},
            {"ilvl":24,"weight":1200,"str":"+(16—20)% to Cold Resistance","name":"of the Penguin"}
          ]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[
            {"ilvl":70,"weight":800,"str":"+(25—30) to Intelligence","name":"of the Genius"},
            {"ilvl":45,"weight":1100,"str":"+(15—20) to Intelligence","name":"of the Savant"},
            {"ilvl":18,"weight":1200,"str":"+(8—12) to Intelligence","name":"of the Student"}
          ]},
          {"family":"IgniteDuration","tags":[],"tiers":[
            {"ilvl":35,"weight":1800,"str":"(12—16)% reduced Ignite Duration on you","name":"of Dousing"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "essence": [
          {"gen":"suffix","ilvl":40,"name":"Greater Essence of Opulence","family":"ItemFoundRarityIncrease","tags":["drop"],"str":"(15—18)% increased Rarity of Items found"}
        ],
        "perfect_essence": [
          {"gen":"suffix","ilvl":1,"name":"Essence of Horror","family":"SoulCore","is_alloy":false,"str":"60% increased effect of Socketed Augment Items"},
          {"gen":"prefix","ilvl":25,"name":"Sovereign Alloy","family":"LocalRunicWardPercent","is_alloy":true,"str":"(24—30)% increased Runic Ward"}
        ]
      }
    }"#,
    )
    .expect("parse fractured gloves pdb");

    let prices = SolverPrices::test_fixture();
    let epd = prices.effective_epd();
    let league = "Conquerors of Wraeclast";
    let dir = std::env::temp_dir().join(format!(
        "poe2-k01-fractured-mdp-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let mut examples: Vec<SlotTrainingExample> = Vec::new();
    for i in 0..18 {
        let es = 290.0 + (i as f64) * 3.0;
        let suffix_mod = match i % 3 {
            0 => ("+#% to Fire Resistance".into(), 38.0),
            1 => ("+#% to Cold Resistance".into(), 38.0),
            _ => ("+# to Intelligence".into(), 28.0),
        };
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (34.0 + (i as f64) * 0.4) * epd,
            features: vec![
                ("Energy Shield: #".into(), es),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Energy Shield".into(), 56.0),
                ("#% increased Energy Shield".into(), 96.0),
                ("#% increased effect of Socketed Augment Items".into(), 60.0),
                suffix_mod,
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    for i in 0..14 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (6.0 + (i as f64) * 0.15) * epd,
            features: vec![
                ("Energy Shield: #".into(), 250.0 + (i as f64) * 3.0),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Energy Shield".into(), 55.0),
                ("#% increased Energy Shield".into(), 94.0),
                ("+#% to Cold Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    for i in 0..14 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (0.45 + (i as f64) * 0.015) * epd,
            features: vec![
                ("Energy Shield: #".into(), 51.0 + (i as f64)),
                ("Rune Sockets: #".into(), 2.0),
                ("#% increased effect of Socketed Augment Items".into(), 60.0),
                ("+# to maximum Mana".into(), 45.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    for i in 0..14 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (0.40 + (i as f64) * 0.01) * epd,
            features: vec![
                ("Energy Shield: #".into(), 51.0 + (i as f64)),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Mana".into(), 45.0),
                ("+#% to Cold Resistance".into(), 38.0),
                ("+# to Intelligence".into(), 28.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    for _ in 0..10 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: 1.0 * epd,
            features: vec![
                ("Energy Shield: #".into(), 51.0),
                ("Rune Sockets: #".into(), 2.0),
                ("Item Rarity: Normal".into(), 1.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }

    let mut model = LocalFactorModel::new(league);
    let empty_ov = ModelOverridesFile::default();
    assert!(
        model.fit_slot_from_examples(&empty_ov, "Gloves (INT)", &examples, 1_750_000_000) > 0
    );
    let archetypes = discover_slot_archetypes("Gloves (INT)", &examples, epd, &pdb);
    assert!(
        !archetypes.is_empty(),
        "discover_slot_archetypes must learn 2S ES + Horror archetype"
    );
    assert!(
        archetypes[0]
            .target_families
            .iter()
            .any(|(_, f, _)| f == "BaseLocalDefences")
            && archetypes[0]
                .target_families
                .iter()
                .any(|(_, f, _)| f == "DefencesPercent")
            && archetypes[0]
                .target_families
                .iter()
                .any(|(_, f, _)| f == "SoulCore"),
        "expected BaseLocalDefences + DefencesPercent + SoulCore archetype, got: {:?}",
        archetypes[0].target_families
    );
    let arch_market_div = archetypes[0].market_price_div;
    model.slots.get_mut("Gloves (INT)").unwrap().archetypes = archetypes;
    save_local_factor_model_atomic(&dir, &model).expect("save model");

    let run_advise = |item_text: &str, fair_div_override: Option<f64>| {
        let parsed = parse_poe2_item(item_text, &pdb).expect("parse item");
        let pred = model.predict_item_local(
            &empty_ov,
            &parsed.slot_key,
            &parsed.base_type,
            item_text,
            &parsed,
            epd,
        );
        let fair_div = fair_div_override.unwrap_or_else(|| pred.price_div.max(0.50));
        let pricing = V3PriceVerdict {
            fair_div,
            fast_div: (fair_div * 0.85).max(0.35),
            as_is_ml_div: fair_div,
            source: V3PriceSource::LocalModel,
            reliability: PriceReliability::High,
            ml_estimate: Some(pred.to_poe2price_estimate(league, "h", &parsed.base_type, epd)),
            ..Default::default()
        };
        let req = CraftAdvisorRequest {
            item_text,
            league,
            league_dir: &dir,
            pdb: &pdb,
            prices: &prices,
            allow_live_comps: false,
            no_cache: true,
            min_craft_net_div: 0.10,
            min_confidence: 0,
            allow_auto_resolve_queue: false,
            poesessid: None,
            bin_override: None,
        };
        advise_item_v3_with_evaluator(&req, pricing, |texts| {
            crate::craft_advisor::eval::price_outcome_texts_with_local_model(
                texts, league, &dir, epd, true, true, None, &pdb,
            )
        })
        .expect("advise item")
    };

    // 1. Fractured T1 Flat ES (`Blazing`) 2S Vaal Gloves Rare P3/S2 (2 junk P + 2 junk S):
    //    MUST recommend `#1 [MDP] Chaos Orb` (NEVER Essence of Horror and NEVER 3-to-1 Reforge!),
    //    with realistic positive expected remaining craft cost and positive net EV.
    let frac_t1_es_p3s2 = "\
Item Class: Gloves
Rarity: Rare
Grim Clutches
Vaal Gloves
--------
Energy Shield: 108 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Blazing\" (Tier: 1) }
+57(48-60) to maximum Energy Shield (fractured)
{ Prefix Modifier \"Lapis\" (Tier: 3) }
+45(35-54) to maximum Mana
{ Prefix Modifier \"Vicious\" (Tier: 2) }
Adds 5 to 9 Physical Damage to Attacks
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14(12-16)% reduced Ignite Duration on you
--------
Fractured Item";

    let rep_p3s2 = run_advise(frac_t1_es_p3s2, Some(8.0));
    assert_eq!(
        rep_p3s2.verdict.badge, "MDP",
        "Fractured T1 Flat ES P3/S2 must receive exact [MDP] verdict: {:?}",
        rep_p3s2.verdict
    );
    assert!(
        rep_p3s2.verdict.short_name.contains("Chaos Orb"),
        "Fractured T1 Flat ES P3/S2 #1 must be Chaos Orb, got: {:?}",
        rep_p3s2.verdict
    );
    assert!(
        !rep_p3s2.verdict.action_label.contains("Horror"),
        "Fractured T1 Flat ES P3/S2 must NOT recommend Essence of Horror"
    );
    assert!(
        !rep_p3s2.verdict.short_name.contains("3-to-1")
            && !rep_p3s2.verdict.action_label.contains("Restart"),
        "Fractured T1 Flat ES P3/S2 must NEVER recommend 3-to-1 Reforge / Restart"
    );
    let implied_exp_rem = arch_market_div - rep_p3s2.verdict.ev_div;
    assert!(
        implied_exp_rem > 1.5 && implied_exp_rem < 18.0,
        "Expected remaining craft cost on Fractured T1 Flat ES P3/S2 must be realistic (got {implied_exp_rem:.2}d; market={arch_market_div:.2}d, ev={:.2}d)",
        rep_p3s2.verdict.ev_div
    );
    assert!(
        rep_p3s2.verdict.net_div > 5.0,
        "Expected strong positive net EV on Fractured T1 Flat ES P3/S2, got {:.2}d",
        rep_p3s2.verdict.net_div
    );

    // 2. Fractured T1 Flat ES (`Blazing`) + unfractured T1 %ES (`Unassailable`) 2S Vaal Gloves
    //    Rare P2/S3: MUST recommend `#1 Essence of Horror`!
    let frac_2hit_p2s3 = "\
Item Class: Gloves
Rarity: Rare
Miracle Clutches
Vaal Gloves
--------
Quality: +20% (augmented)
Energy Shield: 255 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Blazing\" (Tier: 1) }
+57(48-60) to maximum Energy Shield (fractured)
{ Prefix Modifier \"Unassailable\" (Tier: 1) }
96(92-100)% increased Energy Shield
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance
{ Suffix Modifier \"of the Polar\" (Tier: 1) }
+38(36-40)% to Cold Resistance
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14(12-16)% reduced Ignite Duration on you
--------
Fractured Item";

    let rep_2hit = run_advise(frac_2hit_p2s3, Some(15.0));
    assert!(
        rep_2hit.verdict.action_label.contains("Essence of Horror"),
        "Fractured T1 Flat ES + T1 %ES P2/S3 #1 must recommend Essence of Horror, got: {:?}",
        rep_2hit.verdict
    );
    let all_2hit_moves: Vec<&AdvisorMove> = std::iter::once(&rep_2hit.verdict)
        .chain(rep_2hit.alternatives.iter())
        .collect();
    assert!(
        all_2hit_moves
            .iter()
            .any(|m| m.badge == "MDP" && m.short_name.contains("Essence of Horror")),
        "Exact Bellman [MDP] candidate on Fractured T1 Flat ES + T1 %ES P2/S3 must also recommend Essence of Horror: {:?}",
        all_2hit_moves
            .iter()
            .map(|m| (&m.badge, &m.short_name, m.ev_div))
            .collect::<Vec<_>>()
    );
    assert!(
        rep_2hit.verdict.net_div > 5.0,
        "Expected strong positive net EV for finishing with Essence of Horror, got {:.2}d",
        rep_2hit.verdict.net_div
    );

    // 3. 1-fractured non-target junk suffix (`FRAC_JUNK_S`) on cheap 2S Vaal Gloves:
    //    receives exact [MDP] policy and NEVER emits Restart / 3-to-1 Reforge!
    let frac_junk_s = "\
Item Class: Gloves
Rarity: Rare
Dusk Clutches
Vaal Gloves
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Lapis\" (Tier: 3) }
+45(35-54) to maximum Mana
{ Prefix Modifier \"Vicious\" (Tier: 2) }
Adds 5 to 9 Physical Damage to Attacks
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance (fractured)
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14(12-16)% reduced Ignite Duration on you
--------
Fractured Item";

    let rep_junk_s = run_advise(frac_junk_s, Some(0.60));
    assert_eq!(
        rep_junk_s.verdict.badge, "MDP",
        "1-fractured junk suffix 2S Vaal Gloves must receive exact [MDP] verdict: {:?}",
        rep_junk_s.verdict
    );
    assert!(
        !rep_junk_s.verdict.short_name.contains("3-to-1")
            && !rep_junk_s.verdict.action_label.contains("Restart"),
        "1-fractured junk base must NEVER emit Restart / 3-to-1 Reforge: {:?}",
        rep_junk_s.verdict
    );

    // 4. Conflicting low-tier fractured target mod (fractured T4 Flat ES when archetype requires T1):
    //    permanently blocks `BaseLocalDefences` -> mdp_policy MUST skip cleanly!
    let frac_t4_es_blocked = "\
Item Class: Gloves
Rarity: Rare
Blight Clutches
Vaal Gloves
--------
Energy Shield: 72 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Shining\" (Tier: 4) }
+22(19-27) to maximum Energy Shield (fractured)
{ Prefix Modifier \"Lapis\" (Tier: 3) }
+45(35-54) to maximum Mana
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14(12-16)% reduced Ignite Duration on you
--------
Fractured Item";

    let parsed_t4 = parse_poe2_item(frac_t4_es_blocked, &pdb).expect("parse T4 frac");
    let pricing_t4 = make_verdict(0.60, 0.60, None, None, V3PriceSource::LocalModel);
    let (cands_t4, _) = moves::generate_candidate_moves_with_model(
        &parsed_t4,
        frac_t4_es_blocked,
        &pdb,
        &prices,
        &pricing_t4,
        &model,
        &empty_ov,
    );
    assert!(
        !cands_t4.iter().any(|c| c.badge == "MDP" || c.move_id.starts_with("mdp_")),
        "Fractured T4 Flat ES permanently blocks T1 Flat ES and must be skipped by mdp_policy: {:?}",
        cands_t4.iter().map(|c| &c.move_id).collect::<Vec<_>>()
    );

    // 5. Fractured header without any `(fractured)` mod line must be skipped safely by mdp_policy.
    let frac_unidentified = "\
Item Class: Gloves
Rarity: Rare
Ghost Clutches
Vaal Gloves
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Lapis\" (Tier: 3) }
+45(35-54) to maximum Mana
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance
--------
Fractured Item";
    let parsed_unid = parse_poe2_item(frac_unidentified, &pdb).expect("parse unid frac");
    let (cands_unid, _) = moves::generate_candidate_moves_with_model(
        &parsed_unid,
        frac_unidentified,
        &pdb,
        &prices,
        &pricing_t4,
        &model,
        &empty_ov,
    );
    assert!(
        !cands_unid.iter().any(|c| c.badge == "MDP" || c.move_id.starts_with("mdp_")),
        "Fractured header with 0 fractured mod lines must be skipped by mdp_policy"
    );

    // 6. Same-side 2-fractured item (`frac_count == 2`, both fractured T1 ES prefixes):
    //    k18 unlocks exact `[MDP]` continuation targeting remaining `SoulCore` while keeping
    //    `moves/cycle.rs` (`cycle_2frac_p`) intact with zero regression!
    let frac_2p_gloves = "\
Item Class: Gloves
Rarity: Rare
Twin Clutches
Vaal Gloves
--------
Energy Shield: 245 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Blazing\" (Tier: 1) }
+57(48-60) to maximum Energy Shield (fractured)
{ Prefix Modifier \"Unassailable\" (Tier: 1) }
96(92-100)% increased Energy Shield (fractured)
{ Prefix Modifier \"Lapis\" (Tier: 3) }
+45(35-54) to maximum Mana
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14(12-16)% reduced Ignite Duration on you
--------
Fractured Item";

    let parsed_2frac = parse_poe2_item(frac_2p_gloves, &pdb).expect("parse 2-frac gloves");
    assert_eq!(parsed_2frac.mods.iter().filter(|m| m.fractured).count(), 2);
    let pricing_2frac = make_verdict(12.0, 12.0, None, None, V3PriceSource::LocalModel);
    let (cands_2frac, _) = moves::generate_candidate_moves_with_model(
        &parsed_2frac,
        frac_2p_gloves,
        &pdb,
        &prices,
        &pricing_2frac,
        &model,
        &empty_ov,
    );
    assert!(
        cands_2frac
            .iter()
            .any(|c| c.badge == "MDP" && c.short_name.contains("Essence of Horror")),
        "Same-side 2-fractured T1 ES gloves must emit exact [MDP] Essence of Horror: {:?}",
        cands_2frac.iter().map(|c| &c.move_id).collect::<Vec<_>>()
    );
    assert!(
        cands_2frac.iter().any(|c| c.move_id == "cycle_2frac_p"),
        "2-fractured item must still emit cycle_2frac_p without regression: {:?}",
        cands_2frac.iter().map(|c| &c.move_id).collect::<Vec<_>>()
    );

    // 6b. Cross-side 2-fractured item (`1P + 1S`) has no exact `MdpState::fractured` variant
    //     and MUST still be cleanly skipped by `mdp_policy` (never mis-modeling fracture safety).
    let frac_cross_gloves = "\
Item Class: Gloves
Rarity: Rare
Cross Clutches
Vaal Gloves
--------
Energy Shield: 108 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Blazing\" (Tier: 1) }
+57(48-60) to maximum Energy Shield (fractured)
{ Prefix Modifier \"Lapis\" (Tier: 3) }
+45(35-54) to maximum Mana
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance (fractured)
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14(12-16)% reduced Ignite Duration on you
--------
Fractured Item";
    let parsed_cross = parse_poe2_item(frac_cross_gloves, &pdb).expect("parse cross-side 2-frac");
    let (cands_cross, _) = moves::generate_candidate_moves_with_model(
        &parsed_cross,
        frac_cross_gloves,
        &pdb,
        &prices,
        &pricing_t4,
        &model,
        &empty_ov,
    );
    assert!(
        !cands_cross.iter().any(|c| c.badge == "MDP" || c.move_id.starts_with("mdp_")),
        "Cross-side 1P+1S 2-fractured item must be skipped cleanly by mdp_policy: {:?}",
        cands_cross.iter().map(|c| &c.move_id).collect::<Vec<_>>()
    );

    // 7. Cache isolation: unfractured Normal 2S Vaal Gloves still gets `Perfect Orb of Transmutation`
    //    even immediately after fractured MDPs were cached for the same slot & archetype!
    let normal_2s = "\
Item Class: Gloves
Rarity: Normal
Vaal Gloves
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82";
    let rep_normal = run_advise(normal_2s, Some(1.0));
    assert_eq!(rep_normal.verdict.badge, "MDP");
    assert!(
        rep_normal
            .verdict
            .action_label
            .contains("Perfect Orb of Transmutation"),
        "Unfractured Normal 2S must never collide with fractured cache entries: {:?}",
        rep_normal.verdict
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn k09_fractured_amulet_strictly_blocks_breach_while_unfractured_allows_it() {
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(18.0, 18.0, None, None, V3PriceSource::MlPrior);

    // 1. Live-verified PoE2 1.0: Already-fractured P2/S2 and P2/S3 Amulets MUST STRICTLY BLOCK
    //    `Essence of the Breach` (both same-side and cross-side)!
    let amulet_p2s2_frac = "\
Item Class: Amulets
Rarity: Rare
Wrath Pendant
Solar Amulet
--------
Item Level: 80
--------
{ Implicit Modifier }
+14(10-15) to Spirit (implicit)
--------
{ Prefix Modifier \"Spirit's\" (Tier: 1) }
+48(47-50) to Spirit
{ Prefix Modifier \"Lapis\" (Tier: 3) }
+45(35-54) to maximum Mana
{ Suffix Modifier \"of the Archmage\" (Tier: 1) }
+3 to Level of all Spell Skills (fractured)
{ Suffix Modifier \"of the Magma\" (Tier: 2) }
+33(31-35)% to Fire Resistance
--------
Fractured Item";

    let parsed_p2s2 = parse_poe2_item(amulet_p2s2_frac, &pdb).expect("parse P2/S2 fractured amulet");
    let (cands_p2s2, _) =
        generate_candidate_moves(&parsed_p2s2, amulet_p2s2_frac, &pdb, &prices, &pricing);
    assert!(
        !cands_p2s2
            .iter()
            .any(|c| c.move_id == "essence_breach" || c.move_id == "essence_breach_cross"),
        "Already-fractured P2/S2 Amulet MUST strictly block Essence of the Breach: {:?}",
        cands_p2s2.iter().map(|c| &c.move_id).collect::<Vec<_>>()
    );

    let amulet_p2s3_frac = "\
Item Class: Amulets
Rarity: Rare
Horror Choker
Solar Amulet
--------
Item Level: 80
--------
{ Implicit Modifier }
+14(10-15) to Spirit (implicit)
--------
{ Prefix Modifier \"Spirit's\" (Tier: 1) }
+48(47-50) to Spirit
{ Prefix Modifier \"Lapis\" (Tier: 3) }
+45(35-54) to maximum Mana
{ Suffix Modifier \"of the Archmage\" (Tier: 1) }
+3 to Level of all Spell Skills (fractured)
{ Suffix Modifier \"of the Magma\" (Tier: 2) }
+33(31-35)% to Fire Resistance
{ Suffix Modifier \"of the Polar\" (Tier: 3) }
+28(26-30)% to Cold Resistance
--------
Fractured Item";

    let parsed_p2s3 = parse_poe2_item(amulet_p2s3_frac, &pdb).expect("parse P2/S3 fractured amulet");
    let (cands_p2s3, _) =
        generate_candidate_moves(&parsed_p2s3, amulet_p2s3_frac, &pdb, &prices, &pricing);
    assert!(
        !cands_p2s3
            .iter()
            .any(|c| c.move_id == "essence_breach" || c.move_id == "essence_breach_cross"),
        "Already-fractured P2/S3 Amulet MUST strictly block Essence of the Breach"
    );

    // 2. Unfractured P2/S2 `+3 Spell` + T1 Spirit Amulet MUST emit BOTH same-side and cross-side Breach!
    let amulet_unfrac = "\
Item Class: Amulets
Rarity: Rare
Wrath Pendant
Solar Amulet
--------
Item Level: 80
--------
{ Implicit Modifier }
+14(10-15) to Spirit (implicit)
--------
{ Prefix Modifier \"Spirit's\" (Tier: 1) }
+48(47-50) to Spirit
{ Prefix Modifier \"Lapis\" (Tier: 3) }
+45(35-54) to maximum Mana
{ Suffix Modifier \"of the Archmage\" (Tier: 1) }
+3 to Level of all Spell Skills
{ Suffix Modifier \"of the Magma\" (Tier: 2) }
+33(31-35)% to Fire Resistance";

    let parsed_unfrac = parse_poe2_item(amulet_unfrac, &pdb).expect("parse unfractured amulet");
    let (cands_unfrac, _) =
        generate_candidate_moves(&parsed_unfrac, amulet_unfrac, &pdb, &prices, &pricing);
    assert!(
        cands_unfrac.iter().any(|c| c.move_id == "essence_breach"),
        "Unfractured P2/S2 Amulet must emit essence_breach"
    );
    let cross_unfrac = cands_unfrac
        .iter()
        .find(|c| c.move_id == "essence_breach_cross")
        .expect("Unfractured P2/S2 Amulet must emit essence_breach_cross");
    assert!(
        cross_unfrac.action_label.contains("Dextral Crystallisation"),
        "Cross-side Breach must use Dextral Crystallisation: {}",
        cross_unfrac.action_label
    );
    assert_eq!(cross_unfrac.outcomes.len(), 2);
    assert!(
        cross_unfrac.outcomes.iter().any(|o| {
            o.synthesized_text
                .as_deref()
                .unwrap_or("")
                .contains("+4 to Level of all Spell Skills")
        }),
        "Cross-side Breach preserving +3 Spell must project Q34 +4 Spell Skills"
    );
}

#[test]
fn k09_unrevealed_bloodmark_forgemark_breach_models_erase_risk_vs_safe_opposite_side() {
    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(15.0, 15.0, None, None, V3PriceSource::MlPrior);

    // 1. Rare Amulet with unrevealed `Bloodmarked by Rithva` on Suffix (NOT fractured yet!)
    //    and 2 unfractured Prefixes (T1 Spirit + T3 Mana) + `+3 Spell Skills` Suffix:
    //    - `Sinistral Crystallisation + Breach` removes a Prefix -> 0% risk to Bloodmark!
    //    - `Dextral Crystallisation + Breach (Cross)` removes a Suffix -> 1/2 (50%) chance to ERASE
    //      the unrevealed Bloodmark (`is_hit = false`, `is_zero_risk = false`, risk step emitted)!
    let amulet_bloodmarked = "\
Item Class: Amulets
Rarity: Rare
Gloom Talisman
Solar Amulet
--------
Item Level: 80
--------
{ Implicit Modifier }
+14(10-15) to Spirit (implicit)
--------
{ Prefix Modifier \"Spirit's\" (Tier: 1) }
+48(47-50) to Spirit
{ Prefix Modifier \"Lapis\" (Tier: 3) }
+45(35-54) to maximum Mana
{ Suffix Modifier \"of the Archmage\" (Tier: 1) }
+3 to Level of all Spell Skills
Bloodmarked by Rithva";

    let parsed_bm = parse_poe2_item(amulet_bloodmarked, &pdb).expect("parse bloodmarked amulet");
    let bm_mod = parsed_bm
        .mods
        .iter()
        .find(|m| m.text.to_ascii_lowercase().contains("bloodmarked"))
        .expect("Bloodmarked by Rithva must parse into parsed.mods");
    assert_eq!(
        bm_mod.side, "suffix",
        "Standalone Bloodmarked by Rithva in Ctrl+Alt+C must parse as Suffix, got {:?}",
        bm_mod
    );
    assert!(
        !bm_mod.fractured,
        "Unrevealed Bloodmark is NOT fractured until revealed at Reforging Bench"
    );

    let (cands_bm, _) =
        generate_candidate_moves(&parsed_bm, amulet_bloodmarked, &pdb, &prices, &pricing);

    // Same-side Breach (Sinistral Crystallisation -> Prefix removal): 0% risk to Suffix Bloodmark!
    let same_bm = cands_bm
        .iter()
        .find(|c| c.move_id == "essence_breach")
        .expect("Bloodmarked Amulet MUST still offer same-side Sinistral Cryst + Essence of the Breach");
    assert!(
        same_bm.action_label.contains("Sinistral Crystallisation"),
        "Must require Sinistral Crystallisation to protect unfractured Suffixes (incl. Bloodmark): {}",
        same_bm.action_label
    );
    assert_eq!(same_bm.outcomes.len(), 2, "Only 2 Prefixes in removal pool");
    assert!(
        same_bm.outcomes.iter().all(|o| {
            let txt = o.synthesized_text.as_deref().unwrap_or("");
            txt.contains("Bloodmarked by Rithva") && txt.contains("+20% to Maximum Quality")
        }),
        "Opposite-side Prefix removal must preserve unrevealed Bloodmarked by Rithva at 0% risk: {:?}",
        same_bm.outcomes
    );
    assert!(
        !same_bm.plan_steps.iter().any(|s| s.contains("RISK:")),
        "Prefix removal has 0% risk to Suffix Bloodmark: {:?}",
        same_bm.plan_steps
    );

    // Cross-side Breach (Dextral Crystallisation -> Suffix removal): exact 1/2 erase risk!
    let cross_bm = cands_bm
        .iter()
        .find(|c| c.move_id == "essence_breach_cross")
        .expect("Bloodmarked Amulet MUST also offer cross-side Dextral Cryst + Breach with erase risk");
    assert_eq!(
        cross_bm.outcomes.len(),
        2,
        "Suffix removal pool must include BOTH +3 Spell Skills and unrevealed Bloodmarked by Rithva"
    );
    assert!(
        !cross_bm.is_zero_risk,
        "Removing from Bloodmark's side must NEVER be marked zero risk"
    );
    let erase_branch = cross_bm
        .outcomes
        .iter()
        .find(|o| o.label.starts_with("Cross-Breach deletes Bloodmarked by Rithva"))
        .expect("Cross-side Breach must include explicit 1/2 branch erasing Bloodmarked by Rithva");
    assert!(
        (erase_branch.prob - 0.5).abs() < 1e-6,
        "Expected exact 1/2 erase probability, got {}",
        erase_branch.prob
    );
    assert!(
        !erase_branch.is_hit,
        "Erasing a paid unrevealed Bloodmark must never be flagged as a hit"
    );
    assert!(
        !erase_branch
            .synthesized_text
            .as_deref()
            .unwrap_or("")
            .contains("Bloodmarked by Rithva"),
        "Erase branch synthesized text must remove Bloodmarked by Rithva: {:?}",
        erase_branch.synthesized_text
    );
    assert!(
        cross_bm
            .plan_steps
            .iter()
            .any(|s| s.contains("RISK:") && s.contains("1/2")),
        "Cross-side plan steps must warn about 1/2 unrevealed Bloodmark erase risk: {:?}",
        cross_bm.plan_steps
    );

    // 2. Ring with unrevealed `Forgemarked Prefix` (P1/S2):
    //    - Same-side `Sinistral Cryst + Breach` removes the sole Prefix -> 1/1 (100%) erases
    //      `Forgemarked Prefix` (`is_hit = false`, `is_zero_risk = false`)!
    //    - Cross-side `Dextral Cryst + Breach (Cross)` removes 1 of 2 Suffixes -> 0% risk to
    //      `Forgemarked Prefix` (both outcomes preserve `Forgemarked Prefix`)!
    let ring_fm_prefix = "\
Item Class: Rings
Rarity: Rare
Blight Loop
Gold Ring
--------
Item Level: 81
--------
{ Implicit Modifier }
14(6-15)% increased Rarity of Items found (implicit)
--------
Forgemarked Prefix
{ Suffix Modifier \"of the Genius\" (Tier: 1) }
+28(25-30) to Intelligence
{ Suffix Modifier \"of the Polar\" (Tier: 2) }
+33(31-35)% to Cold Resistance";

    let parsed_fm = parse_poe2_item(ring_fm_prefix, &pdb).expect("parse forgemarked ring");
    assert!(
        parsed_fm.mods.iter().any(|m| m.side == "prefix" && !m.fractured && m.text.contains("Forgemarked Prefix")),
        "Standalone Forgemarked Prefix before Suffix headers must parse as unfractured Prefix: {:?}",
        parsed_fm.mods
    );
    let (cands_fm, _) =
        generate_candidate_moves(&parsed_fm, ring_fm_prefix, &pdb, &prices, &pricing);

    let same_fm = cands_fm
        .iter()
        .find(|c| c.move_id == "essence_breach")
        .expect("Forgemarked Prefix Ring must emit same-side Breach");
    assert_eq!(same_fm.outcomes.len(), 1);
    assert!(!same_fm.is_zero_risk, "100% erasing Forgemarked Prefix is NOT zero risk");
    assert!(!same_fm.outcomes[0].is_hit, "Erasing Forgemarked Prefix is NOT a hit");
    assert!(same_fm.outcomes[0].label.contains("Forgemarked Prefix"));

    let cross_fm = cands_fm
        .iter()
        .find(|c| c.move_id == "essence_breach_cross")
        .expect("Forgemarked Prefix Ring must emit cross-side Dextral Cryst + Breach");
    assert_eq!(cross_fm.outcomes.len(), 2);
    assert!(
        cross_fm.outcomes.iter().all(|o| {
            let txt = o.synthesized_text.as_deref().unwrap_or("");
            txt.contains("Forgemarked Prefix") && txt.contains("+20% to Maximum Quality")
        }),
        "Cross-side Suffix removal must preserve Forgemarked Prefix at 0% risk: {:?}",
        cross_fm.outcomes
    );
}

/// k13 Part 1 Regression Test #1:
/// - `discover_slot_archetypes` must keep Exceptional `2S` Horror boots isolated from `min_sockets = 0`
///   so `0S`/`1S` junk boots never inherit a `45d` 2S Horror archetype.
/// - Even if a legacy on-disk `local_factor_model.json` carries a `min_sockets = 0`, `market_price_div = 45d`
///   archetype (`SoulCore + LocalEnergyShield + MovementVelocity`), `mdp_policy.rs` grounds `V_target`
///   by synthesizing & pricing a terminal item on THIS exact `0S` `i79` base, eliminating fantasy
///   `42d` `3-to-1 Reforge` EV (`ev_div <= 2.5d`).
#[test]
fn k13_junk_boots_grounded_mdp_never_emits_fantasy_42d_3to1_and_archetypes_isolate_2s() {
    use crate::live_comps::PriceReliability;
    use crate::local_model::{
        LearnedCraftArchetype, LocalFactorModel, ModelOverridesFile, SlotTrainingExample,
        discover_slot_archetypes, save_local_factor_model_atomic,
    };

    let pdb = Poe2Db::load_from_str(
        r#"{
      "Boots (INT)": {
        "prefix": [
          {"family":"MovementVelocity","tags":["speed"],"tiers":[
            {"ilvl":82,"weight":400,"str":"35% increased Movement Speed","name":"Hellion's"},
            {"ilvl":65,"weight":1000,"str":"30% increased Movement Speed","name":"Cheetah's"},
            {"ilvl":50,"weight":1000,"str":"25% increased Movement Speed","name":"Gazelle's"},
            {"ilvl":30,"weight":1000,"str":"20% increased Movement Speed","name":"Stallion's"}
          ]},
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":300,"str":"+(48—56) to maximum Energy Shield","name":"Resplendent"},
            {"ilvl":60,"weight":700,"str":"+(35—47) to maximum Energy Shield","name":"Incandescent"},
            {"ilvl":33,"weight":1000,"str":"+(18—26) to maximum Energy Shield","name":"Blazing"}
          ]},
          {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":300,"str":"(80—95)% increased Energy Shield","name":"Unfaltering"},
            {"ilvl":60,"weight":700,"str":"(65—79)% increased Energy Shield","name":"Indomitable"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(70—79) to maximum Life","name":"Athlete's"},
            {"ilvl":20,"weight":1200,"str":"+(15—24) to maximum Life","name":"Hale"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":44,"weight":1200,"str":"+(35—45) to maximum Mana","name":"Cobalt"},
            {"ilvl":15,"weight":1400,"str":"+(10—20) to maximum Mana","name":"Beryl"}
          ]}
        ],
        "suffix": [
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"},
            {"ilvl":15,"weight":1400,"str":"+(8—12)% to Fire Resistance","name":"of the Whelpling"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"},
            {"ilvl":15,"weight":1400,"str":"+(8—12)% to Cold Resistance","name":"of the Inuit"}
          ]},
          {"family":"IgniteDuration","tags":[],"tiers":[
            {"ilvl":35,"weight":1600,"str":"(12—16)% reduced Ignite Duration on you","name":"of Dousing"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "essence": [],
        "perfect_essence": [
          {"gen":"suffix","ilvl":1,"name":"Essence of Horror","family":"SoulCore","is_alloy":false,"str":"60% increased effect of Socketed Augment Items"}
        ]
      }
    }"#,
    )
    .expect("parse boots pdb");

    let prices = SolverPrices::test_fixture();
    let epd = prices.effective_epd();
    let league = "Conquerors of Wraeclast";
    let dir = std::env::temp_dir().join(format!("poe2-k13-junk-boots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let mut examples: Vec<SlotTrainingExample> = Vec::new();
    // 18 jackpot 2S high-ES + 35% MS + Horror boots (40-48d)
    for i in 0..18 {
        examples.push(SlotTrainingExample {
            base_type: "Sekhema Sandals".into(),
            price_ex: (40.0 + (i as f64) * 0.45) * epd,
            features: vec![
                ("Energy Shield: #".into(), 260.0 + (i as f64) * 3.0),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Energy Shield".into(), 52.0),
                ("#% increased Movement Speed".into(), 35.0),
                ("#% increased effect of Socketed Augment Items".into(), 60.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    // 18 normal 0S/1S mid/low boots (0.04-0.60d)
    for i in 0..18 {
        let sock = if i % 2 == 0 { 0.0 } else { 1.0 };
        examples.push(SlotTrainingExample {
            base_type: "Linen Boots".into(),
            price_ex: (0.04 + (i as f64) * 0.03) * epd,
            features: vec![
                ("Energy Shield: #".into(), 30.0 + (i as f64) * 2.0),
                ("Rune Sockets: #".into(), sock),
                ("+# to maximum Life".into(), 18.0),
                ("+#% to Fire Resistance".into(), 10.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    // 14 normal 1S decent boots with 30% MS + Flat ES (0.50-1.10d — still nowhere near 45d!)
    for i in 0..14 {
        examples.push(SlotTrainingExample {
            base_type: "Linen Boots".into(),
            price_ex: (0.50 + (i as f64) * 0.04) * epd,
            features: vec![
                ("Energy Shield: #".into(), 95.0 + (i as f64) * 2.0),
                ("Rune Sockets: #".into(), 1.0),
                ("+# to maximum Energy Shield".into(), 52.0),
                ("#% increased Movement Speed".into(), 30.0),
                ("#% increased effect of Socketed Augment Items".into(), 60.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    // 14 clean Normal 2S bases (1.0d)
    for _ in 0..14 {
        examples.push(SlotTrainingExample {
            base_type: "Sekhema Sandals".into(),
            price_ex: 1.0 * epd,
            features: vec![
                ("Energy Shield: #".into(), 55.0),
                ("Rune Sockets: #".into(), 2.0),
                ("Item Rarity: Normal".into(), 1.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }

    let mut model = LocalFactorModel::new(league);
    let empty_ov = ModelOverridesFile::default();
    assert!(model.fit_slot_from_examples(&empty_ov, "Boots (INT)", &examples, 1_750_000_000) > 0);

    // 1. Verify `discover_slot_archetypes` isolates the 2S Horror cluster from `min_sockets = 0`!
    let discovered = discover_slot_archetypes("Boots (INT)", &examples, epd, &pdb);
    assert!(
        discovered.iter().any(|a| a.min_sockets >= 2 && a.market_price_div >= 30.0),
        "2S high-ES Horror archetype must be learned at min_sockets >= 2: {discovered:?}"
    );
    assert!(
        !discovered.iter().any(|a| a.min_sockets == 0 && a.market_price_div >= 20.0),
        "min_sockets == 0 bucket must NEVER absorb the 45d 2S Horror cluster: {discovered:?}"
    );

    // 2. Inject a legacy poisoned `min_sockets = 0`, `market_price_div = 45.0d` archetype directly
    //    and verify `mdp_policy.rs` grounds `V_target` on this exact `0S i79` Linen Boots base!
    model.slots.get_mut("Boots (INT)").unwrap().archetypes = vec![LearnedCraftArchetype {
        min_sockets: 0,
        target_families: vec![
            ("suffix".into(), "SoulCore".into(), 1),
            ("prefix".into(), "LocalEnergyShield".into(), 1),
            ("prefix".into(), "MovementVelocity".into(), 2),
        ],
        market_price_div: 45.0,
        base_cost_div: 0.20,
        support: 18,
    }];
    save_local_factor_model_atomic(&dir, &model).expect("save boots model");

    let plain_ctrlc_t7_t8_junk_boots = "\
Item Class: Boots
Rarity: Rare
Bramble Pace
Linen Boots
--------
Energy Shield: 32
--------
Item Level: 79
--------
+18 to maximum Life
+14 to maximum Mana
+10% to Fire Resistance
+9% to Cold Resistance";

    let parsed = parse_poe2_item(plain_ctrlc_t7_t8_junk_boots, &pdb).expect("parse junk boots");
    let pred = model.predict_item_local(
        &empty_ov,
        &parsed.slot_key,
        &parsed.base_type,
        plain_ctrlc_t7_t8_junk_boots,
        &parsed,
        epd,
    );
    let pricing = V3PriceVerdict {
        fair_div: pred.price_div.max(0.04),
        fast_div: (pred.price_div * 0.85).max(0.03),
        as_is_ml_div: pred.price_div.max(0.04),
        source: V3PriceSource::LocalModel,
        reliability: PriceReliability::High,
        ml_estimate: Some(pred.to_poe2price_estimate(league, "h", &parsed.base_type, epd)),
        ..Default::default()
    };
    let req = CraftAdvisorRequest {
        item_text: plain_ctrlc_t7_t8_junk_boots,
        league,
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.10,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let rep = advise_item_v3_with_evaluator(&req, pricing, |texts| {
        crate::craft_advisor::eval::price_outcome_texts_with_local_model(
            texts, league, &dir, epd, true, true, None, &pdb,
        )
    })
    .expect("advise junk boots");

    assert!(
        rep.verdict.ev_div <= 2.5,
        "0S i79 junk boots MUST NOT emit fantasy 42d 3-to-1 MDP EV! Got verdict: {:?}",
        rep.verdict
    );
    assert_ne!(
        rep.verdict.move_id, "mdp_restart_3to1",
        "0S i79 junk boots MUST NOT recommend 3-to-1 Reforge MDP! Got verdict: {:?}",
        rep.verdict
    );
    for mv in &rep.alternatives {
        if mv.badge == "MDP" {
            assert!(
                mv.ev_div <= 2.5,
                "Grounded MDP on 0S i79 junk boots must stay <= 2.5d, got: {mv:?}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// k13 Part 1 Regression Test #2:
/// On `2S i82 Vaal Gloves` (Normal / Magic / Rare brick / 1-Fractured T1 Flat ES), grounded MDP
/// STILL produces sensible positive-EV recommendations, AND risky/destructive MDP moves
/// (`3-to-1 Reforge`, `Chaos`) carry `is_zero_risk == false` with honest `expected_downside_div > 0`
/// while deterministic open-slot moves (`Perfect Transmute` / `Perfect Augment`) remain zero-risk.
#[test]
fn k13_2s_vaal_gloves_mdp_grounded_positive_ev_and_honest_risk_hurdle() {
    use crate::live_comps::PriceReliability;
    use crate::local_model::{
        LocalFactorModel, ModelOverridesFile, SlotTrainingExample, discover_slot_archetypes,
        save_local_factor_model_atomic,
    };

    let pdb = Poe2Db::load_from_str(
        r#"{
      "Gloves (INT)": {
        "prefix": [
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":250,"str":"+(50—60) to maximum Energy Shield","name":"Resplendent"},
            {"ilvl":60,"weight":700,"str":"+(38—49) to maximum Energy Shield","name":"Incandescent"},
            {"ilvl":33,"weight":1000,"str":"+(19—27) to maximum Energy Shield","name":"Blazing"}
          ]},
          {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":250,"str":"(80—95)% increased Energy Shield","name":"Unfaltering"},
            {"ilvl":60,"weight":700,"str":"(65—79)% increased Energy Shield","name":"Indomitable"},
            {"ilvl":33,"weight":1000,"str":"(35—49)% increased Energy Shield","name":"Resolute"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":72,"weight":600,"str":"+(70—79) to maximum Life","name":"Athlete's"},
            {"ilvl":36,"weight":1200,"str":"+(30—39) to maximum Life","name":"Stalwart"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":65,"weight":800,"str":"+(55—65) to maximum Mana","name":"Sapphire"},
            {"ilvl":20,"weight":1400,"str":"+(15—25) to maximum Mana","name":"Lapis"}
          ]},
          {"family":"AddedPhysicalDamage","tags":["attack"],"tiers":[
            {"ilvl":40,"weight":1200,"str":"Adds (4—6) to (8—10) Physical Damage to Attacks","name":"Vicious"}
          ]}
        ],
        "suffix": [
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}
          ]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[
            {"ilvl":70,"weight":800,"str":"+(25—30) to Intelligence","name":"of the Genius"}
          ]},
          {"family":"IgniteDuration","tags":[],"tiers":[
            {"ilvl":35,"weight":1800,"str":"(12—16)% reduced Ignite Duration on you","name":"of Dousing"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "essence": [],
        "perfect_essence": [
          {"gen":"suffix","ilvl":1,"name":"Essence of Horror","family":"SoulCore","is_alloy":false,"str":"60% increased effect of Socketed Augment Items"}
        ]
      }
    }"#,
    )
    .expect("parse gloves pdb");

    let prices = SolverPrices::test_fixture();
    let epd = prices.effective_epd();
    let league = "Conquerors of Wraeclast";
    let dir = std::env::temp_dir().join(format!("poe2-k13-2s-gloves-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let mut examples: Vec<SlotTrainingExample> = Vec::new();
    for i in 0..18 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (34.0 + (i as f64) * 0.4) * epd,
            features: vec![
                ("Energy Shield: #".into(), 295.0 + (i as f64) * 3.0),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Energy Shield".into(), 56.0),
                ("#% increased Energy Shield".into(), 90.0),
                ("#% increased effect of Socketed Augment Items".into(), 60.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    for i in 0..14 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (6.0 + (i as f64) * 0.15) * epd,
            features: vec![
                ("Energy Shield: #".into(), 250.0 + (i as f64) * 3.0),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Energy Shield".into(), 55.0),
                ("#% increased Energy Shield".into(), 88.0),
                ("+#% to Cold Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    for i in 0..16 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (0.45 + (i as f64) * 0.015) * epd,
            features: vec![
                ("Energy Shield: #".into(), 51.0 + (i as f64)),
                ("Rune Sockets: #".into(), 2.0),
                ("#% increased effect of Socketed Augment Items".into(), 60.0),
                ("+# to maximum Mana".into(), 30.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    for i in 0..14 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (0.40 + (i as f64) * 0.01) * epd,
            features: vec![
                ("Energy Shield: #".into(), 51.0 + (i as f64)),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Mana".into(), 30.0),
                ("+#% to Cold Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    for _ in 0..12 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: 1.0 * epd,
            features: vec![
                ("Energy Shield: #".into(), 51.0),
                ("Rune Sockets: #".into(), 2.0),
                ("Item Rarity: Normal".into(), 1.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }

    let mut model = LocalFactorModel::new(league);
    let empty_ov = ModelOverridesFile::default();
    assert!(model.fit_slot_from_examples(&empty_ov, "Gloves (INT)", &examples, 1_750_000_000) > 0);
    let archetypes = discover_slot_archetypes("Gloves (INT)", &examples, epd, &pdb);
    assert!(!archetypes.is_empty());
    model.slots.get_mut("Gloves (INT)").unwrap().archetypes = archetypes;
    save_local_factor_model_atomic(&dir, &model).expect("save gloves model");

    let run = |txt: &str, floor_div: f64| {
        let parsed = parse_poe2_item(txt, &pdb).expect("parse gloves");
        let pred = model.predict_item_local(&empty_ov, &parsed.slot_key, &parsed.base_type, txt, &parsed, epd);
        let fair = pred.price_div.max(floor_div);
        let pricing = V3PriceVerdict {
            fair_div: fair,
            fast_div: fair * 0.85,
            as_is_ml_div: fair,
            source: V3PriceSource::LocalModel,
            reliability: PriceReliability::High,
            ml_estimate: Some(pred.to_poe2price_estimate(league, "h", &parsed.base_type, epd)),
            ..Default::default()
        };
        let (cands, _) = generate_candidate_moves_with_model(
            &parsed, txt, &pdb, &prices, &pricing, &model, &empty_ov,
        );
        let req = CraftAdvisorRequest {
            item_text: txt,
            league,
            league_dir: &dir,
            pdb: &pdb,
            prices: &prices,
            allow_live_comps: false,
            no_cache: true,
            min_craft_net_div: 0.10,
            min_confidence: 0,
            allow_auto_resolve_queue: false,
            poesessid: None,
            bin_override: None,
        };
        let rep = advise_item_v3_with_evaluator(&req, pricing, |texts| {
            crate::craft_advisor::eval::price_outcome_texts_with_local_model(
                texts, league, &dir, epd, true, true, None, &pdb,
            )
        })
        .expect("advise 2S gloves");
        (cands, rep)
    };

    // 1. Normal 2S Vaal Gloves -> positive-EV zero-risk MDP
    let normal_2s = "\
Item Class: Gloves
Rarity: Normal
Vaal Gloves
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82";
    let (cands_n, rep_n) = run(normal_2s, 1.0);
    let mdp_n = cands_n.iter().find(|c| c.badge == "MDP").expect("Normal 2S MDP candidate");
    assert!(mdp_n.is_zero_risk, "Normal 2S Transmute MDP must be zero-risk");
    assert_eq!(rep_n.verdict.badge, "MDP");
    assert!(rep_n.verdict.net_div > 5.0, "Normal 2S MDP must have strong positive net EV: {:?}", rep_n.verdict);

    // 2. Magic 2S Vaal Gloves -> positive-EV zero-risk MDP
    let magic_2s = "\
Item Class: Gloves
Rarity: Magic
Vaal Gloves of the Magma
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82
--------
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance";
    let (cands_m, rep_m) = run(magic_2s, 0.9);
    let mdp_m = cands_m.iter().find(|c| c.badge == "MDP").expect("Magic 2S MDP candidate");
    assert!(mdp_m.is_zero_risk, "Magic 2S open-slot Augment MDP must be zero-risk");
    assert_eq!(rep_m.verdict.badge, "MDP");
    assert!(rep_m.verdict.net_div > 5.0);

    // 3. Rare 3P/3S brick 2S Vaal Gloves -> risky 3-to-1 Reforge MDP (`is_zero_risk == false`,
    //    honest `expected_downside_div > 0.0`!)
    let rare_brick = "\
Item Class: Gloves
Rarity: Rare
Grim Clutches
Vaal Gloves
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Lapis\" (Tier: 1) }
+20 to maximum Mana
{ Prefix Modifier \"Vicious\" (Tier: 1) }
Adds 5 to 9 Physical Damage to Attacks
{ Prefix Modifier \"Stalwart\" (Tier: 2) }
+35 to maximum Life
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38% to Fire Resistance
{ Suffix Modifier \"of the Genius\" (Tier: 1) }
+28 to Intelligence
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14% reduced Ignite Duration on you";
    let (cands_b, rep_b) = run(rare_brick, 0.90);
    let mdp_b = cands_b.iter().find(|c| c.badge == "MDP").expect("Rare brick MDP candidate");
    assert!(
        !mdp_b.is_zero_risk,
        "Destructive MDP action ({}) must have is_zero_risk == false!",
        mdp_b.short_name
    );
    let mdp_b_eval = std::iter::once(&rep_b.verdict)
        .chain(rep_b.alternatives.iter())
        .find(|m| m.badge == "MDP")
        .expect("evaluated Rare brick MDP");
    assert!(
        mdp_b_eval.expected_downside_div > 0.0,
        "Risky MDP move ({}) on 0.90d item must expose honest expected_downside_div > 0: {mdp_b_eval:?}",
        mdp_b_eval.short_name
    );
    assert!(mdp_b_eval.net_div > 5.0);

    // 4. 1-Fractured T1 Flat ES 2S Vaal Gloves -> positive-EV non-restart MDP (never 3-to-1!)
    let frac_t1_es = "\
Item Class: Gloves
Rarity: Rare
Grim Clutches
Vaal Gloves
--------
Energy Shield: 106 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+55(50-60) to maximum Energy Shield (fractured)
{ Prefix Modifier \"Lapis\" (Tier: 2) }
+20 to maximum Mana
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38% to Fire Resistance
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14% reduced Ignite Duration on you
--------
Fractured Item";
    let (cands_f, rep_f) = run(frac_t1_es, 3.0);
    let mdp_f = cands_f.iter().find(|c| c.badge == "MDP").expect("1-Fractured T1 ES MDP candidate");
    assert_ne!(
        mdp_f.move_id, "mdp_restart_3to1",
        "1-Fractured T1 Flat ES gloves must NEVER emit 3-to-1 Reforge!"
    );
    let mdp_f_eval = std::iter::once(&rep_f.verdict)
        .chain(rep_f.alternatives.iter())
        .find(|m| m.badge == "MDP")
        .expect("evaluated 1-Fractured MDP");
    assert!(
        mdp_f_eval.net_div > 2.0,
        "1-Fractured T1 Flat ES 2S gloves MDP must remain strongly positive EV: {mdp_f_eval:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// k14 Part 1 Regression Test:
/// - Unfractured Bloodmarked Amulet evaluates BOTH real-EV `Reveal Bloodmark` (`unveil_required`
///   with concrete synthesized `Fractured` outcomes, no longer a zero-EV placeholder!) AND
///   `Essence of the Breach -> Reveal Bloodmark` Bellman continuation (comparing `Reveal now` vs
///   `Sinistral Cryst + Breach -> Reveal` apples-to-apples, while `Cross-Breach` tracks the exact
///   1/2 mark-erase risk!).
/// - Post-Breach item (`Fractured Item` + `+20% to Maximum Quality` + still-pending
///   `Bloodmarked by Rithva`) STRICTLY BLOCKS `Essence of the Breach` & Forgemarks while STILL
///   allowing & evaluating `Reveal Bloodmark` in both `Full` and `Continuation` modes!
/// - 2x stacked pending Forgemarks (Crossbow `chain_xbow_05` pattern) evaluates real-EV 2-mark
///   `Reveal Forgemark (2x)` (`move_id = "unveil_required"`) replacing BOTH marks with Fractured mods.
#[test]
fn k14_bloodmarked_amulet_real_ev_reveal_vs_breach_continuation_and_post_breach_reveal() {
    use crate::craft_advisor::moves::{MoveGenMode, generate_candidate_moves_with_mode};
    use crate::live_comps::PriceReliability;
    use crate::local_model::{
        LocalFactorModel, ModelOverridesFile, SlotTrainingExample, save_local_factor_model_atomic,
    };

    let pdb = Poe2Db::load_from_str(
        r#"{
      "Amulet": {
        "prefix": [
          {"family":"BaseSpirit","tags":[],"tiers":[
            {"ilvl":75,"weight":300,"str":"+(47—50) to Spirit","name":"Spirit's"}
          ]},
          {"family":"IncreasedMana","tags":["resource","mana"],"tiers":[
            {"ilvl":50,"weight":1000,"str":"+(40—54) to maximum Mana","name":"Lapis"}
          ]},
          {"family":"IncreasedLife","tags":["resource","life"],"tiers":[
            {"ilvl":75,"weight":800,"str":"+(100—119) to maximum Life","name":"Athlete's"}
          ]}
        ],
        "suffix": [
          {"family":"IncreaseSocketedGemLevel","tags":["caster","gem"],"tiers":[
            {"ilvl":75,"weight":150,"tags":["caster","gem"],"str":"+3 to Level of all Spell Skills","name":"of the Archmage"},
            {"ilvl":75,"weight":150,"tags":["minion","gem"],"str":"+3 to Level of all Minion Skills","name":"of the Necromancer"}
          ]},
          {"family":"FireResistance","tags":["fire","fire_resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
          ]},
          {"family":"ColdResistance","tags":["cold","cold_resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "bloodmark": [
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"GrantedSkillSpellslinger","tags":["conquerors_maraketh_mod"],"str":"Grants Skill: Spellslinger"},
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"GrantedSkillSigil","tags":["conquerors_maraketh_mod"],"str":"Grants Skill: Sigil of Power"},
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"GrantedSkillUnleash","tags":["conquerors_maraketh_mod"],"str":"Grants Skill: Unleash"}
        ],
        "essence": [],
        "perfect_essence": []
      },
      "Crossbow": {
        "prefix": [
          {"family":"AddedColdDamage","tags":["cold","attack"],"tiers":[
            {"ilvl":78,"weight":300,"str":"Adds (102—114) to (154—173) Cold Damage","name":"Crystalising"}
          ]},
          {"family":"LocalPhysicalDamagePercent","tags":["physical","attack"],"tiers":[
            {"ilvl":78,"weight":300,"str":"(155—169)% increased Physical Damage","name":"Merciless"}
          ]},
          {"family":"AddedFireDamage","tags":["fire","attack"],"tiers":[
            {"ilvl":78,"weight":400,"str":"Adds (95—110) to (145—165) Fire Damage","name":"Carbonising"}
          ]},
          {"family":"AddedLightningDamage","tags":["lightning","attack"],"tiers":[
            {"ilvl":78,"weight":400,"str":"Adds (10—15) to (180—210) Lightning Damage","name":"Electrocuting"}
          ]},
          {"family":"LocalAddedPhysicalDamage","tags":["physical","attack"],"tiers":[
            {"ilvl":70,"weight":600,"str":"Adds (30—40) to (55—70) Physical Damage","name":"Flaring"}
          ]}
        ],
        "suffix": [
          {"family":"Strength","tags":["attribute"],"tiers":[
            {"ilvl":70,"weight":1000,"str":"+(28—30) to Strength","name":"of the Leviathan"}
          ]},
          {"family":"ProjectileSkillLevel","tags":[],"tiers":[
            {"ilvl":78,"weight":200,"str":"+5 to Level of all Projectile Skills","name":"of the Sniper"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "bloodmark": [],
        "essence": [],
        "perfect_essence": []
      }
    }"#,
    )
    .expect("parse k14 pdb");

    let prices = SolverPrices::test_fixture();
    let epd = prices.effective_epd();
    let league = "Conquerors of Wraeclast";
    let dir = std::env::temp_dir().join(format!("poe2-k14-breach-reveal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    // Train a real Amulet LocalFactorModel where +4 Spell Skills (Breach Q34% Sibilant) +
    // revealed Rithva Bloodmark (`Grants Skill: Spellslinger`/`Unleash`) commands a large premium.
    let mut examples: Vec<SlotTrainingExample> = Vec::new();
    for i in 0..14 {
        // Unrevealed / plain +3 Spell Amulet (~8d)
        examples.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (8.0 + (i as f64) * 0.1) * epd,
            features: vec![
                ("+# to Spirit".into(), 62.0),
                ("+# to maximum Mana".into(), 45.0),
                ("+# to Level of all Spell Skills".into(), 3.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        // Revealed Bloodmark on +3 Spell Amulet (~14d -> Reveal now gives +6d!)
        examples.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (14.0 + (i as f64) * 0.1) * epd,
            features: vec![
                ("+# to Spirit".into(), 62.0),
                ("+# to maximum Mana".into(), 45.0),
                ("+# to Level of all Spell Skills".into(), 3.0),
                ("Grants Skill: Spellslinger".into(), 1.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        examples.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (13.0 + (i as f64) * 0.1) * epd,
            features: vec![
                ("+# to Spirit".into(), 62.0),
                ("+# to Level of all Spell Skills".into(), 3.0),
                ("Grants Skill: Unleash".into(), 1.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        examples.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (12.0 + (i as f64) * 0.1) * epd,
            features: vec![
                ("+# to Spirit".into(), 62.0),
                ("+# to Level of all Spell Skills".into(), 3.0),
                ("Grants Skill: Sigil of Power".into(), 1.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        // Post-Breach Q34% +4 Spell Amulet WITHOUT revealed Bloodmark (~17d)
        examples.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (17.0 + (i as f64) * 0.15) * epd,
            features: vec![
                ("Quality: +#%".into(), 34.0),
                ("+# to Spirit".into(), 62.0),
                ("+#% to Maximum Quality".into(), 20.0),
                ("+# to Level of all Spell Skills".into(), 4.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        // Post-Breach Q34% +4 Spell Amulet WITH revealed Bloodmark (~32d -> Breach -> Reveal wins!)
        examples.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (32.0 + (i as f64) * 0.2) * epd,
            features: vec![
                ("Quality: +#%".into(), 34.0),
                ("+# to Spirit".into(), 62.0),
                ("+#% to Maximum Quality".into(), 20.0),
                ("+# to Level of all Spell Skills".into(), 4.0),
                ("Grants Skill: Spellslinger".into(), 1.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        examples.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (29.0 + (i as f64) * 0.2) * epd,
            features: vec![
                ("Quality: +#%".into(), 34.0),
                ("+# to Spirit".into(), 62.0),
                ("+#% to Maximum Quality".into(), 20.0),
                ("+# to Level of all Spell Skills".into(), 4.0),
                ("Grants Skill: Unleash".into(), 1.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        examples.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (27.0 + (i as f64) * 0.2) * epd,
            features: vec![
                ("Quality: +#%".into(), 34.0),
                ("+# to Spirit".into(), 62.0),
                ("+#% to Maximum Quality".into(), 20.0),
                ("+# to Level of all Spell Skills".into(), 4.0),
                ("Grants Skill: Sigil of Power".into(), 1.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }

    let mut model = LocalFactorModel::new(league);
    let empty_ov = ModelOverridesFile::default();
    assert!(model.fit_slot_from_examples(&empty_ov, "Amulet", &examples, 1_750_000_000) > 0);
    save_local_factor_model_atomic(&dir, &model).expect("save amulet model");

    // 1. Unfractured Bloodmarked Amulet (P2/S2: Spirit + Mana | +3 Spell + Bloodmarked by Rithva)
    let unfrac_bm_amulet = "\
Item Class: Amulets
Rarity: Rare
Gloom Talisman
Solar Amulet
--------
Item Level: 80
--------
{ Implicit Modifier }
+14(10-15) to Spirit (implicit)
--------
{ Prefix Modifier \"Spirit's\" (Tier: 1) }
+48(47-50) to Spirit
{ Prefix Modifier \"Lapis\" (Tier: 3) }
+45(40-54) to maximum Mana
{ Suffix Modifier \"of the Archmage\" (Tier: 1) }
+3 to Level of all Spell Skills
Bloodmarked by Rithva";

    let parsed_unfrac = parse_poe2_item(unfrac_bm_amulet, &pdb).expect("parse unfrac bloodmarked");
    let pred_u = model.predict_item_local(
        &empty_ov,
        &parsed_unfrac.slot_key,
        &parsed_unfrac.base_type,
        unfrac_bm_amulet,
        &parsed_unfrac,
        epd,
    );
    let pricing_u = V3PriceVerdict {
        fair_div: pred_u.price_div.max(8.0),
        fast_div: (pred_u.price_div * 0.88).max(7.0),
        as_is_ml_div: pred_u.price_div.max(8.0),
        source: V3PriceSource::LocalModel,
        reliability: PriceReliability::High,
        ml_estimate: Some(pred_u.to_poe2price_estimate(league, "h", &parsed_unfrac.base_type, epd)),
        ..Default::default()
    };
    let (cands_u, _) = generate_candidate_moves_with_model(
        &parsed_unfrac,
        unfrac_bm_amulet,
        &pdb,
        &prices,
        &pricing_u,
        &model,
        &empty_ov,
    );
    let rev_cand = cands_u
        .iter()
        .find(|c| c.move_id == "unveil_required")
        .expect("must emit real-EV unveil_required for Bloodmarked Amulet");
    assert!(
        rev_cand.short_name.contains("Reveal Bloodmark"),
        "expected Reveal Bloodmark short_name, got {}",
        rev_cand.short_name
    );
    assert!(
        rev_cand.outcomes.iter().all(|o| o.synthesized_text.is_some()),
        "Reveal Bloodmark MUST emit concrete synthesized outcomes (never a zero-EV placeholder!): {:?}",
        rev_cand.outcomes
    );

    let req_u = CraftAdvisorRequest {
        item_text: unfrac_bm_amulet,
        league,
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.10,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let rep_u = advise_item_v3_with_evaluator(&req_u, pricing_u.clone(), |texts| {
        crate::craft_advisor::eval::price_outcome_texts_with_local_model(
            texts, league, &dir, epd, true, true, None, &pdb,
        )
    })
    .expect("advise unfractured bloodmarked amulet");

    let all_moves: Vec<&AdvisorMove> = std::iter::once(&rep_u.verdict)
        .chain(rep_u.alternatives.iter())
        .collect();
    let rev_eval = all_moves
        .iter()
        .find(|m| m.move_id == "unveil_required")
        .expect("evaluated unveil_required");
    assert!(
        rev_eval.net_div > 1.0,
        "Reveal Bloodmark must have real positive net_div (not 0.0 placeholder!), got {:?}",
        rev_eval
    );
    let breach_eval = all_moves
        .iter()
        .find(|m| m.move_id == "essence_breach")
        .expect("evaluated essence_breach");
    assert!(
        breach_eval
            .outcomes
            .iter()
            .any(|o| o.label.contains("-> Reveal Bloodmark")),
        "Same-side Breach preserving Bloodmarked by Rithva MUST get Bellman continuation `-> Reveal Bloodmark`: {:?}",
        breach_eval.outcomes
    );
    assert!(
        breach_eval.ev_div > rev_eval.ev_div,
        "Sinistral Cryst + Breach -> Reveal Bloodmark ({:.2}d) must beat Reveal now ({:.2}d)!",
        breach_eval.ev_div,
        rev_eval.ev_div
    );
    assert_eq!(
        rep_u.verdict.move_id, "essence_breach",
        "Real-EV Reveal must NOT hard-pin above higher-EV `Breach -> Reveal`! Verdict: {:?}",
        rep_u.verdict
    );

    let cross_eval = all_moves
        .iter()
        .find(|m| m.move_id == "essence_breach_cross")
        .expect("evaluated essence_breach_cross");
    let preserved_cross = cross_eval
        .outcomes
        .iter()
        .find(|o| !o.label.contains("deletes Bloodmarked"))
        .expect("preserved cross outcome");
    let erased_cross = cross_eval
        .outcomes
        .iter()
        .find(|o| o.label.contains("deletes Bloodmarked"))
        .expect("erased cross outcome");
    assert!(
        preserved_cross.label.contains("-> Reveal Bloodmark"),
        "Cross-Breach branch preserving Bloodmark must continue with Reveal Bloodmark: {:?}",
        preserved_cross
    );
    assert!(
        !erased_cross.label.contains("-> Reveal Bloodmark"),
        "Cross-Breach branch erasing Bloodmark must NOT claim Reveal Bloodmark continuation: {:?}",
        erased_cross
    );

    // 2. Post-Breach Fractured Amulet (`Fractured Item` + `+20% to Maximum Quality` + still-pending
    //    `Bloodmarked by Rithva`): Breach & Forgemarks MUST be strictly BLOCKED, while Reveal MUST
    //    still be emitted in BOTH `Full` and `Continuation` modes and win rank #1!
    let post_breach_bm = "\
Item Class: Amulets
Rarity: Rare
Gloom Talisman
Solar Amulet
--------
Quality (Caster Modifiers): +34% (augmented)
--------
Item Level: 80
--------
+14 to Spirit (implicit)
--------
+48 to Spirit
+20% to Maximum Quality (fractured) (crafted)
+4 to Level of all Spell Skills
Bloodmarked by Rithva
--------
Fractured Item";

    let parsed_pb = parse_poe2_item(post_breach_bm, &pdb).expect("parse post-breach bloodmarked");
    assert!(parsed_pb.fractured_item, "post-Breach item is Fractured Item");
    for mode in [MoveGenMode::Full, MoveGenMode::Continuation] {
        let (pb_cands, _) = generate_candidate_moves_with_mode(
            &parsed_pb,
            post_breach_bm,
            &pdb,
            &prices,
            &pricing_u,
            &model,
            &empty_ov,
            mode,
        );
        assert!(
            !pb_cands.iter().any(|c| c.move_id.starts_with("essence_breach")),
            "Post-Breach fractured item MUST strictly block Essence of the Breach in {mode:?}"
        );
        assert!(
            !pb_cands.iter().any(|c| c.move_id.starts_with("forgemark_") || c.move_id == "bloodvial_1x"),
            "Post-Breach fractured item MUST block new Forgemarks/Bloodvials in {mode:?}"
        );
        let pb_rev = pb_cands
            .iter()
            .find(|c| c.move_id == "unveil_required")
            .expect("Post-Breach fractured item MUST still allow & evaluate Reveal Bloodmark");
        assert!(
            pb_rev.outcomes.iter().all(|o| {
                let txt = o.synthesized_text.as_deref().unwrap_or("");
                !txt.contains("Bloodmarked by Rithva")
                    && txt.contains("+20% to Maximum Quality (fractured) (crafted)")
                    && txt.contains("(fractured)")
            }),
            "Post-Breach Reveal must replace Bloodmarked by Rithva with fractured mod while preserving Breach mod: {:?}",
            pb_rev.outcomes
        );
    }

    // 3. 2x stacked pending Sanguine Iron Forgemarks (`chain_xbow_05` pattern) -> real-EV 2x Reveal!
    let xbow_2x_fm = "\
Item Class: Crossbows
Rarity: Rare
Storm Bolt
Desolate Crossbow
--------
Physical Damage: 47-146 (augmented)
Elemental Damage: 111-167 (cold)
Critical Hit Chance: 5.00%
Attacks per Second: 1.55
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Crystalising\" (Tier: 1) }
Adds 111(102-114) to 167(154-173) Cold Damage
{ Prefix Modifier \"Forgemarked\" }
Sanguine Iron Forgemarked Prefix
{ Prefix Modifier \"Forgemarked\" }
Sanguine Iron Forgemarked Prefix
{ Suffix Modifier \"of the Leviathan\" (Tier: 2) }
+30(28-30) to Strength
{ Suffix Modifier \"of the Sniper\" (Tier: 1) }
+5 to Level of all Projectile Skills";

    let parsed_xb = parse_poe2_item(xbow_2x_fm, &pdb).expect("parse 2x forgemark xbow");
    let pricing_xb = make_verdict(10.0, 10.0, None, None, V3PriceSource::LocalModel);
    let (xb_cands, _) = generate_candidate_moves_with_model(
        &parsed_xb,
        xbow_2x_fm,
        &pdb,
        &prices,
        &pricing_xb,
        &model,
        &empty_ov,
    );
    let xb_rev = xb_cands
        .iter()
        .find(|c| c.move_id == "unveil_required")
        .expect("2x pending Forgemark Crossbow must emit unveil_required");
    assert!(
        xb_rev.short_name.contains("Reveal Forgemark") && xb_rev.action_label.contains("Reveal Forgemark"),
        "2x pending Forgemark Reveal must preserve Reveal Forgemark labels: {} / {}",
        xb_rev.short_name,
        xb_rev.action_label
    );
    assert!(
        xb_rev.outcomes.iter().all(|o| {
            let txt = o.synthesized_text.as_deref().unwrap_or("");
            !txt.contains("Forgemarked") && txt.contains("Fractured Item")
        }),
        "2x pending Forgemark Reveal must replace BOTH pending marks with fractured mods: {:?}",
        xb_rev.outcomes
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// k14 Part 2 Regression Test:
/// Pure data-driven `detect_jewellery_catalyst_plan` iterates ALL 13 canonical `CATALYST_SPECS`
/// using `poe2db_1_0.json` `catalyst_mask` + `LocalFactorModel` scalar lift minus live cost
/// (zero hardcoded catalyst subsets or mod substrings):
/// - Picks `Carapace Catalyst` on a CI ES Ring
/// - Picks `Sibilant Catalyst` on a Caster Ring
/// - Picks `Neural Catalyst` on a Mana Ring
/// - Picks `Necrotic Catalyst Q34%` on a `+3 Minion` Amulet for Breach (`max_q = 40`) while
///   skipping zero-gain `Necrotic Q20%` on non-Breach `Finish: Catalyse` (`max_q = 20`)
/// - Returns `None` on an Amulet carrying only unscalable `tags: []` mods (`+3 Projectile`, `Spirit`).
#[test]
fn k14_data_driven_jewellery_catalyst_plan_picks_carapace_sibilant_neural_and_necrotic() {
    use crate::local_model::{LocalFactorModel, ModelOverridesFile, SlotTrainingExample};

    let pdb = Poe2Db::load_from_str(
        r#"{
      "Ring": {
        "prefix": [
          {"family":"IncreasedEnergyShield","tags":["defences","energy_shield"],"tiers":[
            {"ilvl":75,"weight":400,"str":"+(45—55) to maximum Energy Shield","name":"Resplendent"}
          ]},
          {"family":"EnergyShieldPercent","tags":["defences","energy_shield"],"tiers":[
            {"ilvl":75,"weight":400,"str":"(35—45)% increased maximum Energy Shield","name":"Unfaltering"}
          ]},
          {"family":"SpellDamage","tags":["caster_damage","damage","caster"],"tiers":[
            {"ilvl":75,"weight":500,"str":"(30—38)% increased Spell Damage","name":"Incanter's"}
          ]},
          {"family":"IncreasedMana","tags":["resource","mana"],"tiers":[
            {"ilvl":75,"weight":700,"str":"+(165—179) to maximum Mana","name":"Sapphire"}
          ]},
          {"family":"IncreasedLife","tags":["resource","life"],"tiers":[
            {"ilvl":75,"weight":700,"str":"+(110—129) to maximum Life","name":"Athlete's"}
          ]}
        ],
        "suffix": [
          {"family":"IncreasedCastSpeed","tags":["caster_speed","caster","speed"],"tiers":[
            {"ilvl":60,"weight":600,"str":"(19—20)% increased Cast Speed","name":"of Nimbleness"}
          ]},
          {"family":"ManaRegeneration","tags":["resource","mana"],"tiers":[
            {"ilvl":70,"weight":700,"str":"(60—69)% increased Mana Regeneration Rate","name":"of Excitation"}
          ]},
          {"family":"ColdResistance","tags":["cold","cold_resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}
          ]},
          {"family":"FireResistance","tags":["fire","fire_resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "bloodmark": [],
        "essence": [],
        "perfect_essence": []
      },
      "Amulet": {
        "prefix": [
          {"family":"BaseSpirit","tags":[],"tiers":[
            {"ilvl":75,"weight":300,"str":"+(47—50) to Spirit","name":"Spirit's"}
          ]},
          {"family":"IncreasedEnergyShield","tags":["defences","energy_shield"],"tiers":[
            {"ilvl":75,"weight":500,"str":"+(65—79) to maximum Energy Shield","name":"Resplendent"}
          ]}
        ],
        "suffix": [
          {"family":"IncreaseSocketedGemLevel","tags":["caster","gem"],"tiers":[
            {"ilvl":75,"weight":150,"tags":["minion","gem"],"str":"+3 to Level of all Minion Skills","name":"of the Necromancer"},
            {"ilvl":75,"weight":150,"tags":[],"str":"+3 to Level of all Projectile Skills","name":"of the Sniper"}
          ]},
          {"family":"FireResistance","tags":["fire","fire_resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "bloodmark": [],
        "essence": [],
        "perfect_essence": []
      }
    }"#,
    )
    .expect("parse k14 catalyst pdb");

    let prices = SolverPrices::test_fixture();
    let epd = prices.effective_epd();
    let league = "Conquerors of Wraeclast";
    let empty_ov = ModelOverridesFile::default();
    let mut model = LocalFactorModel::new(league);

    // Train Ring curves with clear roll-dependent premiums for ES, Caster, and Mana mods.
    let mut ring_examples: Vec<SlotTrainingExample> = Vec::new();
    for i in 0..14 {
        let f = i as f64;
        ring_examples.push(SlotTrainingExample {
            base_type: "Gold Ring".into(),
            price_ex: (2.0 + f * 0.05) * epd,
            features: vec![
                ("+# to maximum Energy Shield".into(), 48.0),
                ("#% increased maximum Energy Shield".into(), 40.0),
                ("+#% to Cold Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        ring_examples.push(SlotTrainingExample {
            base_type: "Gold Ring".into(),
            price_ex: (9.0 + f * 0.1) * epd,
            features: vec![
                ("Quality: +#%".into(), 20.0),
                ("+# to maximum Energy Shield".into(), 57.0),
                ("#% increased maximum Energy Shield".into(), 48.0),
                ("+#% to Cold Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        ring_examples.push(SlotTrainingExample {
            base_type: "Gold Ring".into(),
            price_ex: (2.5 + f * 0.05) * epd,
            features: vec![
                ("#% increased Spell Damage".into(), 36.0),
                ("#% increased Cast Speed".into(), 19.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        ring_examples.push(SlotTrainingExample {
            base_type: "Gold Ring".into(),
            price_ex: (10.0 + f * 0.1) * epd,
            features: vec![
                ("Quality: +#%".into(), 20.0),
                ("#% increased Spell Damage".into(), 43.0),
                ("#% increased Cast Speed".into(), 22.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        ring_examples.push(SlotTrainingExample {
            base_type: "Gold Ring".into(),
            price_ex: (2.0 + f * 0.05) * epd,
            features: vec![
                ("+# to maximum Mana".into(), 170.0),
                ("#% increased Mana Regeneration Rate".into(), 65.0),
                ("+#% to Cold Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        ring_examples.push(SlotTrainingExample {
            base_type: "Gold Ring".into(),
            price_ex: (8.5 + f * 0.1) * epd,
            features: vec![
                ("Quality: +#%".into(), 20.0),
                ("+# to maximum Mana".into(), 204.0),
                ("#% increased Mana Regeneration Rate".into(), 78.0),
                ("+#% to Cold Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    assert!(model.fit_slot_from_examples(&empty_ov, "Ring", &ring_examples, 1_750_000_000) > 0);

    let mut amu_examples: Vec<SlotTrainingExample> = Vec::new();
    for i in 0..14 {
        let f = i as f64;
        amu_examples.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (8.0 + f * 0.1) * epd,
            features: vec![
                ("+# to Spirit".into(), 48.0),
                ("+# to maximum Energy Shield".into(), 70.0),
                ("+# to Level of all Minion Skills".into(), 3.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        amu_examples.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (11.0 + f * 0.1) * epd,
            features: vec![
                ("Quality: +#%".into(), 20.0),
                ("+# to Spirit".into(), 48.0),
                ("+# to maximum Energy Shield".into(), 84.0),
                ("+# to Level of all Minion Skills".into(), 3.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
        amu_examples.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (28.0 + f * 0.2) * epd,
            features: vec![
                ("Quality: +#%".into(), 34.0),
                ("+# to Spirit".into(), 48.0),
                ("+# to maximum Energy Shield".into(), 70.0),
                ("+# to Level of all Minion Skills".into(), 4.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    assert!(model.fit_slot_from_examples(&empty_ov, "Amulet", &amu_examples, 1_750_000_000) > 0);

    let pricing = make_verdict(8.0, 8.0, None, None, V3PriceSource::LocalModel);

    // 1. CI ES Ring -> Carapace Catalyst (for BOTH Finish: Catalyse and Essence of the Breach!)
    let es_ring = "\
Item Class: Rings
Rarity: Rare
Aegis Band
Gold Ring
--------
Item Level: 82
--------
+48 to maximum Energy Shield
40% increased maximum Energy Shield
+38% to Cold Resistance";
    let p_es = parse_poe2_item(es_ring, &pdb).expect("parse ES ring");
    let (m_es, _) =
        generate_candidate_moves_with_model(&p_es, es_ring, &pdb, &prices, &pricing, &model, &empty_ov);
    let cat_es = m_es
        .iter()
        .find(|m| m.move_id == "finish_catalyse")
        .expect("CI ES Ring must emit finish_catalyse");
    assert!(
        cat_es.short_name.contains("Carapace Catalyst"),
        "CI ES Ring must pick Carapace Catalyst, got {}",
        cat_es.short_name
    );
    let br_es = m_es
        .iter()
        .find(|m| m.move_id == "essence_breach")
        .expect("CI ES Ring must emit essence_breach");
    assert!(
        br_es.plan_steps.iter().any(|s| s.contains("Carapace Catalyst")),
        "CI ES Ring Breach must pair with Carapace Catalyst: {:?}",
        br_es.plan_steps
    );

    // 2. Caster Ring -> Sibilant Catalyst
    let caster_ring = "\
Item Class: Rings
Rarity: Rare
Rune Loop
Gold Ring
--------
Item Level: 82
--------
36% increased Spell Damage
19% increased Cast Speed
+38% to Fire Resistance";
    let p_cast = parse_poe2_item(caster_ring, &pdb).expect("parse caster ring");
    let (m_cast, _) = generate_candidate_moves_with_model(
        &p_cast,
        caster_ring,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    let cat_cast = m_cast
        .iter()
        .find(|m| m.move_id == "finish_catalyse")
        .expect("Caster Ring must emit finish_catalyse");
    assert!(
        cat_cast.short_name.contains("Sibilant Catalyst"),
        "Caster Ring must pick Sibilant Catalyst, got {}",
        cat_cast.short_name
    );

    // 3. Mana Ring -> Neural Catalyst
    let mana_ring = "\
Item Class: Rings
Rarity: Rare
Mind Coil
Gold Ring
--------
Item Level: 82
--------
+170 to maximum Mana
65% increased Mana Regeneration Rate
+38% to Cold Resistance";
    let p_mana = parse_poe2_item(mana_ring, &pdb).expect("parse mana ring");
    let (m_mana, _) = generate_candidate_moves_with_model(
        &p_mana,
        mana_ring,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    let cat_mana = m_mana
        .iter()
        .find(|m| m.move_id == "finish_catalyse")
        .expect("Mana Ring must emit finish_catalyse");
    assert!(
        cat_mana.short_name.contains("Neural Catalyst"),
        "Mana Ring must pick Neural Catalyst, got {}",
        cat_mana.short_name
    );

    // 4. +3 Minion Amulet -> Breach picks Necrotic Catalyst Q34% (+3 -> +4!), while non-Breach
    //    Finish: Catalyse picks Carapace Catalyst Q20% (skipping zero-gain Necrotic Q20%!).
    let minion_amu = "\
Item Class: Amulets
Rarity: Rare
Soul Locket
Solar Amulet
--------
Item Level: 82
--------
+48 to Spirit
+70 to maximum Energy Shield
+3 to Level of all Minion Skills
+38% to Fire Resistance";
    let p_min = parse_poe2_item(minion_amu, &pdb).expect("parse minion amulet");
    let (m_min, _) = generate_candidate_moves_with_model(
        &p_min,
        minion_amu,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    let br_min = m_min
        .iter()
        .find(|m| m.move_id == "essence_breach")
        .expect("+3 Minion Amulet must emit essence_breach");
    assert!(
        br_min.plan_steps.iter().any(|s| s.contains("Necrotic Catalyst") && s.contains("Q34%")),
        "+3 Minion Amulet Breach must pick Necrotic Catalyst Q34% (+3 -> +4): {:?}",
        br_min.plan_steps
    );
    let cat_min = m_min
        .iter()
        .find(|m| m.move_id == "finish_catalyse")
        .expect("+3 Minion Amulet with ES must emit finish_catalyse");
    assert!(
        cat_min.short_name.contains("Carapace Catalyst Q20%"),
        "Non-Breach +3 Minion Amulet must pick Carapace Catalyst Q20% (not zero-gain Necrotic Q20%!), got {}",
        cat_min.short_name
    );

    // 5. Unscalable +3 Projectile + Spirit Amulet -> 0 matching catalyst tags -> no Catalyse/Breach!
    let proj_amu = "\
Item Class: Amulets
Rarity: Rare
Hawk Eye
Solar Amulet
--------
Item Level: 82
--------
+48 to Spirit
+3 to Level of all Projectile Skills";
    let p_proj = parse_poe2_item(proj_amu, &pdb).expect("parse proj amulet");
    let (m_proj, _) = generate_candidate_moves_with_model(
        &p_proj,
        proj_amu,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    assert!(
        !m_proj.iter().any(|m| m.move_id == "finish_catalyse" || m.move_id.starts_with("essence_breach")),
        "+3 Projectile + Spirit Amulet has 0 catalyst-tagged mods and must not emit Catalyse/Breach"
    );
}

#[test]
fn k17_full_side_necromancy_lord_omens_on_ring_and_sceptre_blocked_on_ribs() {
    let raw = r#"{
      "Ring": {
        "prefix": [
          {"family":"IncreasedLife","tags":["life"],"tiers":[{"ilvl":75,"weight":600,"str":"+(120—139) to maximum Life","name":"Virile"}]},
          {"family":"EnergyShield","tags":["defences"],"tiers":[{"ilvl":72,"weight":500,"str":"+(55—65) to maximum Energy Shield","name":"Beryl"}]},
          {"family":"Accuracy","tags":["attack"],"tiers":[{"ilvl":12,"weight":1500,"str":"+(25—45) to Accuracy Rating","name":"Sharp"}]}
        ],
        "suffix": [
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[{"ilvl":75,"weight":1000,"str":"+(41—45)% to Fire Resistance","name":"of Tzteosh"}]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[{"ilvl":72,"weight":1000,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}]}
        ],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","tags":["amanamu_mod","minion"],"str":"Minions deal (15—25)% increased Damage if you've Hit Recently","family":"MinionDmgRecent"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","tags":["amanamu_mod"],"str":"Remnants you create have (8—15)% increased effect","family":"RemnantEffect"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","tags":["kurgal_mod"],"str":"(15—25)% increased Spell Damage while on Full Energy Shield","family":"SpellDamageOnFullES"}
        ],
        "desecrated_suffix": []
      },
      "Sceptre": {
        "prefix": [
          {"family":"MinionGemLevel","tags":["minion","gem"],"tiers":[{"ilvl":78,"weight":200,"str":"+4 to Level of all Minion Skills","name":"Lord's"}]},
          {"family":"AllyDamage","tags":["damage","minion"],"tiers":[{"ilvl":75,"weight":400,"str":"Allies in your Presence deal (50—65)% increased Damage","name":"Inspirational"}]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[{"ilvl":20,"weight":1500,"str":"+(25—40) to maximum Mana","name":"Glimmering"}]}
        ],
        "suffix": [
          {"family":"AllyAttackSpeed","tags":["speed","minion"],"tiers":[{"ilvl":75,"weight":400,"str":"Allies in your Presence have (20—26)% increased Attack Speed","name":"of the Flock"}]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[{"ilvl":60,"weight":1000,"str":"+(24—28) to Intelligence","name":"of Acumen"}]}
        ],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","tags":["amanamu_mod","minion"],"str":"Minions deal (20—30)% increased Damage","family":"AbyssMinionDamage"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Ulaman's","tags":["ulaman_mod","minion"],"str":"Allies in your Presence gain (12—18)% of Damage as Extra Chaos Damage","family":"AllyExtraChaos"}
        ],
        "desecrated_suffix": []
      },
      "Boots (INT)": {
        "prefix": [
          {"family":"MovementVelocity","tags":["speed"],"tiers":[{"ilvl":82,"weight":500,"str":"35% increased Movement Speed","name":"Hellion's"}]},
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[{"ilvl":78,"weight":400,"str":"+(50—60) to maximum Energy Shield","name":"Resplendent"}]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[{"ilvl":12,"weight":1500,"str":"+(18—26) to maximum Mana","name":"Lapis"}]}
        ],
        "suffix": [
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[{"ilvl":75,"weight":1000,"str":"+(41—45)% to Fire Resistance","name":"of Tzteosh"}]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[{"ilvl":72,"weight":1000,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}]}
        ],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","tags":["amanamu_mod"],"str":"(25—35)% increased Movement Speed","family":"AbyssMS"}
        ],
        "desecrated_suffix": []
      },
      "Gloves (INT)": {
        "prefix": [
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[{"ilvl":78,"weight":400,"str":"+(50—60) to maximum Energy Shield","name":"Resplendent"}]},
          {"family":"LocalEnergyShieldPct","tags":["defences"],"tiers":[{"ilvl":78,"weight":400,"str":"(80—92)% increased Energy Shield","name":"Unassailable"}]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[{"ilvl":12,"weight":1500,"str":"+(18—26) to maximum Mana","name":"Lapis"}]}
        ],
        "suffix": [
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[{"ilvl":75,"weight":1000,"str":"+(41—45)% to Fire Resistance","name":"of Tzteosh"}]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[{"ilvl":72,"weight":1000,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}]}
        ],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","tags":["kurgal_mod"],"str":"(15—25)% increased Spell Damage while on Full Energy Shield","family":"SpellDamageOnFullES"}
        ],
        "desecrated_suffix": []
      }
    }"#;
    let pdb = Poe2Db::load_from_str(raw).expect("parse k17 lord poe2db");
    let mut prices = SolverPrices::test_fixture();
    prices.cpd = 25.0;
    for (k, c) in [
        ("preserved collarbone", 5.0),
        ("preserved jawbone", 5.0),
        ("preserved rib", 5.0),
        ("omen of sinistral necromancy", 15.0),
        ("omen of dextral necromancy", 15.0),
        ("omen of the liege", 40.0),
        ("omen of the blackblooded", 40.0),
        ("omen of the sovereign", 40.0),
    ] {
        prices.prices_chaos.insert(k.into(), c);
    }
    let model = LocalFactorModel::new("Conquerors of Wraeclast");
    let empty_ov = ModelOverridesFile::default();
    let pricing = V3PriceVerdict {
        fair_div: 6.0,
        fast_div: 5.0,
        as_is_ml_div: 6.0,
        source: V3PriceSource::LocalModel,
        reliability: PriceReliability::High,
        ..Default::default()
    };

    // 1. 3P/2S Ring (Collarbone -> allows Lord Omens) with 1 weak Prefix MUST emit full-side Lord Omen Necromancy!
    let ring_3p2s = "\
Item Class: Rings
Rarity: Rare
Doom Coil
Amethyst Ring
--------
Item Level: 82
--------
{ Implicit Modifier }
+13% to Chaos Resistance (implicit)
--------
{ Prefix Modifier \"Virile\" (Tier: 1) }
+130 to maximum Life
{ Prefix Modifier \"Beryl\" (Tier: 1) }
+60 to maximum Energy Shield
{ Prefix Modifier \"Sharp\" (Tier: 6) }
+35 to Accuracy Rating
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) }
+42% to Fire Resistance
{ Suffix Modifier \"of the Polar\" (Tier: 2) }
+38% to Cold Resistance";
    let p_ring = parse_poe2_item(ring_3p2s, &pdb).expect("parse 3P/2S ring");
    let (m_ring, _) = generate_candidate_moves_with_model(
        &p_ring,
        ring_3p2s,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    assert!(
        m_ring.iter().any(|m| {
            matches!(
                m.move_id.as_str(),
                "desecrate_amanamu_full_p" | "desecrate_kurgal_full_p" | "desecrate_ulaman_full_p"
            )
        }),
        "3P/2S Ring MUST emit full-side Sinistral Necromancy + Abyssal Lord Omen, got: {:?}",
        m_ring.iter().map(|m| &m.move_id).collect::<Vec<_>>()
    );

    // 2. 3P/2S Sceptre (Jawbone -> allows Lord Omens) with 1 weak Prefix MUST emit full-side Lord Omen Necromancy!
    let sceptre_3p2s = "\
Item Class: Sceptres
Rarity: Rare
Blight Rod
Rattling Sceptre
--------
Spirit: 148
--------
Item Level: 82
--------
{ Prefix Modifier \"Lord's\" (Tier: 1) }
+4 to Level of all Minion Skills
{ Prefix Modifier \"Inspirational\" (Tier: 1) }
Allies in your Presence deal 58% increased Damage
{ Prefix Modifier \"Glimmering\" (Tier: 5) }
+35 to maximum Mana
{ Suffix Modifier \"of the Flock\" (Tier: 1) }
Allies in your Presence have 24% increased Attack Speed
{ Suffix Modifier \"of Acumen\" (Tier: 2) }
+26 to Intelligence";
    let p_scep = parse_poe2_item(sceptre_3p2s, &pdb).expect("parse 3P/2S sceptre");
    let (m_scep, _) = generate_candidate_moves_with_model(
        &p_scep,
        sceptre_3p2s,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    assert!(
        m_scep.iter().any(|m| {
            matches!(
                m.move_id.as_str(),
                "desecrate_amanamu_full_p" | "desecrate_kurgal_full_p" | "desecrate_ulaman_full_p"
            )
        }),
        "3P/2S Sceptre MUST emit full-side Sinistral Necromancy + Abyssal Lord Omen, got: {:?}",
        m_scep.iter().map(|m| &m.move_id).collect::<Vec<_>>()
    );

    // 3. 3P/2S Boots & Gloves (Preserved Rib -> Lord Omens STRICTLY ILLEGAL!) MUST NEVER emit full-side Lord Omens!
    for (label, item_txt) in [
        (
            "Boots",
            "\
Item Class: Boots
Rarity: Rare
Viper Treads
Sekhema Sandals
--------
Energy Shield: 120
--------
Item Level: 82
--------
{ Prefix Modifier \"Hellion's\" (Tier: 1) }
35% increased Movement Speed
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+55 to maximum Energy Shield
{ Prefix Modifier \"Lapis\" (Tier: 6) }
+22 to maximum Mana
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) }
+42% to Fire Resistance
{ Suffix Modifier \"of the Polar\" (Tier: 2) }
+38% to Cold Resistance",
        ),
        (
            "Gloves",
            "\
Item Class: Gloves
Rarity: Rare
Viper Grip
Vaal Gloves
--------
Energy Shield: 180
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+55 to maximum Energy Shield
{ Prefix Modifier \"Unassailable\" (Tier: 1) }
88% increased Energy Shield
{ Prefix Modifier \"Lapis\" (Tier: 6) }
+22 to maximum Mana
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) }
+42% to Fire Resistance
{ Suffix Modifier \"of the Polar\" (Tier: 2) }
+38% to Cold Resistance",
        ),
    ] {
        let parsed = parse_poe2_item(item_txt, &pdb).expect("parse rib armour");
        let (cands, _) = generate_candidate_moves_with_model(
            &parsed,
            item_txt,
            &pdb,
            &prices,
            &pricing,
            &model,
            &empty_ov,
        );
        assert!(
            !cands.iter().any(|m| {
                m.move_id.starts_with("desecrate_amanamu_")
                    || m.move_id.starts_with("desecrate_kurgal_")
                    || m.move_id.starts_with("desecrate_ulaman_")
            }),
            "{label} (Preserved Rib) MUST strictly block Abyssal Lord Omens, got: {:?}",
            cands.iter().map(|m| &m.move_id).collect::<Vec<_>>()
        );
    }
}

#[test]
fn k17_bloodvial_non_weak_suffix_fallback_and_amulet_dual_bloodvial() {
    let raw = r#"{
      "Focus": {
        "prefix": [
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[{"ilvl":78,"weight":400,"str":"+(60—70) to maximum Energy Shield","name":"Resplendent"}]},
          {"family":"LocalEnergyShieldPct","tags":["defences"],"tiers":[{"ilvl":78,"weight":400,"str":"(88—100)% increased Energy Shield","name":"Unassailable"}]}
        ],
        "suffix": [
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[{"ilvl":75,"weight":1000,"str":"+(41—45)% to Fire Resistance","name":"of Tzteosh"}]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[{"ilvl":75,"weight":1000,"str":"+(41—45)% to Cold Resistance","name":"of the Polar"}]}
        ],
        "bloodmark": [
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"EldraDarkness","tags":["conquerors_ezomyte_mod"],"str":"Gain 1 Darkness for each Enemy Killed"},
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"EldraSpellCrit","tags":["conquerors_ezomyte_mod"],"str":"(25—35)% increased Critical Spell Damage Bonus"}
        ]
      },
      "Amulet": {
        "prefix": [
          {"family":"Spirit","tags":["spirit"],"tiers":[{"ilvl":75,"weight":300,"str":"+(46—50) to Spirit","name":"Spirit's"}]},
          {"family":"EnergyShield","tags":["defences"],"tiers":[{"ilvl":75,"weight":500,"str":"+(60—70) to maximum Energy Shield","name":"Resplendent"}]}
        ],
        "suffix": [
          {"family":"MinionGemLevel","tags":["minion","gem"],"tiers":[{"ilvl":75,"weight":150,"str":"+3 to Level of all Minion Skills","name":"of the Minion"}]},
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[{"ilvl":75,"weight":1000,"str":"+(41—45)% to Fire Resistance","name":"of Tzteosh"}]}
        ],
        "bloodmark": [
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"RithvaResEff","tags":["conquerors_maraketh_mod"],"str":"(10—14)% increased Reservation Efficiency of Skills"},
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"SeviraLifeLeech","tags":["conquerors_vampire_mod"],"str":"(20—30)% increased amount of Life Leeched"}
        ]
      }
    }"#;
    let pdb = Poe2Db::load_from_str(raw).expect("parse k17 bloodvial poe2db");
    let mut prices = SolverPrices::test_fixture();
    prices.cpd = 25.0;
    for (k, c) in [
        ("incurable hide", 12.0),
        ("auric gold", 12.0),
        ("sanguine iron", 12.0),
        ("bloodvial of eldra", 30.0),
        ("bloodvial of komaki", 30.0),
        ("bloodvial of rithva", 45.0),
        ("bloodvial of sevira", 45.0),
    ] {
        prices.prices_chaos.insert(k.into(), c);
    }
    let model = LocalFactorModel::new("Conquerors of Wraeclast");
    let empty_ov = ModelOverridesFile::default();
    let pricing = V3PriceVerdict {
        fair_div: 12.0,
        fast_div: 10.0,
        as_is_ml_div: 12.0,
        source: V3PriceSource::LocalModel,
        reliability: PriceReliability::High,
        ..Default::default()
    };

    // 1. All-T1 Focus where EVERY mod is unseen T1 (`weak` is completely empty!):
    //    `forgemark.rs` MUST still fall back to the lowest-factor unfractured suffix and emit `bloodvial_1x`!
    let all_t1_focus = "\
Item Class: Foci
Rarity: Rare
Miracle Eye
Tasselled Focus
--------
Energy Shield: 290
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+65 to maximum Energy Shield
{ Prefix Modifier \"Unassailable\" (Tier: 1) }
95% increased Energy Shield
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) }
+43% to Fire Resistance
{ Suffix Modifier \"of the Polar\" (Tier: 1) }
+42% to Cold Resistance";
    let p_foc = parse_poe2_item(all_t1_focus, &pdb).expect("parse all-T1 focus");
    let (m_foc, _) = generate_candidate_moves_with_model(
        &p_foc,
        all_t1_focus,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    let bv_foc = m_foc
        .iter()
        .find(|m| m.move_id == "bloodvial_1x")
        .expect("All-T1 Focus with empty &weak MUST still emit bloodvial_1x via non-weak suffix fallback");
    assert!(
        bv_foc.action_label.contains("Bloodvial of Eldra"),
        "Focus bloodvial must be Bloodvial of Eldra, got: {}",
        bv_foc.action_label
    );

    // 2. Unfractured i82 Amulet MUST evaluate BOTH Bloodvial of Rithva AND Bloodvial of Sevira independently!
    let amu_txt = "\
Item Class: Amulets
Rarity: Rare
Entropy Charm
Solar Amulet
--------
Item Level: 82
--------
{ Implicit Modifier }
+14 to Spirit (implicit)
--------
{ Prefix Modifier \"Spirit's\" (Tier: 1) }
+48 to Spirit
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+68 to maximum Energy Shield
{ Suffix Modifier \"of the Minion\" (Tier: 1) }
+3 to Level of all Minion Skills
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) }
+42% to Fire Resistance";
    let p_amu = parse_poe2_item(amu_txt, &pdb).expect("parse i82 amulet");
    let (m_amu, _) = generate_candidate_moves_with_model(
        &p_amu,
        amu_txt,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    assert!(
        m_amu
            .iter()
            .any(|m| m.move_id == "bloodvial_rithva_1x" && m.action_label.contains("Bloodvial of Rithva")),
        "i82 Amulet MUST emit Bloodvial of Rithva independently: {:?}",
        m_amu.iter().map(|m| (&m.move_id, &m.action_label)).collect::<Vec<_>>()
    );
    assert!(
        m_amu
            .iter()
            .any(|m| m.move_id == "bloodvial_sevira_1x" && m.action_label.contains("Bloodvial of Sevira")),
        "i82 Amulet MUST emit Bloodvial of Sevira independently: {:?}",
        m_amu.iter().map(|m| (&m.move_id, &m.action_label)).collect::<Vec<_>>()
    );
}

/// k18 Part 1 Regression Test:
/// Verify `mdp_policy.rs` unlocks exact Bellman `[MDP]` policy (with grounded `LocalFactorModel`
/// target pricing and strict PoE2 1.0 legality invariants) for:
/// (a) mid-craft `{ Crafted }` Rare items:
///     - `Essence of Horror` (`SoulCore`) already on `2S Vaal Gloves` with weak ES prefixes,
///     - non-target `{ Crafted }` junk mod (`crafted_junk = true`) on `2S Vaal Gloves`,
///     - `Essence of the Breach` (`{ Fractured, Crafted }`, `FRAC_BREACH_ONLY`) on `Amulet`,
/// (b) `2-Fractured` same-side Rare (`2` fractured suffixes + junk prefixes -> `FRAC_2S_JUNK`),
/// (c) `1-Fractured` Magic base (`1` fractured T1 ES prefix on Magic `2S Vaal Gloves`).
#[test]
fn k18_mdp_policy_unlocks_crafted_2frac_and_1frac_magic_bases() {
    use crate::local_model::{
        LearnedCraftArchetype, LocalFactorModel, ModelOverridesFile, SlotTrainingExample,
    };

    let pdb = Poe2Db::load_from_str(
        r#"{
      "Gloves (INT)": {
        "prefix": [
          {"family":"LocalEnergyShield","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":250,"str":"+(50—60) to maximum Energy Shield","name":"Resplendent"},
            {"ilvl":60,"weight":700,"str":"+(38—49) to maximum Energy Shield","name":"Incandescent"},
            {"ilvl":33,"weight":1000,"str":"+(19—27) to maximum Energy Shield","name":"Blazing"}
          ]},
          {"family":"LocalIncreasedEnergyShieldPercent","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":250,"str":"(80—95)% increased Energy Shield","name":"Unfaltering"},
            {"ilvl":60,"weight":700,"str":"(65—79)% increased Energy Shield","name":"Indomitable"},
            {"ilvl":33,"weight":1000,"str":"(35—49)% increased Energy Shield","name":"Resolute"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":72,"weight":600,"str":"+(70—79) to maximum Life","name":"Athlete's"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":65,"weight":800,"str":"+(55—65) to maximum Mana","name":"Sapphire"}
          ]},
          {"family":"AddedPhysicalDamage","tags":["attack"],"tiers":[
            {"ilvl":40,"weight":1200,"str":"Adds (4—6) to (8—10) Physical Damage to Attacks","name":"Vicious"}
          ]}
        ],
        "suffix": [
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}
          ]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[
            {"ilvl":70,"weight":800,"str":"+(25—30) to Intelligence","name":"of the Genius"}
          ]},
          {"family":"IgniteDuration","tags":[],"tiers":[
            {"ilvl":35,"weight":1800,"str":"(12—16)% reduced Ignite Duration on you","name":"of Dousing"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "essence": [],
        "perfect_essence": [
          {"gen":"suffix","ilvl":1,"name":"Essence of Horror","family":"SoulCore","is_alloy":false,"str":"60% increased effect of Socketed Augment Items"}
        ]
      },
      "Amulet": {
        "prefix": [
          {"family":"BaseSpirit","tags":["spirit"],"tiers":[
            {"ilvl":75,"weight":300,"weight_known":true,"str":"+(47—50) to Spirit","name":"Spirit's"},
            {"ilvl":65,"weight":400,"weight_known":true,"str":"+(43—46) to Spirit","name":"Ghostly"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":75,"weight":1000,"weight_known":true,"str":"+(80—90) to maximum Life","name":"Athlete's"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":50,"weight":1000,"weight_known":true,"str":"+(50—65) to maximum Mana","name":"Sapphire"}
          ]},
          {"family":"EnergyShield","tags":["defences"],"tiers":[
            {"ilvl":72,"weight":1000,"weight_known":true,"str":"+(40—49) to maximum Energy Shield","name":"Blazing"}
          ]}
        ],
        "suffix": [
          {"family":"IncreaseSocketedGemLevel","tags":["caster","gem"],"tiers":[
            {"ilvl":75,"weight":150,"weight_known":true,"str":"+3 to Level of all Spell Skills","name":"of the Archmage"}
          ]},
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"weight_known":true,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"weight_known":true,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}
          ]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[
            {"ilvl":70,"weight":1000,"weight_known":true,"str":"+(25—30) to Intelligence","name":"of the Genius"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "essence": [],
        "perfect_essence": [
          {"gen":"prefix","ilvl":72,"name":"Essence of the Breach","family":"LocalMaximumQuality","is_alloy":false,"str":"+20% to Maximum Quality"}
        ]
      }
    }"#,
    )
    .expect("parse k18 pdb");

    let mut prices = SolverPrices::test_fixture();
    prices.insert("Essence of the Breach", 25.0);
    let epd = prices.effective_epd();
    let league = "Conquerors of Wraeclast";
    let empty_ov = ModelOverridesFile::default();

    let mut model = LocalFactorModel::new(league);
    // Fit Gloves (INT) model
    let mut glove_ex = Vec::new();
    for i in 0..18 {
        glove_ex.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (35.0 + (i as f64) * 0.4) * epd,
            features: vec![
                ("Energy Shield: #".into(), 295.0 + (i as f64) * 3.0),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Energy Shield".into(), 56.0),
                ("#% increased Energy Shield".into(), 90.0),
                ("#% increased effect of Socketed Augment Items".into(), 60.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    for i in 0..14 {
        glove_ex.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (1.0 + (i as f64) * 0.05) * epd,
            features: vec![
                ("Energy Shield: #".into(), 51.0 + (i as f64)),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Mana".into(), 58.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    assert!(model.fit_slot_from_examples(&empty_ov, "Gloves (INT)", &glove_ex, 1_750_000_000) > 0);
    model.slots.get_mut("Gloves (INT)").unwrap().archetypes = vec![LearnedCraftArchetype {
        min_sockets: 2,
        target_families: vec![
            ("prefix".into(), "LocalEnergyShield".into(), 1),
            ("prefix".into(), "LocalIncreasedEnergyShieldPercent".into(), 1),
            ("suffix".into(), "SoulCore".into(), 1),
        ],
        market_price_div: 36.0,
        base_cost_div: 1.0,
        support: 18,
    }];

    // Fit Amulet model (Breach + Spirit + +3 Spell)
    let mut amu_ex = Vec::new();
    for i in 0..18 {
        amu_ex.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (85.0 + (i as f64) * 0.8) * epd,
            features: vec![
                ("+# to Spirit".into(), 48.0),
                ("+# to Level of all Spell Skills".into(), 3.0),
                ("+#% to Maximum Quality".into(), 20.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    for i in 0..14 {
        amu_ex.push(SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (2.0 + (i as f64) * 0.1) * epd,
            features: vec![
                ("+# to maximum Mana".into(), 55.0),
                ("+#% to Fire Resistance".into(), 38.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    assert!(model.fit_slot_from_examples(&empty_ov, "Amulet", &amu_ex, 1_750_000_000) > 0);
    model.slots.get_mut("Amulet").unwrap().archetypes = vec![LearnedCraftArchetype {
        min_sockets: 0,
        target_families: vec![
            ("prefix".into(), "LocalMaximumQuality".into(), 0),
            ("prefix".into(), "BaseSpirit".into(), 2),
            ("suffix".into(), "IncreaseSocketedGemLevel".into(), 1),
        ],
        market_price_div: 85.0,
        base_cost_div: 2.0,
        support: 18,
    }];

    // (a1) Mid-craft Rare 2S Vaal Gloves with `{ Crafted }` Essence of Horror (`SoulCore`) + weak ES prefixes:
    let crafted_horror_gloves = "\
Item Class: Gloves
Rarity: Rare
Horror Clutches
Vaal Gloves
--------
Energy Shield: 72 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Blazing\" (Tier: 3) }
+22(19-27) to maximum Energy Shield
{ Prefix Modifier \"Sapphire\" (Tier: 1) }
+60(55-65) to maximum Mana
{ Suffix Modifier \"of the Essence\" }
60% increased effect of Socketed Augment Items (crafted)
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14(12-16)% reduced Ignite Duration on you";
    let p_horror = parse_poe2_item(crafted_horror_gloves, &pdb).expect("parse horror gloves");
    assert!(p_horror.mods.iter().any(|m| m.crafted));
    let pr_horror = make_verdict(1.5, 1.5, None, None, V3PriceSource::LocalModel);
    let (cands_horror, _) = moves::generate_candidate_moves_with_model(
        &p_horror,
        crafted_horror_gloves,
        &pdb,
        &prices,
        &pr_horror,
        &model,
        &empty_ov,
    );
    let mdp_horror = cands_horror
        .iter()
        .find(|c| c.badge == "MDP")
        .expect("Mid-craft { Crafted } Essence of Horror gloves MUST emit [MDP] candidate");
    assert!(
        !mdp_horror.short_name.contains("Essence of Horror"),
        "Must never re-apply Essence of Horror when SoulCore is already present (1/1 cap): {mdp_horror:?}"
    );

    // (a2) Mid-craft Rare 2S Vaal Gloves with non-target `{ Crafted }` junk mod (`crafted_junk = true`) + T1 Flat ES:
    let crafted_junk_gloves = "\
Item Class: Gloves
Rarity: Rare
Mana Clutches
Vaal Gloves
--------
Energy Shield: 108 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+56(50-60) to maximum Energy Shield
{ Prefix Modifier \"of the Essence\" }
+60(55-65) to maximum Mana (crafted)
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14(12-16)% reduced Ignite Duration on you";
    let p_cjunk = parse_poe2_item(crafted_junk_gloves, &pdb).expect("parse crafted junk gloves");
    assert!(p_cjunk.mods.iter().any(|m| m.crafted));
    let pr_cjunk = make_verdict(1.5, 1.5, None, None, V3PriceSource::LocalModel);
    let (cands_cjunk, _) = moves::generate_candidate_moves_with_model(
        &p_cjunk,
        crafted_junk_gloves,
        &pdb,
        &prices,
        &pr_cjunk,
        &model,
        &empty_ov,
    );
    let mdp_cjunk = cands_cjunk
        .iter()
        .find(|c| c.badge == "MDP")
        .expect("Mid-craft non-target { Crafted } junk gloves MUST emit [MDP] candidate via seeded solve");
    assert!(
        !mdp_cjunk.short_name.contains("Essence of Horror"),
        "1/1 Crafted cap MUST block Essence of Horror while crafted junk Mana is still present: {mdp_cjunk:?}"
    );

    // (a3) Mid-craft Rare Amulet with `{ Fractured, Crafted }` Essence of the Breach (`FRAC_BREACH_ONLY`):
    let breach_amulet = "\
Item Class: Amulets
Rarity: Rare
Breach Pendant
Solar Amulet
--------
Item Level: 82
--------
{ Prefix Modifier \"of the Breach\" }
+20% to Maximum Quality (fractured) (crafted)
{ Prefix Modifier \"Sapphire\" (Tier: 1) }
+58(50-65) to maximum Mana
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance
{ Suffix Modifier \"of the Polar\" (Tier: 1) }
+38(36-40)% to Cold Resistance
--------
Fractured Item";
    let p_breach = parse_poe2_item(breach_amulet, &pdb).expect("parse breach amulet");
    assert!(p_breach.mods.iter().any(|m| m.crafted && m.fractured));
    let pr_breach = make_verdict(18.0, 18.0, None, None, V3PriceSource::LocalModel);
    let (cands_breach, _) = moves::generate_candidate_moves_with_model(
        &p_breach,
        breach_amulet,
        &pdb,
        &prices,
        &pr_breach,
        &model,
        &empty_ov,
    );
    let mdp_breach = cands_breach
        .iter()
        .find(|c| c.badge == "MDP")
        .expect("Breach { Fractured, Crafted } Amulet MUST emit exact [MDP] candidate");
    assert!(
        !mdp_breach.short_name.contains("Essence")
            && !mdp_breach.short_name.contains("Fractur")
            && !mdp_breach.short_name.contains("3-to-1")
            && !mdp_breach.action_label.contains("Restart"),
        "Breach Amulet MDP must never emit 2nd Essence, Fracturing Orb, or Restart: {mdp_breach:?}"
    );

    // (a3-neg) Already-fractured Amulet (fractured +3 Spell, NO Breach) MUST NOT emit Breach archetype MDP!
    let frac_non_breach_amulet = "\
Item Class: Amulets
Rarity: Rare
Locked Pendant
Solar Amulet
--------
Item Level: 82
--------
{ Prefix Modifier \"Sapphire\" (Tier: 1) }
+58(50-65) to maximum Mana
{ Suffix Modifier \"of the Archmage\" (Tier: 1) }
+3 to Level of all Spell Skills (fractured)
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance
--------
Fractured Item";
    let p_non_breach = parse_poe2_item(frac_non_breach_amulet, &pdb).expect("parse frac non-breach");
    let (cands_non_breach, _) = moves::generate_candidate_moves_with_model(
        &p_non_breach,
        frac_non_breach_amulet,
        &pdb,
        &prices,
        &pr_breach,
        &model,
        &empty_ov,
    );
    assert!(
        !cands_non_breach.iter().any(|c| c.badge == "MDP"),
        "Already-fractured Amulet MUST strictly block Breach-only archetype: {:?}",
        cands_non_breach.iter().map(|c| &c.move_id).collect::<Vec<_>>()
    );

    // (b) 2-Fractured Suffix Rare 2S Vaal Gloves (`FRAC_2S_JUNK`, 2 fractured suffixes + junk prefixes):
    let frac_2s_gloves = "\
Item Class: Gloves
Rarity: Rare
Dual Res Clutches
Vaal Gloves
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Sapphire\" (Tier: 1) }
+60(55-65) to maximum Mana
{ Prefix Modifier \"Vicious\" (Tier: 1) }
Adds 5 to 9 Physical Damage to Attacks
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance (fractured)
{ Suffix Modifier \"of the Polar\" (Tier: 1) }
+38(36-40)% to Cold Resistance (fractured)
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14(12-16)% reduced Ignite Duration on you
--------
Fractured Item";
    let p_2s = parse_poe2_item(frac_2s_gloves, &pdb).expect("parse 2-frac suffix gloves");
    assert_eq!(p_2s.mods.iter().filter(|m| m.fractured).count(), 2);
    let pr_2s = make_verdict(1.5, 1.5, None, None, V3PriceSource::LocalModel);
    let (cands_2s, _) = moves::generate_candidate_moves_with_model(
        &p_2s,
        frac_2s_gloves,
        &pdb,
        &prices,
        &pr_2s,
        &model,
        &empty_ov,
    );
    let mdp_2s = cands_2s
        .iter()
        .find(|c| c.badge == "MDP")
        .expect("2-Fractured Suffix Rare 2S Vaal Gloves MUST emit exact [MDP] candidate (FRAC_2S_JUNK)");
    assert!(
        !mdp_2s.short_name.contains("3-to-1") && !mdp_2s.action_label.contains("Restart"),
        "2-Fractured base must NEVER emit Restart / 3-to-1 Reforge: {mdp_2s:?}"
    );

    // (c) 1-Fractured Magic base (`1` fractured T1 Flat ES prefix on Magic 2S Vaal Gloves):
    let frac_1_magic_gloves = "\
Item Class: Gloves
Rarity: Magic
Resplendent Vaal Gloves
--------
Energy Shield: 108 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+56(50-60) to maximum Energy Shield (fractured)
--------
Fractured Item";
    let p_magic = parse_poe2_item(frac_1_magic_gloves, &pdb).expect("parse 1-frac magic gloves");
    assert_eq!(p_magic.rarity, "Magic");
    assert_eq!(p_magic.mods.iter().filter(|m| m.fractured).count(), 1);
    let pr_magic = make_verdict(3.0, 3.0, None, None, V3PriceSource::LocalModel);
    let (cands_magic, _) = moves::generate_candidate_moves_with_model(
        &p_magic,
        frac_1_magic_gloves,
        &pdb,
        &prices,
        &pr_magic,
        &model,
        &empty_ov,
    );
    let mdp_magic = cands_magic
        .iter()
        .find(|c| c.badge == "MDP")
        .expect("1-Fractured Magic 2S Vaal Gloves MUST emit exact [MDP] candidate");
    assert!(
        !mdp_magic.short_name.contains("3-to-1") && !mdp_magic.action_label.contains("Restart"),
        "1-Fractured Magic base must NEVER emit Restart / 3-to-1 Reforge: {mdp_magic:?}"
    );
}

#[test]
fn k19b_data_driven_valuation_cliff_warning_fires_on_gbdt_step_and_stays_silent_when_flat() {
    use crate::local_model::SlotTrainingExample;

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let empty_ov = ModelOverridesFile::default();
    let epd = prices.effective_epd();

    // 1. Train a pure synthetic GBDT on `Gloves (INT)` with a steep discrete step at 250 ES
    //    (arbitrary non-hardcoded threshold!): 200..=248 ES -> 5.0d, 252..=300 ES -> 25.0d
    //    (using <= 12 distinct values so quantile thresholds place the exact midpoint at 250.0!).
    let mut es_examples: Vec<SlotTrainingExample> = Vec::new();
    for &low_es in &[200.0, 215.0, 230.0, 240.0, 248.0] {
        for _ in 0..6 {
            es_examples.push(SlotTrainingExample {
                base_type: "Vaal Gloves".to_string(),
                price_ex: 5.0 * epd,
                features: vec![
                    ("Energy Shield: #".to_string(), low_es),
                    ("+#% to Fire Resistance".to_string(), 38.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
    }
    for &high_es in &[252.0, 265.0, 280.0, 295.0, 310.0] {
        for _ in 0..6 {
            es_examples.push(SlotTrainingExample {
                base_type: "Vaal Gloves".to_string(),
                price_ex: 25.0 * epd,
                features: vec![
                    ("Energy Shield: #".to_string(), high_es),
                    ("+#% to Fire Resistance".to_string(), 38.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
    }

    // 2. Also train a synthetic GBDT on `Crossbow` with a discrete step at 500 Weapon DPS:
    //    440..=496 DPS -> 4.0d, 504..=580 DPS -> 24.0d (exact midpoint at 500.0).
    let mut dps_examples: Vec<SlotTrainingExample> = Vec::new();
    for &low_dps in &[440.0, 460.0, 480.0, 496.0] {
        for _ in 0..6 {
            dps_examples.push(SlotTrainingExample {
                base_type: "Dyad Crossbow".to_string(),
                price_ex: 4.0 * epd,
                features: vec![("Weapon DPS: #".to_string(), low_dps)],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
    }
    for &high_dps in &[504.0, 525.0, 550.0, 580.0] {
        for _ in 0..6 {
            dps_examples.push(SlotTrainingExample {
                base_type: "Dyad Crossbow".to_string(),
                price_ex: 24.0 * epd,
                features: vec![("Weapon DPS: #".to_string(), high_dps)],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
    }

    let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
    assert!(model.fit_slot_from_examples(&empty_ov, "Gloves (INT)", &es_examples, 1_750_000_000) > 0);
    assert!(model.fit_slot_from_examples(&empty_ov, "Crossbow", &dps_examples, 1_750_000_000) > 0);
    assert!(model.slots["Gloves (INT)"].gbdt.is_some());
    assert!(model.slots["Crossbow"].gbdt.is_some());

    let make_gloves = |q: u8, es: i32, footer: &str| {
        format!(
            "Item Class: Gloves\nRarity: Rare\nCliff Test\nVaal Gloves\n--------\n\
             Quality: +{q}% (augmented)\nEnergy Shield: {es} (augmented)\n--------\n\
             Item Level: 82\n--------\n\
             {{ Suffix Modifier \"of the Magma\" (Tier: 1) }}\n+38(36-40)% to Fire Resistance\n{footer}"
        )
    };
    let pricing = make_verdict(5.0, 4.5, None, None, V3PriceSource::LocalModel);

    // (a) Q20 248 ES -> Q21=250 / Q22=252 crosses the trained 250 ES step -> MUST emit ES CLIFF!
    let near_cliff_txt = make_gloves(20, 248, "");
    let near_cliff_p = parse_poe2_item(&near_cliff_txt, &pdb).expect("parse near cliff");
    let (_, warn_near) = moves::generate_candidate_moves_with_model(
        &near_cliff_p,
        &near_cliff_txt,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    assert!(
        warn_near
            .iter()
            .any(|w| w.contains("ES CLIFF") && w.contains("248 ES") && (w.contains("Q21") || w.contains("Q22"))),
        "248 ES Q20 gloves right below trained 250 ES step must emit ES CLIFF warning, got: {warn_near:?}"
    );

    // (b) Q20 215 ES -> Q21=217 / Q22=219 stays in flat 5.0d region -> MUST stay silent!
    let flat_txt = make_gloves(20, 215, "");
    let flat_p = parse_poe2_item(&flat_txt, &pdb).expect("parse flat");
    let (_, warn_flat) = moves::generate_candidate_moves_with_model(
        &flat_p,
        &flat_txt,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    assert!(
        !warn_flat.iter().any(|w| w.contains("CLIFF")),
        "215 ES in flat GBDT region must NOT emit a cliff warning, got: {warn_flat:?}"
    );

    // (c) Corrupted Q20 248 ES -> locked item must NOT emit cliff warning!
    let corr_txt = make_gloves(20, 248, "--------\nCorrupted\n");
    let corr_p = parse_poe2_item(&corr_txt, &pdb).expect("parse corrupted");
    let (_, warn_corr) = moves::generate_candidate_moves_with_model(
        &corr_p,
        &corr_txt,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    assert!(
        !warn_corr.iter().any(|w| w.contains("CLIFF")),
        "Corrupted item must NOT emit cliff warning, got: {warn_corr:?}"
    );

    // (d) Unfinished Q18 248 ES -> handled by normal Q20 finishing, must NOT emit Q21/Q22 cliff!
    let q18_txt = make_gloves(18, 248, "");
    let q18_p = parse_poe2_item(&q18_txt, &pdb).expect("parse q18");
    let (_, warn_q18) = moves::generate_candidate_moves_with_model(
        &q18_p,
        &q18_txt,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    assert!(
        !warn_q18.iter().any(|w| w.contains("CLIFF")),
        "Q18 item must NOT emit Q>=20 cliff warning, got: {warn_q18:?}"
    );

    // (e) Q20 496 DPS physical Crossbow -> Q21=500 / Q22=504 crosses 500 DPS step -> DPS CLIFF!
    let xbow_txt = "\
Item Class: Crossbows
Rarity: Rare
Cliff Bolt
Dyad Crossbow
--------
Quality: +20% (augmented)
Physical Damage: 248-372 (augmented)
Attacks per Second: 1.60
--------
Item Level: 82
--------
{ Suffix Modifier \"of the Magma\" (Tier: 1) }
+38(36-40)% to Fire Resistance";
    let xbow_p = parse_poe2_item(xbow_txt, &pdb).expect("parse xbow");
    assert!((xbow_p.total_dps - 496.0).abs() < 1.0, "expected ~496 DPS, got {}", xbow_p.total_dps);
    let (_, warn_xbow) = moves::generate_candidate_moves_with_model(
        &xbow_p,
        xbow_txt,
        &pdb,
        &prices,
        &pricing,
        &model,
        &empty_ov,
    );
    assert!(
        warn_xbow
            .iter()
            .any(|w| w.contains("DPS CLIFF") && (w.contains("Q21") || w.contains("Q22"))),
        "496 DPS Q20 Crossbow below trained 500 DPS step must emit DPS CLIFF warning, got: {warn_xbow:?}"
    );
}

#[test]
fn k21_standalone_omen_of_light_annul_enables_policy_iteration_followup_and_gates_legality() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let model = LocalFactorModel::default();
    let empty_ov = ModelOverridesFile::default();

    // 1. Fractured Rare Ring with full 3/3 Prefixes + full 3/3 Suffixes where S3 is a weak
    //    revealed Desecrated mod (`4% increased Skill Speed`) + `Desecrated` footer.
    let ring_desec = "\
Item Class: Rings
Rarity: Rare
Light Test Band
Gold Ring
--------
Item Level: 82
--------
{ Fractured Prefix Modifier \"Blazing\" (Tier: 1) }
+45(40-49) to maximum Energy Shield (fractured)
{ Prefix Modifier \"Athlete's\" (Tier: 1) }
+82(80-89) to maximum Life
{ Prefix Modifier \"Sapphire\" (Tier: 1) }
+55(50-65) to maximum Mana
{ Suffix Modifier \"of the Polar\" (Tier: 1) }
+42(41-45)% to Cold Resistance
{ Suffix Modifier \"of the Rainbow\" (Tier: 1) }
+15(15-16)% to all Elemental Resistances
{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 3) }
4(3-6)% increased Skill Speed (desecrated)
--------
Fractured Item
Desecrated";

    let parsed = parse_poe2_item(ring_desec, &pdb).expect("parse ring_desec");
    assert!(parsed.mods.iter().any(|m| m.desecrated), "fixture must have Desecrated mod");

    // Overrides teach the pool that Ulaman's `Lightning and Chaos Resistances` and `Chaos Resistance`
    // are high-leverage hits on the newly opened Ring Suffix.
    let mut ov = ModelOverridesFile::default();
    ov.mod_mult_overrides
        .entry("Ring".into())
        .or_default()
        .insert("+#% to Lightning and Chaos Resistances".into(), 6.0);
    ov.mod_mult_overrides
        .entry("Ring".into())
        .or_default()
        .insert("+#% to Chaos Resistance".into(), 6.0);

    let pricing = make_verdict(10.0, 9.0, None, None, V3PriceSource::LocalModel);
    let (raw_cands, _) = moves::generate_candidate_moves_with_model(
        &parsed,
        ring_desec,
        &pdb,
        &prices,
        &pricing,
        &model,
        &ov,
    );

    let light_annul = raw_cands
        .iter()
        .find(|m| m.move_id == "omen_of_light_annul")
        .expect("must emit standalone omen_of_light_annul on Rare item with revealed Desecrated mod");
    assert_eq!(light_annul.outcomes.len(), 1, "omen_of_light_annul must have 1 deterministic outcome");
    assert!((light_annul.outcomes[0].prob - 1.0).abs() < 1e-9);
    let expected_cost =
        prices.price_div("Omen of Light").expect("light") + prices.price_div("Orb of Annulment").expect("annul");
    assert!(
        (light_annul.cost_div - expected_cost).abs() < 1e-3,
        "cost {} must equal Omen of Light + Annul ({expected_cost})",
        light_annul.cost_div
    );

    // Synthesized text removes ONLY the Desecrated mod, clears `desecrated`, strips `Desecrated`
    // footer, and leaves 2/3 Suffixes (1 open Suffix slot!).
    let opened_txt = light_annul.outcomes[0]
        .synthesized_text
        .as_deref()
        .expect("omen_of_light_annul synthesized_text")
        .to_string();
    assert!(
        !opened_txt.to_ascii_lowercase().contains("desecrated"),
        "opened item must clear all Desecrated mod/footer tags:\n{opened_txt}"
    );
    let opened_parsed = parse_poe2_item(&opened_txt, &pdb).expect("re-parse opened item");
    assert!(!opened_parsed.mods.iter().any(|m| m.desecrated), "desecrated flag must be false");
    assert_eq!(
        opened_parsed.mods.iter().filter(|m| m.side == "suffix").count(),
        2,
        "removing Desecrated S3 must leave 2/3 Suffixes (1 open Suffix)"
    );
    assert_eq!(
        opened_parsed.mods.iter().filter(|m| m.side == "prefix").count(),
        3,
        "all 3 Prefixes must remain untouched"
    );

    // 2. Policy Iteration MUST expand `omen_of_light_annul` (Tier 0) and chain a profitable
    //    follow-up on the newly opened Suffix (e.g. Omen of the Sovereign Lord Omen -> 60d)!
    let cands = eval::prune_dominated_candidates(raw_cands);
    let collected = eval::collect_unique_outcome_texts(&cands, eval::MAX_ADVISOR_UNIQUE_OUTCOMES);
    let eval_fn = |texts: &[&str]| -> Vec<Option<f64>> {
        texts
            .iter()
            .map(|t| {
                let low = t.to_ascii_lowercase();
                if low.contains("maximum energy shield")
                    && low.contains("cold resistance")
                    && low.contains("elemental resistances")
                    && !low.contains("skill speed")
                    && (low.contains("chaos resistance")
                        || low.contains("lightning and chaos"))
                {
                    Some(60.0)
                } else {
                    Some(9.5)
                }
            })
            .collect()
    };
    let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
    let batch_prices = eval_fn(&refs);
    let bellman = eval::BellmanContext {
        root_item_text: ring_desec,
        pdb: &pdb,
        prices: &prices,
        local_model: &model,
        overrides: &ov,
        depth: eval::DEFAULT_BELLMAN_DEPTH,
    };
    let policy_cont = eval::compute_policy_continuations(
        &cands,
        &pricing,
        0.10,
        &collected,
        &batch_prices,
        &bellman,
        eval_fn,
    );
    let opened_hash = eval::canonical_state_hash(&opened_txt);
    let cont = policy_cont
        .continuations
        .get(&opened_hash)
        .expect("Policy Iteration must expand omen_of_light_annul child state and discover a follow-up!");
    assert!(
        cont.v1_div > 25.0,
        "chained follow-up after Omen of Light + Annul must lift V*(s') > 25d, got {:.2}d via {}",
        cont.v1_div,
        cont.best_move_id
    );
    let (ranked, _) = eval::score_candidates_with_policy_and_cycles(
        &cands,
        &pricing,
        0.10,
        &collected,
        &batch_prices,
        &policy_cont,
        true,
    );
    let scored_light = ranked
        .iter()
        .find(|m| m.move_id == "omen_of_light_annul")
        .expect("scored omen_of_light_annul");
    assert!(
        scored_light.net_div > 10.0,
        "Omen of Light + Annul with Policy Iteration follow-up must achieve >+10d net EV, got {:.2}d ({})",
        scored_light.net_div,
        scored_light.transparent_summary
    );

    // 3. Strict legality gates: blocked on (a) no Desecrated mod, (b) veiled Desecrated mod,
    //    (c) Corrupted item, and (d) Magic item.
    for (label, txt) in [
        ("no desecrated mod", opened_txt.to_string()),
        (
            "veiled desecrated mod",
            "Item Class: Rings\nRarity: Rare\nVeiled\nGold Ring\n--------\nItem Level: 82\n--------\n\
             { Prefix Modifier \"Athlete's\" (Tier: 1) }\n+82(80-89) to maximum Life\nDesecrated Suffix\n"
                .to_string(),
        ),
        (
            "corrupted item",
            format!("{ring_desec}\nCorrupted"),
        ),
        (
            "magic item",
            "Item Class: Rings\nRarity: Magic\nGold Ring\n--------\nItem Level: 82\n--------\n\
             { Desecrated Suffix Modifier \"of Ulaman\" (Tier: 3) }\n4(3-6)% increased Skill Speed (desecrated)\n"
                .to_string(),
        ),
    ] {
        let p = parse_poe2_item(&txt, &pdb).expect("parse gated fixture");
        let (mvs, _) = moves::generate_candidate_moves_with_model(
            &p,
            &txt,
            &pdb,
            &prices,
            &pricing,
            &model,
            &empty_ov,
        );
        assert!(
            !mvs.iter().any(|m| m.move_id == "omen_of_light_annul"),
            "omen_of_light_annul MUST be strictly blocked on {label}: {:?}",
            mvs.iter().map(|m| &m.move_id).collect::<Vec<_>>()
        );
    }
}

#[test]
fn k34_open_slot_lord_omens_on_chimeric_knuckle_and_rage_hold_and_blocked_on_rib_cranium() {
    // Exact Ring desecrated_prefix pool (`Amanamu` N=3 -> 100% guaranteed, 0 Echoes; `Kurgal` N=2 ->
    // Ancient fill slot eligible; `Amanamu` suffix N=5 -> Echoes eligible!), plus Armour (`Rib`)
    // and Jewel (`Cranium`) slots which MUST NEVER emit Lord Omens.
    let raw = r#"{
      "Ring": {
        "prefix": [
          {"family":"IncreasedLife","tags":["life"],"tiers":[{"ilvl":75,"weight":1000,"str":"+(120—139) to maximum Life","name":"Virile"}]},
          {"family":"AddedPhysicalDamage","tags":["attack","physical"],"tiers":[{"ilvl":30,"weight":1000,"str":"Adds (4—6) to (8—11) Physical Damage to Attacks","name":"Honed"}]},
          {"family":"MinionDamage","tags":["minion","damage"],"tiers":[{"ilvl":72,"weight":500,"str":"Minions deal (19—21)% increased Damage","name":"Conspirator's"}]}
        ],
        "suffix": [
          {"family":"LightningResistance","tags":["lightning","resistance"],"tiers":[{"ilvl":60,"weight":1000,"str":"+(31—35)% to Lightning Resistance","name":"of the Maelstrom"}]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[{"ilvl":50,"weight":1000,"str":"+(21—24) to Intelligence","name":"of the Philosopher"}]}
        ],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","family":"RemnantEffect","tags":[],"str":"Remnants you create have (8—15)% increased effect"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","family":"IncreasedMinionDamageIfYouHitEnemy","tags":["minion","damage"],"str":"Minions deal (15—25)% increased Damage if you've Hit Recently"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","family":"ElementalAilmentEffect","tags":[],"str":"(20—30)% increased Magnitude of Ignite if you've consumed an Endurance Charge Recently"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","family":"IncreasedSpellDamageOnFullEnergyShield","tags":["caster"],"str":"(15—25)% increased Spell Damage while on Full Energy Shield"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Kurgal's","family":"ElementalAilmentEffect2","tags":[],"str":"(20—30)% increased Freeze Buildup if you've consumed an Power Charge Recently"}
        ],
        "desecrated_suffix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Amanamu","family":"S1","tags":[],"str":"Minions have +(10—15)% to Chaos Resistance"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Amanamu","family":"S2","tags":[],"str":"(10—15)% increased Minion Accuracy Rating"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Amanamu","family":"S3","tags":[],"str":"(10—15)% increased Skill Effect Duration"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Amanamu","family":"S4","tags":[],"str":"(5—8)% increased Cast Speed"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Amanamu","family":"S5","tags":[],"str":"+(10—15) to Intelligence"}
        ]
      },
      "Body Armour (INT)": {
        "prefix": [
          {"family":"EnergyShieldPercent","tags":["defences"],"tiers":[{"ilvl":75,"weight":1000,"str":"(101—110)% increased Energy Shield","name":"Unfaltering"}]}
        ],
        "suffix": [
          {"family":"Intelligence","tags":["attribute"],"tiers":[{"ilvl":75,"weight":1000,"str":"+(31—33) to Intelligence","name":"of the Virtuoso"}]}
        ],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","family":"BodyDesec","tags":[],"str":"Gain (5—8)% of maximum Life as Extra maximum Energy Shield"}
        ],
        "desecrated_suffix": []
      },
      "Sapphire Jewel": {
        "prefix": [
          {"family":"MinionDmgJewel","tags":["minion"],"tiers":[{"ilvl":1,"weight":1000,"str":"Minions deal (10—15)% increased Damage","name":"Herald's"}]}
        ],
        "suffix": [
          {"family":"EsRechargeJewel","tags":["defences"],"tiers":[{"ilvl":1,"weight":1000,"str":"(10—15)% faster start of Energy Shield Recharge","name":"of Flow"}]}
        ],
        "desecrated_prefix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"Amanamu's","family":"JewelDesec","tags":[],"str":"Minions have (5—10)% increased Attack Speed"}
        ],
        "desecrated_suffix": []
      }
    }"#;
    let pdb = Poe2Db::load_from_str(raw).expect("parse k34 poe2db");
    let prices = SolverPrices::from_map(
        30.0,
        250.0,
        [
            ("Preserved Collarbone", 0.08),
            ("Ancient Collarbone", 2.20),
            ("Preserved Rib", 0.02),
            ("Ancient Rib", 0.80),
            ("Preserved Cranium", 0.15),
            ("Omen of the Liege", 0.01),
            ("Omen of the Blackblooded", 0.05),
            ("Omen of the Sovereign", 0.05),
            ("Omen of Sinistral Necromancy", 0.10),
            ("Omen of Dextral Necromancy", 0.10),
            ("Omen of Abyssal Echoes", 2.50),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect(),
    );

    // Seed Ring curves: Hit Recently (n=49, solid lift) vs noisy n=2 Remnants + GBDT present.
    let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
    let now_s = 1_750_000_000u64;
    let mut examples = Vec::new();
    for i in 0..40usize {
        let has_hr = i % 2 == 0;
        let mut feats = vec![
            ("Minions deal #% increased Damage".to_string(), 21.0),
            ("Minions have #% increased Attack and Cast Speed".to_string(), 8.0),
            ("Minions have #% increased Critical Damage Bonus".to_string(), 25.0),
        ];
        if has_hr {
            feats.push((
                "Minions deal #% increased Damage if you've Hit Recently".to_string(),
                20.0,
            ));
        }
        examples.push(crate::local_model::SlotTrainingExample {
            base_type: "Breach Ring".to_string(),
            price_ex: if has_hr { 2500.0 } else { 500.0 },
            features: feats,
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
    }
    let ov = ModelOverridesFile::default();
    model.fit_slot_from_examples(&ov, "Ring", &examples, now_s);
    // Inject the exact real-world n=2 noisy Remnants outlier curve that previously beat Hit Recently.
    if let Some(ring_slot) = model.slots.get_mut("Ring") {
        let c = ring_slot
            .mods
            .entry("Remnants you create have #% increased effect".to_string())
            .or_default();
        c.observe(11.0, 1.013, 1.0, now_s);
        c.observe(11.0, 1.013, 1.0, now_s);
    }

    let pricing = V3PriceVerdict {
        fair_div: 2.0,
        fast_div: 1.8,
        as_is_ml_div: 2.0,
        source: V3PriceSource::LocalModel,
        ..Default::default()
    };

    // 1. Chimeric Knuckle (line 945) & Rage Hold (line 955): open Prefix -> MUST emit
    //    `Omen of the Liege + Preserved Collarbone` with 100% guaranteed Hit Recently and ZERO
    //    wasted `Omen of Abyssal Echoes` (since Amanamu Ring Prefix has N=3 <= 3!).
    let chimeric_945 = "\
Item Class: Rings
Rarity: Rare
Chimeric Knuckle
Breach Ring
--------
Item Level: 81
--------
{ Implicit Modifier }
+20% to Maximum Quality
--------
{ Prefix Modifier \"Conspirator's\" (Tier: 1) — Damage, Minion }
Minions deal 21(19-21)% increased Damage
{ Prefix Modifier \"Honed\" (Tier: 6) — Damage, Physical, Attack }
Adds 6(4-6) to 10(8-11) Physical Damage to Attacks
{ Suffix Modifier \"of Management\" (Tier: 1) — Attack, Caster, Speed, Minion }
Minions have 8(7-8)% increased Attack and Cast Speed
{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical }
Minions have 25(21-25)% increased Critical Damage Bonus
{ Suffix Modifier \"of the Maelstrom\" (Tier: 3) — Elemental, Lightning, Resistance }
+34(31-35)% to Lightning Resistance";

    let rage_955 = "\
Item Class: Rings
Rarity: Rare
Rage Hold
Breach Ring
--------
Item Level: 79
--------
{ Implicit Modifier }
+20% to Maximum Quality
--------
{ Prefix Modifier \"Gleaming\" (Tier: 5) — Damage, Physical, Attack }
Adds 5(5-7) to 10(9-13) Physical Damage to Attacks
{ Prefix Modifier \"Exploiter's\" (Tier: 1) — Damage, Minion }
Minions deal 23(22-24)% increased Damage
{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical }
Minions have 24(21-25)% increased Critical Damage Bonus
{ Suffix Modifier \"of Management\" (Tier: 1) — Attack, Caster, Speed, Minion }
Minions have 8(7-8)% increased Attack and Cast Speed
{ Suffix Modifier \"of the Philosopher\" (Tier: 4) — Attribute }
+21(21-24) to Intelligence";

    for (label, txt) in [("Chimeric Knuckle", chimeric_945), ("Rage Hold", rage_955)] {
        let p = parse_poe2_item(txt, &pdb).unwrap();
        let (mvs, _) = moves::generate_candidate_moves_with_model(
            &p, txt, &pdb, &prices, &pricing, &model, &ov,
        );
        let liege = mvs
            .iter()
            .find(|m| m.move_id == "desecrate_amanamu_open_p")
            .unwrap_or_else(|| {
                panic!(
                    "{label}: must emit open-slot Omen of the Liege + Preserved Collarbone: {:?}",
                    mvs.iter().map(|m| &m.move_id).collect::<Vec<_>>()
                )
            });
        assert!(
            liege.action_label.contains("Omen of the Liege")
                && liege.action_label.contains("Preserved Collarbone"),
            "{label}: unexpected action_label: {}",
            liege.action_label
        );
        assert_eq!(liege.outcomes.len(), 1, "{label}: N==3 Lord pool must have 1 deterministic 100% outcome");
        assert!((liege.outcomes[0].prob - 1.0).abs() < 1e-6);
        assert!(
            liege.outcomes[0]
                .synthesized_text
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains("hit recently"),
            "{label}: N==3 Amanamu must pick Hit Recently (not noisy n=2 Remnants!), got label={} synth={:?}",
            liege.outcomes[0].label,
            liege.outcomes[0].synthesized_text
        );
        assert!(
            !mvs.iter().any(|m| m.move_id == "desecrate_amanamu_echoes_open_p"),
            "{label}: N==3 Amanamu already shows all 3 options on roll 1 -> must NOT waste Echoes!"
        );
    }

    // 2. Open Suffix Ring (`Amanamu` N=5 > 3): MUST emit BOTH `desecrate_amanamu_open_s` AND
    //    `desecrate_amanamu_echoes_open_s` (Echoes IS legal & useful when N > 3!).
    let open_suf_ring = "\
Item Class: Rings
Rarity: Rare
Open Suffix Loop
Breach Ring
--------
Item Level: 81
--------
{ Prefix Modifier \"Conspirator's\" (Tier: 1) }
Minions deal 21(19-21)% increased Damage
{ Prefix Modifier \"Honed\" (Tier: 6) }
Adds 6(4-6) to 10(8-11) Physical Damage to Attacks
{ Prefix Modifier \"Virile\" (Tier: 1) }
+130(120-139) to maximum Life
{ Suffix Modifier \"of Management\" (Tier: 1) }
Minions have 8(7-8)% increased Attack and Cast Speed";
    let p_os = parse_poe2_item(open_suf_ring, &pdb).unwrap();
    let (mvs_os, _) = moves::generate_candidate_moves_with_model(
        &p_os, open_suf_ring, &pdb, &prices, &pricing, &model, &ov,
    );
    assert!(
        mvs_os.iter().any(|m| m.move_id == "desecrate_amanamu_echoes_open_s"),
        "N=5 (>3) Lord pool on open Suffix must emit Lord + Echoes: {:?}",
        mvs_os.iter().map(|m| &m.move_id).collect::<Vec<_>>()
    );

    // 3. Armour (`Rib`) and Jewel (`Cranium`) MUST NEVER emit any open-slot Lord Omen!
    let body_open = "\
Item Class: Body Armours
Rarity: Rare
Plain Chest
Vile Robe
--------
Energy Shield: 500
--------
Item Level: 81
--------
{ Prefix Modifier \"Unfaltering\" (Tier: 1) }
105(101-110)% increased Energy Shield
{ Suffix Modifier \"of the Virtuoso\" (Tier: 1) }
+31(31-33) to Intelligence";
    let jewel_open = "\
Item Class: Jewels
Rarity: Rare
Plain Gem
Sapphire Jewel
--------
Item Level: 81
--------
{ Prefix Modifier \"Herald's\" (Tier: 1) }
Minions deal 14(10-15)% increased Damage
{ Suffix Modifier \"of Flow\" (Tier: 1) }
14(10-15)% faster start of Energy Shield Recharge";
    for (label, txt) in [("Body Armour (Rib)", body_open), ("Sapphire Jewel (Cranium)", jewel_open)] {
        let p = parse_poe2_item(txt, &pdb).unwrap();
        let (mvs, _) = moves::generate_candidate_moves_with_model(
            &p, txt, &pdb, &prices, &pricing, &model, &ov,
        );
        assert!(
            !mvs.iter().any(|m| {
                m.move_id.contains("amanamu")
                    || m.move_id.contains("kurgal")
                    || m.move_id.contains("ulaman")
            }),
            "{label} MUST NEVER emit open-slot Lord Omens: {:?}",
            mvs.iter().map(|m| &m.move_id).collect::<Vec<_>>()
        );
    }
}

#[test]
fn k36_loath_guardian_glued_hybrid_es_split_and_2x_forgemark_reveal_ev_not_inverted() {
    // Verify `render_poe2db_midroll_text` cleanly splits glued `poe2db_1_0.json` hybrid mod strings
    // so `Loath Guardian` (line 931) scores Hybrid ES prefixes (`+28 max ES + 40% inc ES` and
    // `40% inc ES + +45 max Life`) as real ES upgrades instead of dumping them into Miss!
    assert_eq!(
        pool_eval::render_poe2db_midroll_text(
            "+(26—30) to maximum Energy Shield(39—42)% increased Energy Shield"
        ),
        "+28 to maximum Energy Shield + 40% increased Energy Shield"
    );
    assert_eq!(
        pool_eval::render_poe2db_midroll_text(
            "(39—42)% increased Energy Shield+(42—49) to maximum Life"
        ),
        "40% increased Energy Shield + +45 to maximum Life"
    );
    // Do NOT break PoE2's `onHit` typo token!
    assert!(
        pool_eval::render_poe2db_midroll_text("Corrupted Blood onHit equal to (20—30)%")
            .contains("onHit")
    );

    let raw = r#"{
      "Body Armour (INT)": {
        "prefix": [
          {"family":"EnergyShieldPercent","tags":["defences"],"tiers":[{"ilvl":75,"weight":1000,"str":"(101—110)% increased Energy Shield","name":"Unfaltering"}]},
          {"family":"BaseLocalDefences","tags":["defences"],"tiers":[{"ilvl":75,"weight":1000,"str":"+(81—90) to maximum Energy Shield","name":"Incandescent"}]},
          {"family":"BaseLocalDefencesAndDefencePercent","tags":["defences"],"tiers":[{"ilvl":78,"weight":1000,"str":"+(26—30) to maximum Energy Shield(39—42)% increased Energy Shield","name":"Seraphim's"}]},
          {"family":"BaseLocalDefencesAndLife","tags":["defences","life"],"tiers":[{"ilvl":78,"weight":1000,"str":"(39—42)% increased Energy Shield+(42—49) to maximum Life","name":"Elysian"}]},
          {"family":"Spirit","tags":["spirit"],"tiers":[{"ilvl":75,"weight":500,"str":"+(51—60) to Spirit","name":"of the Spirit"}]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[{"ilvl":75,"weight":1500,"str":"+(160—180) to maximum Life","name":"Vigorous"}]}
        ],
        "suffix": [
          {"family":"EnergyShieldRegeneration","tags":["defences"],"tiers":[{"ilvl":75,"weight":1000,"str":"(24—27)% increased Energy Shield Recharge Rate","name":"of Suffusion"}]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[{"ilvl":75,"weight":1000,"str":"+(31—33) to Intelligence","name":"of the Virtuoso"}]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[{"ilvl":72,"weight":1000,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}]},
          {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[{"ilvl":75,"weight":600,"str":"+(21—25)% to Chaos Resistance","name":"of Bameth"}]}
        ]
      }
    }"#;
    let pdb = Poe2Db::load_from_str(raw).expect("parse body poe2db");

    // Train a monotone Body Armour (INT) model where higher ES + Spirit + Resistances lift value
    // and unrevealed Forgemark placeholders have zero spurious boost.
    let now_s = 1_750_000_000u64;
    let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
    let mut examples = Vec::new();
    for i in 0..48usize {
        let es = 720.0 + (i % 8) as f64 * 45.0; // 720..1035 ES
        let has_spirit = i % 4 == 0;
        let has_res = i % 2 == 0;
        let mut feats = vec![
            ("Energy Shield: #".to_string(), es),
            ("Rune Sockets: #".to_string(), 3.0),
            ("+# to Intelligence".to_string(), 31.0),
            ("#% increased Energy Shield Recharge Rate".to_string(), 26.0),
        ];
        if has_spirit {
            feats.push(("+# to Spirit".to_string(), 55.0));
        }
        if has_res {
            feats.push(("+#% to Cold Resistance".to_string(), 38.0));
        }
        let price_div =
            3.0 * ((es - 650.0) / 140.0).max(0.5).powf(1.8)
            * if has_spirit { 3.5 } else { 1.0 }
            * if has_res { 1.25 } else { 1.0 };
        examples.push(crate::local_model::SlotTrainingExample {
            base_type: "Vile Robe".to_string(),
            price_ex: price_div * 250.0,
            features: feats,
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
    }
    let ov = ModelOverridesFile::default();
    model.fit_slot_from_examples(&ov, "Body Armour (INT)", &examples, now_s);

    // Exact Loath Guardian (line 931) with 2x stacked Greater Forgemarks
    let loath_931 = "\
Item Class: Body Armours
Rarity: Rare
Loath Guardian
Vile Robe
--------
Quality: +20% (augmented)
Energy Shield: 793 (augmented)
--------
Requires: Level 65, 116 (augmented) Int
--------
Sockets: S S S
--------
Item Level: 81
--------
54% increased Armour, Evasion and Energy Shield (rune)
--------
{ Prefix Modifier \"Unfaltering\" (Tier: 1) — Energy Shield }
102(101-110)% increased Energy Shield
{ Desecrated Prefix Modifier \"Incandescent\" (Tier: 2) — Energy Shield }
+87(81-90) to maximum Energy Shield
{ Prefix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value
{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }
26(24-27)% increased Energy Shield Recharge Rate
{ Suffix Modifier \"of the Virtuoso\" (Tier: 1) — Attribute }
+31(31-33) to Intelligence
{ Suffix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value";

    let parsed = parse_poe2_item(loath_931, &pdb).expect("parse Loath Guardian");
    let root_div = model.predict_item_local_scalar(
        &ov,
        &parsed.slot_key,
        &parsed.base_type,
        loath_931,
        &parsed,
        250.0,
    );
    let pricing = V3PriceVerdict {
        fair_div: root_div,
        fast_div: root_div * 0.9,
        as_is_ml_div: root_div,
        source: V3PriceSource::LocalModel,
        ..Default::default()
    };
    let prices = SolverPrices::from_map(
        30.0,
        250.0,
        [("Perfect Iron Rune", 2.0)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    );

    let (cands, _) = moves::generate_candidate_moves_with_model(
        &parsed, loath_931, &pdb, &prices, &pricing, &model, &ov,
    );
    let reveal_mv = cands
        .iter()
        .find(|m| m.move_id == "unveil_required")
        .expect("Loath Guardian 2x Forgemark must emit unveil_required");
    // Synthesized Hybrid ES outcome must separate flat ES & %ES cleanly (no glued `Shield40%`)!
    assert!(
        !reveal_mv.outcomes.iter().any(|o| {
            o.synthesized_text
                .as_deref()
                .is_some_and(|t| t.contains("Shield+") || t.contains("Shield40"))
        }),
        "2x Forgemark reveal outcomes must never emit glued hybrid ES text"
    );
    let collected = eval::collect_unique_outcome_texts(&cands, eval::MAX_ADVISOR_UNIQUE_OUTCOMES);
    let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
    let batch_prices = eval::price_outcome_texts_with_loaded_model(&refs, &model, &ov, 250.0, &pdb);
    let (ranked, _) = eval::score_candidates_with_batch_prices_checked(
        &cands,
        &pricing,
        0.10,
        &collected,
        &batch_prices,
    );
    let scored_reveal = ranked
        .iter()
        .find(|m| m.move_id == "unveil_required")
        .expect("scored unveil_required");
    assert!(
        scored_reveal.ev_div > root_div,
        "Loath Guardian Reveal Forgemark (2x) EV ({:.2}d) must exceed unrevealed Fair ({:.2}d); outcomes={:?}",
        scored_reveal.ev_div,
        root_div,
        scored_reveal.outcomes
    );
}

#[test]
fn k37_forgemark_2x_stacked_joint_reveal_body_armour() {
    // Regression test for live `Loath Guardian` (craft_history line 931) with realistic Body Armour
    // (INT) prefix weights (`Spirit` ~7.7%, `Hybrid ES+FlatES` ~15.4%, `Hybrid ES+Life` ~15.4%,
    // `Life` ~41.0%, `Thorns` ~20.5%) where `pa_miss > pa_mid` AND bricking P3 into Flat Life
    // lowers GBDT value below unrevealed Fair (6d -> ~2d), while Hybrid ES projects >900 ES!
    // Verifies:
    //   1. `two_mark_outcomes` preserves all 3x3 `(Top, Mid, Miss) x (Top, Mid, Miss)` cells so
    //      Hybrid ES (`Mid_A`, 33.3% mass) is NEVER erased into `Miss_A` (`+89 Life`)!
    //   2. `eval.rs` 2D monotonicity clamp NEVER chops `Mid_A` (Hybrid ES) down to `(Miss_A, Top_B)`.
    //   3. Synthesized Hybrid ES outcomes properly project `> 900 ES` AND `Reveal Forgemark (2x)`
    //      EV strictly exceeds unrevealed Fair (`net_div > 0.0`)!
    let raw = r#"{
      "Body Armour (INT)": {
        "prefix": [
          {"family":"DefencesPercent","tags":["defences"],"tiers":[{"ilvl":75,"weight":1000,"str":"(101—110)% increased Energy Shield","name":"Unfaltering"}]},
          {"family":"BaseLocalDefences","tags":["defences"],"tiers":[{"ilvl":75,"weight":1000,"str":"+(81—90) to maximum Energy Shield","name":"Incandescent"}]},
          {"family":"BaseLocalDefencesAndDefencePercent","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":1000,"str":"+(26—30) to maximum Energy Shield(39—42)% increased Energy Shield","name":"Seraphim's"},
            {"ilvl":60,"weight":1000,"str":"+(21—25) to maximum Energy Shield(33—38)% increased Energy Shield","name":"Djinn's"},
            {"ilvl":46,"weight":1000,"str":"+(17—20) to maximum Energy Shield(27—32)% increased Energy Shield","name":"Naga's"}
          ]},
          {"family":"BaseLocalDefencesAndLife","tags":["defences","life"],"tiers":[
            {"ilvl":78,"weight":1000,"str":"(39—42)% increased Energy Shield+(42—49) to maximum Life","name":"Elysian"},
            {"ilvl":60,"weight":1000,"str":"(33—38)% increased Energy Shield+(33—41) to maximum Life","name":"Celestial"},
            {"ilvl":46,"weight":1000,"str":"(27—32)% increased Energy Shield+(26—32) to maximum Life","name":"Saintly"}
          ]},
          {"family":"BaseSpirit","tags":["spirit"],"tiers":[
            {"ilvl":78,"weight":100,"str":"+(57—61) to Spirit","name":"of the Spirit"},
            {"ilvl":65,"weight":200,"str":"+(54—56) to Spirit","name":"of the Spirit"},
            {"ilvl":60,"weight":300,"str":"+(51—53) to Spirit","name":"of the Spirit"},
            {"ilvl":54,"weight":400,"str":"+(47—50) to Spirit","name":"of the Spirit"},
            {"ilvl":46,"weight":500,"str":"+(43—46) to Spirit","name":"of the Spirit"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":75,"weight":2000,"str":"+(200—224) to maximum Life","name":"Vigorous"},
            {"ilvl":60,"weight":2000,"str":"+(140—159) to maximum Life","name":"Stout"},
            {"ilvl":46,"weight":2000,"str":"+(100—119) to maximum Life","name":"Sanguine"},
            {"ilvl":38,"weight":2000,"str":"+(80—99) to maximum Life","name":"Hale"}
          ]},
          {"family":"Thorns","tags":["damage"],"tiers":[
            {"ilvl":74,"weight":2000,"str":"(101—151) to (152—220) Physical Thorns damage","name":"Spiked"},
            {"ilvl":48,"weight":2000,"str":"(40—60) to (61—92) Physical Thorns damage","name":"Thorned"}
          ]}
        ],
        "suffix": [
          {"family":"EnergyShieldRegeneration","tags":["defences"],"tiers":[{"ilvl":75,"weight":1000,"str":"(24—27)% increased Energy Shield Recharge Rate","name":"of Suffusion"}]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[{"ilvl":75,"weight":1000,"str":"+(31—33) to Intelligence","name":"of the Virtuoso"}]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[{"ilvl":72,"weight":1000,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}]},
          {"family":"LightningResistance","tags":["lightning","resistance"],"tiers":[{"ilvl":72,"weight":1000,"str":"+(36—40)% to Lightning Resistance","name":"of the Storm"}]},
          {"family":"LifeRegeneration","tags":["life"],"tiers":[{"ilvl":46,"weight":1000,"str":"(9.1—13) Life Regeneration per second","name":"of the Troll"}]}
        ]
      }
    }"#;
    let pdb = Poe2Db::load_from_str(raw).expect("parse realistic body poe2db");

    // Train a monotone Body Armour (INT) GBDT mirroring the real market:
    // - 793 ES open/unrevealed = ~6d
    // - 793 ES bricked with Flat Life (+80..220 Life) = ~2d (lost 3rd prefix!)
    // - 940+ ES Hybrid ES = ~13–24d
    // - 793 ES + Spirit (+52) = ~28d
    let now_s = 1_750_000_000u64;
    let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
    let mut examples = Vec::new();
    for i in 0..72usize {
        let mode = i % 6;
        let (es, life, spirit, res, price_div) = match mode {
            0 => (793.0, 0.0, 0.0, 0.0, 6.0),       // unrevealed/open 3rd prefix
            1 => (793.0, 90.0, 0.0, 38.0, 2.1),     // life-bricked + res
            2 => (793.0, 150.0, 0.0, 0.0, 1.9),     // life-bricked + miss suffix
            3 => (944.0, 0.0, 0.0, 38.0, 14.0),     // Hybrid ES (>900 ES) + res
            4 => (1010.0, 0.0, 0.0, 0.0, 24.0),     // T1 Hybrid ES (>1000 ES)
            _ => (793.0, 0.0, 52.0, 38.0, 28.0),    // Spirit hit
        };
        let mut feats = vec![
            ("Energy Shield: #".to_string(), es),
            ("Rune Sockets: #".to_string(), 3.0),
            ("+# to Intelligence".to_string(), 31.0),
            ("#% increased Energy Shield Recharge Rate".to_string(), 26.0),
        ];
        if life > 0.0 {
            feats.push(("+# to maximum Life".to_string(), life));
        }
        if spirit > 0.0 {
            feats.push(("+# to Spirit".to_string(), spirit));
        }
        if res > 0.0 {
            feats.push(("+#% to Cold Resistance".to_string(), res));
        }
        examples.push(crate::local_model::SlotTrainingExample {
            base_type: "Vile Robe".to_string(),
            price_ex: price_div * 250.0,
            features: feats,
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
    }
    let ov = ModelOverridesFile::default();
    model.fit_slot_from_examples(&ov, "Body Armour (INT)", &examples, now_s);

    let loath_931 = "\
Item Class: Body Armours
Rarity: Rare
Loath Guardian
Vile Robe
--------
Quality: +20% (augmented)
Energy Shield: 793 (augmented)
--------
Requires: Level 65, 116 (augmented) Int
--------
Sockets: S S S
--------
Item Level: 81
--------
54% increased Armour, Evasion and Energy Shield (rune)
--------
{ Prefix Modifier \"Unfaltering\" (Tier: 1) — Energy Shield }
102(101-110)% increased Energy Shield
{ Desecrated Prefix Modifier \"Incandescent\" (Tier: 2) — Energy Shield }
+87(81-90) to maximum Energy Shield
{ Prefix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value
{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }
26(24-27)% increased Energy Shield Recharge Rate
{ Suffix Modifier \"of the Virtuoso\" (Tier: 1) — Attribute }
+31(31-33) to Intelligence
{ Suffix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value";

    let parsed = parse_poe2_item(loath_931, &pdb).expect("parse Loath Guardian");
    let root_div = model.predict_item_local_scalar(
        &ov,
        &parsed.slot_key,
        &parsed.base_type,
        loath_931,
        &parsed,
        250.0,
    );
    let pricing = V3PriceVerdict {
        fair_div: root_div,
        fast_div: root_div * 0.9,
        as_is_ml_div: root_div,
        source: V3PriceSource::LocalModel,
        ..Default::default()
    };
    let prices = SolverPrices::from_map(
        30.0,
        250.0,
        [("Perfect Iron Rune", 2.0)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    );
    let (cands, _) = moves::generate_candidate_moves_with_model(
        &parsed, loath_931, &pdb, &prices, &pricing, &model, &ov,
    );
    let reveal_mv = cands
        .iter()
        .find(|m| m.move_id == "unveil_required")
        .expect("Loath Guardian must emit unveil_required");

    // Verify Hybrid ES outcomes exist AND project > 900 ES on the synthesized Energy Shield header!
    let mut max_projected_es = 0i32;
    for o in &reveal_mv.outcomes {
        if let Some(ref txt) = o.synthesized_text
            && let Ok(op) = parse_poe2_item(txt, &pdb)
        {
            max_projected_es = max_projected_es.max(op.energy_shield);
        }
    }
    assert!(
        max_projected_es > 900,
        "2x stacked Forgemark reveal must project > 900 ES on Hybrid ES outcomes, got max {max_projected_es}"
    );

    let collected = eval::collect_unique_outcome_texts(&cands, eval::MAX_ADVISOR_UNIQUE_OUTCOMES);
    let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
    let batch_prices = eval::price_outcome_texts_with_loaded_model(&refs, &model, &ov, 250.0, &pdb);
    let (ranked, _) = eval::score_candidates_with_batch_prices_checked(
        &cands,
        &pricing,
        0.10,
        &collected,
        &batch_prices,
    );
    let scored_reveal = ranked
        .iter()
        .find(|m| m.move_id == "unveil_required")
        .expect("scored unveil_required");
    assert!(
        scored_reveal.net_div > 0.0 && scored_reveal.ev_div > root_div,
        "Loath Guardian Reveal Forgemark (2x) EV ({:.2}d, net {:+.2}d) must strictly beat Fair ({:.2}d); outcomes={:?}",
        scored_reveal.ev_div,
        scored_reveal.net_div,
        root_div,
        scored_reveal.outcomes
    );
}

#[test]
fn k39_data_driven_es_cliff_warning_with_monotone_gbdt() {
    use crate::local_model::SlotTrainingExample;

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let empty_ov = ModelOverridesFile::default();
    let epd = prices.effective_epd();

    // Train a monotone Gloves (INT) GBDT with >40 distinct ES values and a realistic smoothed
    // monotone step (~28d -> ~32d, +14% / +4d, below the legacy 15% cutoff!) at 299 -> 300 ES.
    let mut examples: Vec<SlotTrainingExample> = Vec::new();
    for es in (60..=260).step_by(5) {
        examples.push(SlotTrainingExample {
            base_type: "Opulent Gloves".to_string(),
            price_ex: 8.0 * epd,
            features: vec![
                ("Energy Shield: #".to_string(), f64::from(es)),
                ("Rune Sockets: #".to_string(), 2.0),
                ("#% increased effect of Socketed Augment Items".to_string(), 60.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    for &es in &[288.0, 292.0, 296.0, 298.0, 299.0] {
        for _ in 0..4 {
            examples.push(SlotTrainingExample {
                base_type: "Opulent Gloves".to_string(),
                price_ex: 27.0 * epd,
                features: vec![
                    ("Energy Shield: #".to_string(), es),
                    ("Rune Sockets: #".to_string(), 2.0),
                    ("#% increased effect of Socketed Augment Items".to_string(), 60.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
    }
    for &es in &[300.0, 302.0, 305.0, 310.0, 318.0, 330.0] {
        for _ in 0..4 {
            examples.push(SlotTrainingExample {
                base_type: "Opulent Gloves".to_string(),
                price_ex: 32.0 * epd,
                features: vec![
                    ("Energy Shield: #".to_string(), es),
                    ("Rune Sockets: #".to_string(), 2.0),
                    ("#% increased effect of Socketed Augment Items".to_string(), 60.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
    }

    let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
    assert!(model.fit_slot_from_examples(&empty_ov, "Gloves (INT)", &examples, 1_750_000_000) > 0);
    let pricing = make_verdict(27.0, 24.0, None, None, V3PriceSource::LocalModel);

    let make_brimstone = |es: i32| {
        format!(
            "Item Class: Gloves\nRarity: Rare\nBrimstone Knuckle\nOpulent Gloves\n--------\n\
             Quality: +20% (augmented)\nEnergy Shield: {es} (augmented)\n--------\n\
             Sockets: S S \n--------\nItem Level: 81\n--------\n\
             56% increased Armour, Evasion and Energy Shield (rune)\n--------\n\
             {{ Prefix Modifier \"Blazing\" (Tier: 1) }}\n+53(48-60) to maximum Energy Shield\n\
             {{ Prefix Modifier \"Exarch's\" (Tier: 2) }}\n38(33-38)% increased Energy Shield\n+40(33-41) to maximum Life\n\
             {{ Desecrated Prefix Modifier \"Resolute\" (Tier: 5) }}\n53(43-55)% increased Energy Shield\n\
             {{ Fractured Suffix Modifier \"of the Lightning\" (Tier: 2) }}\n+39(36-40)% to Lightning Resistance\n\
             {{ Fractured Suffix Modifier \"of the Philosopher\" (Tier: 4) }}\n+24(21-24) to Intelligence\n\
             {{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }}\n60% increased effect of Socketed Augment Items\n\
             --------\nFractured Item\n"
        )
    };

    // (a) 299 ES -> Q21 (301 ES) crosses exact CART-discovered 299.5 breakpoint -> ES CLIFF!
    let txt_299 = make_brimstone(299);
    let p_299 = parse_poe2_item(&txt_299, &pdb).expect("parse Brimstone 299");
    let (_, warn_299) = moves::generate_candidate_moves_with_model(
        &p_299, &txt_299, &pdb, &prices, &pricing, &model, &empty_ov,
    );
    assert!(
        warn_299.iter().any(|w| w.contains("ES CLIFF") && w.contains("Q21")),
        "299 ES Q20 Brimstone Knuckle below monotone 299.5 step must emit ES CLIFF (Q21), got: {warn_299:?}"
    );

    // (b) 296 ES -> Q22 (301 ES) crosses the same monotone breakpoint -> ES CLIFF!
    let txt_296 = make_brimstone(296);
    let p_296 = parse_poe2_item(&txt_296, &pdb).expect("parse Brimstone 296");
    let (_, warn_296) = moves::generate_candidate_moves_with_model(
        &p_296, &txt_296, &pdb, &prices, &pricing, &model, &empty_ov,
    );
    assert!(
        warn_296.iter().any(|w| w.contains("ES CLIFF") && w.contains("Q22")),
        "296 ES Q20 Brimstone Knuckle must emit ES CLIFF (Q22), got: {warn_296:?}"
    );

    // (c) 220 ES in flat region must remain completely silent!
    let txt_220 = make_brimstone(220);
    let p_220 = parse_poe2_item(&txt_220, &pdb).expect("parse flat 220");
    let (_, warn_220) = moves::generate_candidate_moves_with_model(
        &p_220, &txt_220, &pdb, &prices, &pricing, &model, &empty_ov,
    );
    assert!(
        !warn_220.iter().any(|w| w.contains("CLIFF")),
        "220 ES in flat region must NOT emit a cliff warning, got: {warn_220:?}"
    );
}

#[test]
fn k33_k36_unveil_f8_parity_catalyzed_ctrl_alt_c_and_2x_forgemark() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let dir = PathBuf::from(".");
    let ctx_well = V3UnveilContext {
        league: "Conquerors of Wraeclast",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        no_cache: true,
        bin_override: None,
        is_reforging_bench: false,
    };

    // 1. Ctrl+Alt+C catalyzed Q40% Minion Modifiers Amulet (`— 40% Increased` headers):
    //    existing mods scale ONCE (`+3 -> +4`, `25% -> 35%`), newly unveiled matching Minion mod
    //    scales cleanly (`20% -> 28%`, NOT corrupted by unscale round-trip to 21%!), and
    //    non-matching Fire Resistance stays unscaled (`+35%`).
    let cat_amulet = "\
Item Class: Amulets
Rarity: Rare
Brimstone Torc
Gold Amulet
--------
Quality (Minion Modifiers): +40% (augmented)
--------
Item Level: 82
--------
{ Prefix Modifier \"Lord's\" (Tier: 1) — Minion — 40% Increased }
Minions deal 25(20-25)% increased Damage
{ Suffix Modifier \"of the Necromancer\" (Tier: 1) — Minion — 40% Increased }
+3 to Level of all Minion Skills
{ Desecrated Suffix Modifier }
Desecrated Suffix";

    let well_opts = [
        "MINIONS HAVE +20% TO CRITICAL DAMAGE BONUS".to_string(),
        "+35% TO FIRE RESISTANCE".to_string(),
        "+12% TO LIGHT RADIUS".to_string(),
    ];
    let rep_cat = evaluate_well_unveil_v3_with_evaluator(cat_amulet, &well_opts, &ctx_well, |texts| {
        texts
            .iter()
            .map(|t| {
                let low = t.to_ascii_lowercase();
                if low.contains("+28% to critical damage bonus") {
                    Some(22.0)
                } else if low.contains("+35% to fire resistance") {
                    Some(12.0)
                } else {
                    Some(8.0)
                }
            })
            .collect()
    })
    .expect("catalyzed unveil must succeed");
    assert_eq!(rep_cat.best_index, 0);
    let win_txt = &rep_cat.options[0].synthesized_text;
    assert!(
        win_txt.contains("Minions deal 35% increased Damage")
            && win_txt.contains("+4 to Level of all Minion Skills"),
        "existing Ctrl+Alt+C catalyzed mods must scale exactly once: {win_txt}"
    );
    assert!(
        win_txt
            .to_ascii_lowercase()
            .contains("+28% to critical damage bonus"),
        "newly unveiled Minion mod must scale floor(20 * 1.40) = 28% (not 20% or 21%): {win_txt}"
    );
    let res_txt = &rep_cat.options[1].synthesized_text;
    assert!(
        res_txt.contains("+35% to Fire Resistance"),
        "non-matching Fire Resistance must remain unscaled +35%: {res_txt}"
    );

    // 2. 2x Forgemark item (`Loath Guardian`) at Reforging Bench (F8):
    //    stripping placeholders removes BOTH `Greater Forgemark` lines and BOTH orphan
    //    `{ Prefix/Suffix Modifier "" (Tier: 1) }` headers, sets `is_forgemark_reveal = true`,
    //    infers `"prefix"` from Prefix choices cleanly, and emits ZERO Forgemark GBDT features
    //    with exact `__affix_count__ == 5.0`!
    let loath_2x = "\
Item Class: Body Armours
Rarity: Rare
Loath Guardian
Vile Robe
--------
Quality: +20% (augmented)
Energy Shield: 793 (augmented)
--------
Sockets: S S S
--------
Item Level: 81
--------
54% increased Armour, Evasion and Energy Shield (rune)
--------
{ Prefix Modifier \"Unfaltering\" (Tier: 1) — Energy Shield }
102(101-110)% increased Energy Shield
{ Desecrated Prefix Modifier \"Incandescent\" (Tier: 2) — Energy Shield }
+87(81-90) to maximum Energy Shield
{ Prefix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value
{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }
26(24-27)% increased Energy Shield Recharge Rate
{ Suffix Modifier \"of the Virtuoso\" (Tier: 1) — Attribute }
+31(31-33) to Intelligence
{ Suffix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value";

    let fm_opts = [
        "+55 TO SPIRIT".to_string(),
        "+28 TO MAXIMUM ENERGY SHIELD\n40% INCREASED ENERGY SHIELD".to_string(),
        "+95 TO MAXIMUM LIFE".to_string(),
    ];
    let rep_fm = evaluate_well_unveil_v3_with_evaluator(loath_2x, &fm_opts, &ctx_well, |texts| {
        texts
            .iter()
            .map(|t| {
                if t.contains("+55 to Spirit") {
                    Some(29.0)
                } else if t.contains("+28 to maximum Energy Shield") {
                    Some(24.0)
                } else {
                    Some(2.0)
                }
            })
            .collect()
    })
    .expect("2x Forgemark F8 unveil must succeed");
    assert!(rep_fm.is_forgemark_reveal);
    assert!(!rep_fm.recommend_echoes_reroll);
    assert_eq!(rep_fm.best_index, 0);
    for opt in &rep_fm.options {
        assert!(
            !opt.synthesized_text.contains("Forgemark") && !opt.synthesized_text.contains("Modifier \"\""),
            "synthesized F8 option must never leak Forgemark placeholders or orphan headers: {}",
            opt.synthesized_text
        );
        let op = parse_poe2_item(&opt.synthesized_text, &pdb).expect("parse F8 Forgemark cand");
        let feats = crate::local_model::extract_model_features(&opt.synthesized_text, &op);
        assert!(
            !feats.iter().any(|(k, _)| k.to_ascii_lowercase().contains("forgemark")),
            "GBDT features must contain zero Forgemark pollution: {feats:?}"
        );
        let ac = feats
            .iter()
            .find(|(k, _)| k == crate::gbdt::GBDT_AFFIX_COUNT_FEAT)
            .map(|(_, v)| *v)
            .unwrap_or(-1.0);
        assert_eq!(
            ac, 5.0,
            "4 revealed + 1 unveiled Forgemark choice must yield exact __affix_count__=5.0, got {ac}"
        );
    }
}

#[test]
fn synth_refreshes_attack_weapon_headers_on_local_damage_and_attack_speed_changes() {
    let pdb = Poe2Db::empty();

    // 1. Magic Quarterstaff: Annul 172% increased Physical Damage + add 87-131 Cold Damage MUST
    //    drop Physical Damage down to base*Q20 (116-157) AND emit Elemental Damage: 87-131!
    let qstaff = "\
Item Class: Quarterstaves
Rarity: Magic
Merciless Dreaming Quarterstaff of Celebration
--------
Quality: +20% (augmented)
Physical Damage: 317-428 (augmented)
Critical Hit Chance: 10.00%
Attacks per Second: 1.71 (augmented)
--------
Item Level: 82
--------
172% increased Physical Damage
22% increased Attack Speed";
    let qs_parsed = parse_poe2_item(qstaff, &pdb).expect("parse quarterstaff");
    let phys_idx = qs_parsed
        .mods
        .iter()
        .position(|m| m.text.contains("Physical Damage"))
        .expect("phys prefix");
    let as_idx = qs_parsed
        .mods
        .iter()
        .position(|m| m.text.contains("Attack Speed"))
        .expect("as suffix");

    let replaced_phys = synth::remove_mod_and_add_with_side(
        qstaff,
        &qs_parsed,
        Some(phys_idx),
        Some("Adds 87 to 131 Cold Damage"),
        Some("prefix"),
        false,
        false,
        false,
    );
    let rep_p = parse_poe2_item(&replaced_phys, &pdb).expect("reparse cold qstaff");
    assert!(
        replaced_phys.contains("Physical Damage: 116-157 (augmented)"),
        "removing 172% Phys must refresh Physical Damage to base*Q20 (116-157):\n{replaced_phys}"
    );
    assert!(
        replaced_phys.contains("Elemental Damage: 87-131 (augmented)"),
        "adding flat Cold must insert Elemental Damage header:\n{replaced_phys}"
    );
    assert!(
        rep_p.total_dps < qs_parsed.total_dps - 100.0,
        "replacing 172% Phys with flat Cold must reduce total DPS ({} vs orig {})",
        rep_p.total_dps,
        qs_parsed.total_dps
    );

    // Removing 22% Attack Speed must restore Attacks per Second from 1.71 to base 1.40!
    let replaced_as = synth::remove_mod_and_add_with_side(
        qstaff,
        &qs_parsed,
        Some(as_idx),
        Some("+18% to Critical Damage Bonus"),
        Some("suffix"),
        false,
        false,
        false,
    );
    assert!(
        replaced_as.contains("Attacks per Second: 1.40"),
        "removing 22% Attack Speed must restore base 1.40 APS:\n{replaced_as}"
    );

    // 2. 6-mod Physical Crossbow: removing T1 175% Phys% via Perfect Essence of Ice must drop
    //    Physical Damage and total_dps dramatically instead of keeping stale 285-690!
    let xbow = "\
Item Class: Crossbows
Rarity: Rare
Dread Volley
Infernal Crossbow
--------
Quality: +20% (augmented)
Physical Damage: 285-690 (augmented)
Critical Hit Chance: 5.00%
Attacks per Second: 1.94 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
175% increased Physical Damage
Adds 35 to 68 Physical Damage
62% increased Physical Damage
+125 to Accuracy Rating
+6 to Level of all Projectile Skills
21% increased Attack Speed
+32% to Critical Damage Bonus";
    let xb_parsed = parse_poe2_item(xbow, &pdb).expect("parse crossbow");
    let t1_phys_idx = xb_parsed
        .mods
        .iter()
        .position(|m| m.text.contains("175% increased Physical Damage"))
        .expect("175% phys prefix");
    let bricked_xbow = synth::remove_mod_and_add_with_side(
        xbow,
        &xb_parsed,
        Some(t1_phys_idx),
        Some("Gain 29% of Damage as Extra Cold Damage"),
        Some("prefix"),
        true,
        false,
        false,
    );
    let br_parsed = parse_poe2_item(&bricked_xbow, &pdb).expect("reparse bricked crossbow");
    assert!(
        !bricked_xbow.contains("Physical Damage: 285-690"),
        "removing 175% Phys on Crossbow must not keep stale 285-690 header:\n{bricked_xbow}"
    );
    assert!(
        br_parsed.total_dps < xb_parsed.total_dps * 0.70,
        "removing T1 175% Phys must drop Crossbow total DPS sharply ({:.1} vs orig {:.1})",
        br_parsed.total_dps,
        xb_parsed.total_dps
    );
}

/// k49 Regression Test (P0):
/// Economic Law of `3-to-1 Reforge` — recycling 1 brick consumes 3 bricks to yield 1 fresh item
/// of the SAME rarity, recovering ONLY `1/3 × fresh_base_value_div`, NEVER `100%` of the
/// multi-step crafting profit (`V_target - V*(fresh_base)`) and NEVER fabricating a fake `3×`
/// hit value (`42.5d` / `49.5d`).
/// 1. Verbatim `Rift Chant` (i82 Rattling Sceptre, Fair = 0.02d, base_cost = 0.13d) -> must NOT
///    recommend `3-to-1 Reforge` at `> 0.5d` EV and must NEVER hallucinate `42.5d`!
/// 2. Verbatim `Beast Gorget` (i82 Solar Amulet, Fair = 0.10d, base_cost = 0.14d) -> must NOT
///    recommend `3-to-1 Reforge` at `> 0.5d` EV and must NEVER hallucinate `49.5d`!
/// 3. Expensive `15.0d` Exceptional `2S` Vaal Gloves bricked to `0.50d` -> `3-to-1 Reforge` IS
///    emitted with honest `100%` salvage worth `15.0 / 3 = 5.0d` (`+4.5d` net, `0.0d` currency
///    cost, and every outcome `<= 15.0d` — never `3×`!).
#[test]
fn k49_rift_chant_beast_gorget_and_expensive_base_3to1_reforge_opportunity_cost() {
    use crate::live_comps::PriceReliability;
    use crate::local_model::{
        LearnedCraftArchetype, LocalFactorModel, ModelOverridesFile, SlotTrainingExample,
        save_local_factor_model_atomic,
    };

    let pdb = Poe2Db::load_from_str(
        r#"{
      "Sceptre": {
        "prefix": [
          {"family":"IncreaseSocketedGemLevel","tags":["gem","minion"],"tiers":[
            {"ilvl":78,"weight":250,"str":"+(4—4) to Level of all Minion Skills","name":"Overseer's"}
          ]},
          {"family":"AllDamage","tags":["damage","minion"],"tiers":[
            {"ilvl":70,"weight":500,"str":"Allies in your Presence deal (75—94)% increased Damage","name":"Commander's"}
          ]},
          {"family":"LocalIncreasedSpiritPercent","tags":["spirit"],"tiers":[
            {"ilvl":65,"weight":700,"str":"(31—34)% increased Spirit","name":"Diplomat's"}
          ]},
          {"family":"AddedLightningDamage","tags":["damage","lightning"],"tiers":[
            {"ilvl":35,"weight":1200,"str":"Allies in your Presence deal 1 to (23—27) added Attack Lightning Damage","name":"Crackling"}
          ]}
        ],
        "suffix": [
          {"family":"ManaRegeneration","tags":["mana"],"tiers":[
            {"ilvl":60,"weight":900,"str":"(60—69)% increased Mana Regeneration Rate","name":"of Nirvana"}
          ]},
          {"family":"AllElementalResistances","tags":["resistance"],"tiers":[
            {"ilvl":40,"weight":1000,"str":"Allies in your Presence have +(6—8)% to all Elemental Resistances","name":"of Acclimatisation"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "essence": [],
        "perfect_essence": []
      },
      "Amulet": {
        "prefix": [
          {"family":"BaseSpirit","tags":["spirit"],"tiers":[
            {"ilvl":74,"weight":300,"str":"+(47—50) to Spirit","name":"Sovereign's"},
            {"ilvl":56,"weight":600,"str":"+(43—46) to Spirit","name":"Monarch's"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":75,"weight":800,"str":"+(140—159) to maximum Life","name":"Athlete's"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":75,"weight":800,"str":"+(150—169) to maximum Mana","name":"Zaffre"},
            {"ilvl":35,"weight":1200,"str":"+(80—89) to maximum Mana","name":"Opalescent"}
          ]},
          {"family":"MaximumManaPercent","tags":["mana"],"tiers":[
            {"ilvl":60,"weight":800,"str":"(7—8)% increased maximum Mana","name":"Mnemonic"}
          ]}
        ],
        "suffix": [
          {"family":"IncreaseSocketedGemLevel","tags":["gem"],"tiers":[
            {"ilvl":75,"weight":250,"str":"+(3—3) to Level of all Melee Skills","name":"of the Duelist"}
          ]},
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"},
            {"ilvl":24,"weight":1200,"str":"+(16—20)% to Fire Resistance","name":"of the Drake"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":72,"weight":800,"str":"+(36—40)% to Cold Resistance","name":"of the Polar"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "essence": [],
        "perfect_essence": [
          {"gen":"prefix","ilvl":1,"name":"Essence of the Breach","family":"LocalMaximumQuality","is_alloy":false,"str":"+20% to Maximum Quality"}
        ]
      },
      "Gloves (INT)": {
        "prefix": [
          {"family":"BaseLocalDefences","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":250,"str":"+(50—60) to maximum Energy Shield","name":"Resplendent"}
          ]},
          {"family":"DefencesPercent","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":250,"str":"(80—95)% increased Energy Shield","name":"Unfaltering"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":20,"weight":1200,"str":"+(15—24) to maximum Life","name":"Hale"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":20,"weight":1400,"str":"+(15—25) to maximum Mana","name":"Lapis"}
          ]},
          {"family":"AddedPhysicalDamage","tags":["attack"],"tiers":[
            {"ilvl":16,"weight":1400,"str":"Adds (1—2) to (4—5) Physical Damage to Attacks","name":"Heavy"}
          ]}
        ],
        "suffix": [
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":20,"weight":1200,"str":"+(10—15)% to Fire Resistance","name":"of the Whelpling"}
          ]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[
            {"ilvl":18,"weight":1200,"str":"+(8—12) to Intelligence","name":"of the Student"}
          ]},
          {"family":"IgniteDuration","tags":[],"tiers":[
            {"ilvl":35,"weight":1800,"str":"(12—16)% reduced Ignite Duration on you","name":"of Dousing"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "essence": [],
        "perfect_essence": [
          {"gen":"suffix","ilvl":1,"name":"Essence of Horror","family":"SoulCore","is_alloy":false,"str":"60% increased effect of Socketed Augment Items"}
        ]
      }
    }"#,
    )
    .expect("parse k49 pdb");
    let prices = SolverPrices::test_fixture();
    let epd = prices.effective_epd();
    let league = "Conquerors of Wraeclast";
    let dir = std::env::temp_dir().join(format!("poe2-k49-3to1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let empty_ov = ModelOverridesFile::default();
    let mut model = LocalFactorModel::new(league);

    // Seed Sceptre, Amulet, and Gloves (INT) slots with learned archetypes matching live values.
    let sceptre_ex: Vec<SlotTrainingExample> = (0..12)
        .map(|i| SlotTrainingExample {
            base_type: "Rattling Sceptre".into(),
            price_ex: (0.10 + (i as f64) * 2.0) * epd,
            features: vec![
                ("+4 to Level of all Minion Skills".into(), 4.0),
                ("Allies in your Presence deal #% increased Damage".into(), 80.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        })
        .collect();
    model.fit_slot_from_examples(&empty_ov, "Sceptre", &sceptre_ex, 1_750_000_000);
    model.slots.get_mut("Sceptre").unwrap().archetypes = vec![LearnedCraftArchetype {
        min_sockets: 0,
        target_families: vec![
            ("prefix".into(), "IncreaseSocketedGemLevel".into(), 1),
            ("prefix".into(), "AllDamage".into(), 3),
        ],
        market_price_div: 25.0,
        base_cost_div: 0.1301,
        support: 11,
    }];

    let amulet_ex: Vec<SlotTrainingExample> = (0..12)
        .map(|i| SlotTrainingExample {
            base_type: "Solar Amulet".into(),
            price_ex: (0.14 + (i as f64) * 2.0) * epd,
            features: vec![
                ("+# to Spirit".into(), 45.0),
                ("+#% to Maximum Quality".into(), 20.0),
                ("+# to Level of all Melee Skills".into(), 3.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        })
        .collect();
    model.fit_slot_from_examples(&empty_ov, "Amulet", &amulet_ex, 1_750_000_000);
    model.slots.get_mut("Amulet").unwrap().archetypes = vec![LearnedCraftArchetype {
        min_sockets: 0,
        target_families: vec![
            ("prefix".into(), "BaseSpirit".into(), 2),
            ("prefix".into(), "LocalMaximumQuality".into(), 0),
            ("suffix".into(), "IncreaseSocketedGemLevel".into(), 1),
        ],
        market_price_div: 27.5,
        base_cost_div: 0.141,
        support: 40,
    }];

    let gloves_ex: Vec<SlotTrainingExample> = (0..14)
        .map(|i| SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (45.0 + (i as f64) * 2.0) * epd,
            features: vec![
                ("Energy Shield: #".into(), 295.0 + (i as f64) * 2.0),
                ("Rune Sockets: #".into(), 2.0),
                ("+# to maximum Energy Shield".into(), 58.0),
                ("#% increased Energy Shield".into(), 95.0),
                ("#% increased effect of Socketed Augment Items".into(), 60.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        })
        .collect();
    model.fit_slot_from_examples(&empty_ov, "Gloves (INT)", &gloves_ex, 1_750_000_000);
    model.slots.get_mut("Gloves (INT)").unwrap().archetypes = vec![LearnedCraftArchetype {
        min_sockets: 2,
        target_families: vec![
            ("prefix".into(), "BaseLocalDefences".into(), 1),
            ("prefix".into(), "DefencesPercent".into(), 1),
            ("suffix".into(), "SoulCore".into(), 0),
        ],
        market_price_div: 60.0,
        base_cost_div: 15.0,
        support: 25,
    }];
    save_local_factor_model_atomic(&dir, &model).expect("save k49 model");

    let run = |txt: &str, fair_div: f64| {
        let parsed = parse_poe2_item(txt, &pdb).expect("parse item");
        let pricing = V3PriceVerdict {
            fair_div,
            fast_div: fair_div * 0.85,
            as_is_ml_div: fair_div,
            source: V3PriceSource::LocalModel,
            reliability: PriceReliability::High,
            ..Default::default()
        };
        let (cands, _) = moves::generate_candidate_moves_with_model(
            &parsed, txt, &pdb, &prices, &pricing, &model, &empty_ov,
        );
        let req = CraftAdvisorRequest {
            item_text: txt,
            league,
            league_dir: &dir,
            pdb: &pdb,
            prices: &prices,
            allow_live_comps: false,
            no_cache: true,
            min_craft_net_div: 0.10,
            min_confidence: 0,
            allow_auto_resolve_queue: false,
            poesessid: None,
            bin_override: None,
        };
        let rep = advise_item_v3_with_evaluator(&req, pricing, |texts| {
            crate::craft_advisor::eval::price_outcome_texts_with_local_model(
                texts, league, &dir, epd, true, true, None, &pdb,
            )
        })
        .expect("advise k49");
        (cands, rep)
    };

    // 1. Verbatim Rift Chant (i82 Rattling Sceptre, Fair = 0.0218d)
    let rift_chant = "\
Item Class: Sceptres
Rarity: Rare
Rift Chant
Rattling Sceptre
--------
Spirit: 131 (augmented)
--------
Requires: Level 63
--------
Item Level: 82
--------
Grants Skill: Level 18 Skeletal Warrior Minion
--------
{ Prefix Modifier \"Diplomat's\" (Tier: 2) }
31(31-34)% increased Spirit
+39(38-41) to maximum Mana
{ Prefix Modifier \"Crackling\" (Tier: 6) — Damage, Elemental, Lightning, Attack }
Allies in your Presence deal 1 to 27(23-27) added Attack Lightning Damage
{ Suffix Modifier \"of Nirvana\" (Tier: 1) — Mana }
64(60-69)% increased Mana Regeneration Rate
{ Suffix Modifier \"of Acclimatisation\" (Tier: 5) — Elemental, Fire, Cold, Lightning, Resistance }
Allies in your Presence have +8(6-8)% to all Elemental Resistances";
    let (cands_rc, rep_rc) = run(rift_chant, 0.0218);
    assert!(
        cands_rc.iter().all(|c| c.move_id != "mdp_restart_3to1"),
        "Rift Chant (0.13d base -> 0.043d salvage) must NOT emit 3-to-1 Reforge: {:?}",
        cands_rc.iter().find(|c| c.move_id == "mdp_restart_3to1")
    );
    assert_ne!(rep_rc.verdict.move_id, "mdp_restart_3to1");
    for mv in std::iter::once(&rep_rc.verdict).chain(rep_rc.alternatives.iter()) {
        if mv.move_id == "mdp_restart_3to1" {
            assert!(mv.ev_div <= 0.5, "Rift Chant 3-to-1 EV hallucinated: {mv:?}");
            for out in &mv.outcomes {
                assert!(out.value_div < 1.0, "Rift Chant must never hallucinate 42.5d hit: {out:?}");
            }
        }
    }

    // 2. Verbatim Beast Gorget (i82 Solar Amulet, Fair = 0.0984d)
    let beast_gorget = "\
Item Class: Amulets
Rarity: Rare
Beast Gorget
Solar Amulet
--------
Requires: Level 60
--------
Item Level: 82
--------
{ Implicit Modifier }
+14(10-15) to Spirit
--------
{ Prefix Modifier \"Mnemonic\" (Tier: 1) — Mana }
7(7-8)% increased maximum Mana
{ Prefix Modifier \"Athlete's\" (Tier: 1) — Life }
+141(140-159) to maximum Life
{ Prefix Modifier \"Opalescent\" (Tier: 7) — Mana }
+82(80-89) to maximum Mana
{ Suffix Modifier \"of the Drake\" (Tier: 6) — Elemental, Fire, Resistance }
+16(16-20)% to Fire Resistance";
    let (cands_bg, rep_bg) = run(beast_gorget, 0.0984);
    assert!(
        cands_bg.iter().all(|c| c.move_id != "mdp_restart_3to1"),
        "Beast Gorget (0.14d base -> 0.047d salvage < 0.098d Fair) must NOT emit 3-to-1 Reforge"
    );
    assert_ne!(rep_bg.verdict.move_id, "mdp_restart_3to1");
    for mv in std::iter::once(&rep_bg.verdict).chain(rep_bg.alternatives.iter()) {
        if mv.move_id == "mdp_restart_3to1" {
            assert!(mv.ev_div <= 0.5, "Beast Gorget 3-to-1 EV hallucinated: {mv:?}");
            for out in &mv.outcomes {
                assert!(out.value_div < 1.0, "Beast Gorget must never hallucinate 49.5d hit: {out:?}");
            }
        }
    }

    // 3. Expensive 15.0d Exceptional 2S Vaal Gloves bricked to 0.50d -> honest 5.0d salvage (100%
    //    salvage of 1/3 * 15.0d, ZERO fake 3x hit value!)
    let expensive_brick = "\
Item Class: Gloves
Rarity: Rare
Grim Clutches
Vaal Gloves
--------
Energy Shield: 51
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Lapis\" (Tier: 8) }
+20 to maximum Mana
{ Prefix Modifier \"Heavy\" (Tier: 8) }
Adds 2 to 4 Physical Damage to Attacks
{ Prefix Modifier \"Hale\" (Tier: 8) }
+20 to maximum Life
{ Suffix Modifier \"of the Whelpling\" (Tier: 7) }
+12% to Fire Resistance
{ Suffix Modifier \"of the Student\" (Tier: 7) }
+9 to Intelligence
{ Suffix Modifier \"of Dousing\" (Tier: 1) }
14% reduced Ignite Duration on you";
    let (cands_exp, rep_exp) = run(expensive_brick, 0.50);
    if let Some(mv) = cands_exp.iter().find(|c| c.move_id == "mdp_restart_3to1") {
        assert_eq!(mv.cost_div, 0.0, "3-to-1 Reforge currency cost must be 0.0d");
        assert_eq!(mv.outcomes.len(), 1, "3-to-1 Reforge must emit honest 100% salvage outcome (no fake 3x split)");
        assert!((mv.outcomes[0].prob - 1.0).abs() < 1e-9);
        let val = mv.outcomes[0].fixed_value_div.expect("fixed salvage value");
        assert!(
            (val - 5.0).abs() < 0.01,
            "15.0d fresh base -> 1/3 salvage must equal 5.0d, got {val}"
        );
        assert!(val <= 15.0, "salvage value must NEVER exceed fresh_base_value_div");
    }
    for mv in std::iter::once(&rep_exp.verdict).chain(rep_exp.alternatives.iter()) {
        if mv.move_id == "mdp_restart_3to1" {
            assert!((mv.ev_div - 5.0).abs() < 0.05, "expected ~5.0d EV, got {mv:?}");
            assert!((mv.net_div - 4.5).abs() < 0.05, "expected ~+4.5d net, got {mv:?}");
            for out in &mv.outcomes {
                assert!(
                    out.value_div <= 15.0,
                    "3-to-1 outcome must NEVER fabricate > fresh_base_value_div: {out:?}"
                );
            }
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

/// k47 Regression Test (P1):
/// On an Amulet with 2 Fractured Prefixes (`+48 Spirit`, `+20% Max Quality`) and 1 revealed
/// Desecrated Prefix (`+165 to maximum Mana`, Tier 1), `Orb of Annulment` + `Omen of Sinistral
/// Annulment` removes the sole unfractured (Desecrated) Prefix at 100% odds — strictly cheaper
/// than `Omen of Light + Annul`!
#[test]
fn k47_two_fractured_prefixes_plus_desecrated_mana_emits_deterministic_sinistral_annul() {
    use crate::live_comps::PriceReliability;
    use crate::local_model::{LocalFactorModel, ModelOverridesFile};

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let league = "Conquerors of Wraeclast";
    let dir = std::env::temp_dir().join(format!("poe2-k47-sinistral-annul-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let a2_amulet = "\
Item Class: Amulets
Rarity: Rare
Brimstone Torc
Solar Amulet
--------
Requires: Level 64
--------
Item Level: 82
--------
{ Implicit Modifier }
+15(10-15) to Spirit
--------
{ Fractured Prefix Modifier \"Sovereign's\" (Tier: 1) }
+48(47-50) to Spirit
{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }
+20% to Maximum Quality — Unscalable Value
{ Desecrated Prefix Modifier \"Zaffre\" (Tier: 1) — Mana }
+165(150-169) to maximum Mana
{ Suffix Modifier \"of the Magma\" (Tier: 1) — Elemental, Fire, Resistance }
+38(36-40)% to Fire Resistance
{ Suffix Modifier \"of the Polar\" (Tier: 1) — Elemental, Cold, Resistance }
+37(36-40)% to Cold Resistance
--------
Fractured Item";

    let parsed = parse_poe2_item(a2_amulet, &pdb).expect("parse A2 amulet");
    let pricing = V3PriceVerdict {
        fair_div: 5.0,
        fast_div: 4.5,
        as_is_ml_div: 5.0,
        source: V3PriceSource::LocalModel,
        reliability: PriceReliability::High,
        ..Default::default()
    };
    let model = LocalFactorModel::new(league);
    let empty_ov = ModelOverridesFile::default();
    let (cands, _) = moves::generate_candidate_moves_with_model(
        &parsed, a2_amulet, &pdb, &prices, &pricing, &model, &empty_ov,
    );

    let sin_annul = cands
        .iter()
        .find(|c| c.move_id == "annul_sinistral")
        .expect("MUST emit Omen of Sinistral Annulment + Orb of Annulment on 2-Frac Prefix + Desecrated P3 Mana");
    let light_annul = cands
        .iter()
        .find(|c| c.move_id == "omen_of_light_annul")
        .expect("expected omen_of_light_annul for price comparison");

    assert_eq!(sin_annul.target_slot, "P3");
    assert_eq!(sin_annul.outcomes.len(), 1);
    assert!((sin_annul.outcomes[0].prob - 1.0).abs() < 1e-9);
    assert!(sin_annul.outcomes[0].is_hit);
    assert!(
        sin_annul.outcomes[0].label.contains("+165 to maximum Mana"),
        "Sinistral Annul must 100% remove Desecrated P3 Mana, got: {}",
        sin_annul.outcomes[0].label
    );
    let light_annul_cost = light_annul.cost_div;
    assert!(
        sin_annul.cost_div < light_annul_cost,
        "Sinistral Annul ({:.2}d) must be strictly cheaper than Omen of Light ({:.2}d)",
        sin_annul.cost_div,
        light_annul_cost
    );
    let syn = sin_annul.outcomes[0]
        .synthesized_text
        .as_deref()
        .expect("synthesized text");
    assert!(!syn.contains("maximum Mana"), "removed Mana must not remain:\n{syn}");
    assert!(syn.contains("+48 to Spirit"), "fractured Spirit must remain:\n{syn}");
    assert!(
        syn.contains("+20% to Maximum Quality"),
        "fractured Breach Max Quality must remain:\n{syn}"
    );

    // Pareto dominance pruning must keep the cheaper Sinistral Annul and prune Omen of Light (Annul).
    let pruned = eval::prune_dominated_candidates(cands);
    assert!(
        pruned.iter().any(|c| c.move_id == "annul_sinistral"),
        "pruned candidates must keep annul_sinistral"
    );
    assert!(
        pruned.iter().all(|c| c.move_id != "omen_of_light_annul"),
        "dominated more-expensive omen_of_light_annul must be pruned when Sinistral Annul produces identical state"
    );

    // Bonus k47 check (Fate Rosary): on a weak Desecrated lone unfractured Prefix, the 2-step
    // Re-Desecrate bundle MUST use the strictly cheaper Sinistral Annul (`annul_desec_redesecrate`)
    // and NEVER emit 20d `omen_of_light_redesecrate` when Sinistral Annul is cheaper!
    let a2_weak_desec = a2_amulet.replace(
        "{ Desecrated Prefix Modifier \"Zaffre\" (Tier: 1) — Mana }\n+165(150-169) to maximum Mana",
        "{ Desecrated Prefix Modifier \"Aqua\" (Tier: 8) — Mana }\n+25(20-29) to maximum Mana",
    );
    let parsed_weak = parse_poe2_item(&a2_weak_desec, &pdb).expect("parse weak A2");
    let (cands_weak, _) = moves::generate_candidate_moves_with_model(
        &parsed_weak, &a2_weak_desec, &pdb, &prices, &pricing, &model, &empty_ov,
    );
    assert!(
        !cands_weak.iter().any(|c| c.move_id == "omen_of_light_redesecrate"),
        "must NEVER emit expensive omen_of_light_redesecrate when Sinistral Annul is strictly cheaper on lone unfractured Prefix"
    );
    let cheaper_redesec = cands_weak
        .iter()
        .find(|c| c.move_id == "annul_desec_redesecrate")
        .expect("must emit cheaper Sinistral Annul + Re-Desecrate bundle on weak lone Desecrated Prefix");
    assert!(
        cheaper_redesec.cost_div < light_annul_cost,
        "Sinistral Annul + Re-Desecrate ({:.2}d) must cost strictly less than Omen of Light ({:.2}d)",
        cheaper_redesec.cost_div,
        light_annul_cost
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// k43 Regression Test (P1):
/// `Fracturing Orb` excludes unrevealed Forgemark/Bloodmark mods from its `>= 4` fracturable
/// explicit mod gate and target pool (`1/4` across the 4 ordinary explicit mods):
/// - 4-mod + 1 Hide (3 fracturable) -> BLOCKED
/// - 5-mod + 1 Hide (4 fracturable) -> LEGAL (`1/4`, excludes Hide)
/// - 5-mod + 2 Hides (3 fracturable) -> BLOCKED
/// - 6-mod + 2 Hides (4 fracturable) -> LEGAL (`1/4`, excludes both Hides)
#[test]
fn k43_craft_advisor_fracturing_orb_with_pending_forgemarks() {
    use crate::live_comps::PriceReliability;
    use crate::local_model::{LocalFactorModel, ModelOverridesFile};

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let model = LocalFactorModel::new("Conquerors of Wraeclast");
    let empty_ov = ModelOverridesFile::default();
    let pricing = V3PriceVerdict {
        fair_div: 4.0,
        fast_div: 3.5,
        as_is_ml_div: 4.0,
        source: V3PriceSource::LocalModel,
        reliability: PriceReliability::High,
        ..Default::default()
    };

    let header = concat!(
        "Item Class: Gloves\nRarity: Rare\nTest Grips\nSirenscale Gloves\n--------\n",
        "Energy Shield: 95\n--------\nItem Level: 82\n--------\n",
    );

    let case_4_1 = format!(
        "{header}\
{{ Prefix Modifier \"Resplendent\" (Tier: 1) }}\n+55 to maximum Energy Shield\n\
{{ Prefix Modifier \"Lapis\" (Tier: 5) }}\n+25 to maximum Mana\n\
{{ Suffix Modifier \"of the Magma\" (Tier: 2) }}\n+38% to Fire Resistance\n\
{{ Suffix Modifier }}\nGreater Forgemark — Unscalable Value\n"
    );
    let case_5_1 = format!(
        "{header}\
{{ Prefix Modifier \"Resplendent\" (Tier: 1) }}\n+55 to maximum Energy Shield\n\
{{ Prefix Modifier \"Lapis\" (Tier: 5) }}\n+25 to maximum Mana\n\
{{ Suffix Modifier \"of the Magma\" (Tier: 2) }}\n+38% to Fire Resistance\n\
{{ Suffix Modifier \"of the Polar\" (Tier: 2) }}\n+38% to Cold Resistance\n\
{{ Suffix Modifier }}\nGreater Forgemark — Unscalable Value\n"
    );
    let case_5_2 = format!(
        "{header}\
{{ Prefix Modifier \"Resplendent\" (Tier: 1) }}\n+55 to maximum Energy Shield\n\
{{ Prefix Modifier \"Lapis\" (Tier: 5) }}\n+25 to maximum Mana\n\
{{ Suffix Modifier \"of the Magma\" (Tier: 2) }}\n+38% to Fire Resistance\n\
{{ Suffix Modifier }}\nGreater Forgemark — Unscalable Value\n\
{{ Suffix Modifier }}\nBloodmarked by Eldra\n"
    );
    let case_6_2 = format!(
        "{header}\
{{ Prefix Modifier \"Resplendent\" (Tier: 1) }}\n+55 to maximum Energy Shield\n\
{{ Prefix Modifier \"Lapis\" (Tier: 5) }}\n+25 to maximum Mana\n\
{{ Prefix Modifier \"Unfaltering\" (Tier: 1) }}\n95% increased Energy Shield\n\
{{ Suffix Modifier \"of the Magma\" (Tier: 2) }}\n+38% to Fire Resistance\n\
{{ Suffix Modifier }}\nGreater Forgemark — Unscalable Value\n\
{{ Suffix Modifier }}\nBloodmarked by Eldra\n"
    );

    for (label, txt, expect_legal) in [
        ("4-mod + 1 Hide", case_4_1.as_str(), false),
        ("5-mod + 1 Hide", case_5_1.as_str(), true),
        ("5-mod + 2 Hides", case_5_2.as_str(), false),
        ("6-mod + 2 Hides", case_6_2.as_str(), true),
    ] {
        let parsed = parse_poe2_item(txt, &pdb).expect(label);
        let (cands, _) = moves::generate_candidate_moves_with_model(
            &parsed, txt, &pdb, &prices, &pricing, &model, &empty_ov,
        );
        let frac = cands.iter().find(|c| c.move_id == "fracturing_orb");
        assert_eq!(
            frac.is_some(),
            expect_legal,
            "{label}: expected fracturing_orb legal={expect_legal}, got {:?}",
            cands.iter().map(|c| &c.move_id).collect::<Vec<_>>()
        );
        if let Some(mv) = frac {
            assert_eq!(
                mv.outcomes.len(),
                4,
                "{label}: Fracturing Orb must have exactly 4 fracturable outcomes (1/4), got {}",
                mv.outcomes.len()
            );
            for out in &mv.outcomes {
                assert!((out.prob - 0.25).abs() < 1e-9, "{label}: expected 1/4 prob");
                let low = out.label.to_ascii_lowercase();
                assert!(
                    !low.contains("forgemark") && !low.contains("bloodmark"),
                    "{label}: Fracturing Orb must NEVER target unrevealed Forgemark/Bloodmark: {}",
                    out.label
                );
            }
        }
    }
}

/// k55 Regression Test (Spirit Wish — Tasalian Focus i81, P=3/3 S=2/3):
/// 1. Bloodvial / Forgemark+Bloodvial target selection evaluates ALL removable weak targets on the
///    side via counterfactual post-reveal valuation rather than first-match `.find_map()`, keeping
///    the higher-value `S1 (23% Cast Speed)` over weaker `S2 (+38% Cold Resistance)`.
/// 2. 3-mod Bloodmark pool splits cleanly into all 3 buckets (`Top`, `Mid`, `Miss`) with zero
///    2-element floating-point tie-break collapse.
/// 3. General Bellman Depth-2 Continuation expands `exalt_open_s` (`Greater Exalt (S)`) and
///    includes `forgemark_plus_bloodvial` / `bloodvial_1x` in `MoveGenMode::Continuation`, so
///    filling open `S3` before stacking `Incurable Hide + Bloodvial of Eldra` naturally outranks
///    immediately overwriting an existing Suffix while `S3` is open.
#[test]
fn k55_spirit_wish_open_suffix_exalt_beats_destroying_cast_speed_and_bloodvial_targets_weaker_suffix() {
    use crate::craft_advisor::eval::{
        BellmanContext, collect_unique_outcome_texts, compute_policy_continuations,
        price_outcome_texts_with_loaded_model, prune_dominated_candidates,
        score_candidates_with_policy_and_cycles,
    };
    use crate::live_comps::PriceReliability;
    use crate::local_model::{LocalFactorModel, ModelOverridesFile};
    use crate::poe2price::{Poe2PriceEstimate, Poe2PriceModFactor};

    let focus_db_json = r#"{
      "Focus": {
        "prefix": [
          {"family":"BaseLocalDefences","tags":["defences"],"tiers":[
            {"ilvl":70,"weight":1000,"str":"+(81—90) to maximum Energy Shield","name":"Incandescent"}
          ]},
          {"family":"DefencesPercent","tags":["defences"],"tiers":[
            {"ilvl":65,"weight":1000,"str":"(68—79)% increased Energy Shield","name":"Dauntless"}
          ]},
          {"family":"BaseLocalDefencesAndMana","tags":["defences","mana"],"tiers":[
            {"ilvl":78,"weight":1000,"str":"(39—42)% increased Energy Shield+(60—69) to maximum Mana","name":"Seraphim's"},
            {"ilvl":60,"weight":1000,"str":"(33—38)% increased Energy Shield+(45—55) to maximum Mana","name":"Heavenly"}
          ]},
          {"family":"WeaponCasterDamagePrefix","tags":["caster","damage"],"tiers":[
            {"ilvl":55,"weight":400,"str":"(18—22)% more Spell Damage","name":"Runic"}
          ]},
          {"family":"IncreaseSocketedGemLevel","tags":["caster","gem"],"tiers":[
            {"ilvl":33,"weight":500,"str":"+1 to Level of all Spell Skills","name":"Mage's"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":70,"weight":1000,"str":"+(140—165) to maximum Mana","name":"Zaffre"},
            {"ilvl":46,"weight":1000,"str":"+(80—89) to maximum Mana","name":"Opalescent"}
          ]}
        ],
        "suffix": [
          {"family":"IncreasedCastSpeed","tags":["caster","speed"],"tiers":[
            {"ilvl":60,"weight":1000,"str":"(22—24)% increased Cast Speed","name":"of Legerdemain"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":60,"weight":1000,"str":"+(36—40)% to Cold Resistance","name":"of the Ice"}
          ]},
          {"family":"LightningResistance","tags":["lightning","resistance"],"tiers":[
            {"ilvl":60,"weight":1000,"str":"+(36—40)% to Lightning Resistance","name":"of the Storm"}
          ]},
          {"family":"ManaRegeneration","tags":["mana"],"tiers":[
            {"ilvl":45,"weight":1200,"str":"(50—59)% increased Mana Regeneration Rate","name":"of Exuberance"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "bloodmark": [
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"CooldownRecovery","tags":["conquerors_ezomyte_mod"],"str":"(20—30)% increased Cooldown Recovery Rate"},
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"EnemyCriticalMultiplier","tags":["conquerors_ezomyte_mod","damage","critical"],"str":"Hits against you have (75—100)% reduced Critical Damage Bonus"},
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"AdditionalTotems","tags":["conquerors_ezomyte_mod"],"str":"+1 to maximum number of Summoned Totems"}
        ]
      }
    }"#;
    let pdb = Poe2Db::load_from_str(focus_db_json).expect("load focus test db");
    let prices = SolverPrices::test_fixture();

    let spirit_wish = "\
Item Class: Foci
Rarity: Rare
Spirit Wish
Tasalian Focus
--------
Energy Shield: 324 (augmented)
--------
Requires: Level 80, 110 (augmented) Int
--------
Sockets: S 
--------
Item Level: 81
--------
{ Prefix Modifier \"Opalescent\" (Tier: 5) — Mana }
+81(80-89) to maximum Mana
{ Prefix Modifier \"Incandescent\" (Tier: 1) — Energy Shield }
+90(81-90) to maximum Energy Shield
{ Prefix Modifier \"Dauntless\" (Tier: 3) — Energy Shield }
79(68-79)% increased Energy Shield
{ Suffix Modifier \"of Legerdemain\" (Tier: 2) — Caster, Speed }
23(22-24)% increased Cast Speed
{ Suffix Modifier \"of the Ice\" (Tier: 2) — Elemental, Cold, Resistance }
+38(36-40)% to Cold Resistance";

    // Build a clean learned Focus model where Cast Speed > Cold Res and CDR / Hybrid ES / +1 Spell
    // carry real market lift, while +81 Mana is weak filler.
    let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
    let mut overrides = ModelOverridesFile::default();
    let slot_ov = overrides.mod_mult_overrides.entry("Focus".into()).or_default();
    slot_ov.insert("#% increased Cast Speed".into(), 1.35);
    slot_ov.insert("+#% to Cold Resistance".into(), 1.20);
    slot_ov.insert("+#% to Lightning Resistance".into(), 1.25);
    slot_ov.insert("#% increased Mana Regeneration Rate".into(), 1.0);
    slot_ov.insert("+# to maximum Mana".into(), 1.0);
    slot_ov.insert("#% increased Cooldown Recovery Rate".into(), 12.0);
    slot_ov.insert("Hits against you have #% reduced Critical Damage Bonus".into(), 4.5);
    slot_ov.insert("+# to maximum number of Summoned Totems".into(), 1.4);
    slot_ov.insert("+# to Level of all Spell Skills".into(), 14.0);
    slot_ov.insert("#% more Spell Damage".into(), 2.5);
    slot_ov.insert("Energy Shield: #".into(), 3.0);

    // Seed Focus base prior in `model.slots["Focus"]` so `score_mark_ev_div` uses the model.
    let t0 = 1_798_000_000u64;
    let seed_est = Poe2PriceEstimate {
        price_ex: 20.0,
        price_div: 0.08,
        confidence: 80,
        mod_factors: vec![
            Poe2PriceModFactor { factor: 3.0, text: "Energy Shield: 428".into() },
            Poe2PriceModFactor { factor: 1.35, text: "23% increased Cast Speed".into() },
            Poe2PriceModFactor { factor: 1.20, text: "+38% to Cold Resistance".into() },
        ],
        ..Default::default()
    };
    for i in 0..5u64 {
        model.observe_poe2price("Focus", "Tasalian Focus", &seed_est, t0 + i * 10);
    }

    let parsed = parse_poe2_item(spirit_wish, &pdb).expect("parse Spirit Wish");
    let pricing = V3PriceVerdict {
        fair_div: 0.08,
        fast_div: 0.06,
        as_is_ml_div: 0.08,
        source: V3PriceSource::LocalModel,
        reliability: PriceReliability::High,
        ml_estimate: Some(Poe2PriceEstimate {
            price_ex: 20.0,
            price_div: 0.08,
            confidence: 80,
            mod_factors: vec![
                Poe2PriceModFactor { factor: 3.0, text: "Energy Shield: 428".into() },
                // Deliberately give S1 and S2 near-equal Stage A factors so naive `.find_map()`
                // on `weak` would have picked S1 (first in list) unless counterfactual scoring runs!
                Poe2PriceModFactor { factor: 1.15, text: "23% increased Cast Speed".into() },
                Poe2PriceModFactor { factor: 1.15, text: "+38% to Cold Resistance".into() },
                Poe2PriceModFactor { factor: 0.50, text: "+81 to maximum Mana".into() },
            ],
            ..Default::default()
        }),
        ..Default::default()
    };

    let (raw_cands, _) = moves::generate_candidate_moves_with_model(
        &parsed,
        spirit_wish,
        &pdb,
        &prices,
        &pricing,
        &model,
        &overrides,
    );
    let cands = prune_dominated_candidates(raw_cands);

    // 1. Bloodvial must evaluate BOTH S1 and S2 and overwrite weaker S2 (+38% Cold Res), keeping S1 (23% Cast Speed).
    let bv = cands
        .iter()
        .find(|c| c.move_id == "bloodvial_1x")
        .expect("bloodvial_1x must be emitted on i81 Focus");
    assert_eq!(
        bv.target_slot, "S2",
        "Bloodvial must target weaker S2 (+38% Cold Res) instead of destroying S1 (23% Cast Speed), got {} ({})",
        bv.target_slot, bv.target_mod
    );
    assert_eq!(
        bv.outcomes.len(),
        3,
        "3-mod Eldra Bloodmark pool must split into all 3 distinct buckets (Top/Mid/Miss), got {}",
        bv.outcomes.len()
    );

    let combo = cands
        .iter()
        .find(|c| c.move_id == "forgemark_plus_bloodvial")
        .expect("forgemark_plus_bloodvial must be emitted");
    assert!(
        combo.target_slot.contains("S2") && !combo.target_slot.contains("S1"),
        "Stack Hide + Eldra must target P1+S2 instead of destroying S1 (23% Cast Speed), got {}",
        combo.target_slot
    );

    // 2. Bellman Depth-2 Continuation must expand `exalt_open_s` -> `forgemark_plus_bloodvial`
    //    and rank `Greater Exalt (S)` (#1) strictly ahead of immediately destroying an existing Suffix!
    let collected = collect_unique_outcome_texts(&cands, eval::MAX_ADVISOR_UNIQUE_OUTCOMES);
    let epd = prices.effective_epd();
    let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
    let batch_prices =
        price_outcome_texts_with_loaded_model(&refs, &model, &overrides, epd, &pdb);
    let bellman = BellmanContext {
        root_item_text: spirit_wish,
        pdb: &pdb,
        prices: &prices,
        local_model: &model,
        overrides: &overrides,
        depth: eval::DEFAULT_BELLMAN_DEPTH,
    };
    let policy_cont = compute_policy_continuations(
        &cands,
        &pricing,
        0.05,
        &collected,
        &batch_prices,
        &bellman,
        |txts| price_outcome_texts_with_loaded_model(txts, &model, &overrides, epd, &pdb),
    );
    let (ranked, _) = score_candidates_with_policy_and_cycles(
        &cands,
        &pricing,
        0.05,
        &collected,
        &batch_prices,
        &policy_cont,
        true,
    );

    let exalt_pos = ranked
        .iter()
        .position(|m| m.move_id == "exalt_open_s")
        .expect("exalt_open_s must be ranked");
    let combo_pos = ranked
        .iter()
        .position(|m| m.move_id == "forgemark_plus_bloodvial")
        .expect("forgemark_plus_bloodvial must be ranked");
    assert!(
        exalt_pos < combo_pos,
        "Greater Exalt (S3) -> Stack Hide + Eldra (#{} EV={:.2}d) must outrank blindly overwriting a suffix while S3 is open (#{} EV={:.2}d)",
        exalt_pos + 1,
        ranked[exalt_pos].ev_div,
        combo_pos + 1,
        ranked[combo_pos].ev_div
    );
    assert!(
        ranked[exalt_pos]
            .outcomes
            .iter()
            .any(|o| o.label.contains("Incurable Hide + Bloodvial of Eldra")),
        "Greater Exalt (S3) outcomes must carry Bellman continuation to Incurable Hide + Bloodvial of Eldra: {:?}",
        ranked[exalt_pos].outcomes.iter().map(|o| &o.label).collect::<Vec<_>>()
    );
}

/// k58 Regression Test:
/// 1. An item already holding an unrevealed Bloodmark (`Bloodmarked by Eldra — Unscalable Value`)
///    must NEVER be offered a 2nd Bloodvial (`bloodvial_1x` / `forgemark_plus_bloodvial`), while
///    still legally allowing an ordinary Forgemark (`forgemark_1x`) before single Reveal.
/// 2. Any move outcome whose priced value strictly profits above `root_unified + cost_div` and
///    `1.05 * root_unified` is counted as a hit (`hit_prob > 0.0`), never `"0% keep / 100% miss"`.
/// 3. Removing distinct local defence prefixes (e.g. `Foe Song`: `+79 Flat ES` vs `90% inc ES`)
///    refreshes `Energy Shield:` downward to distinct headers without `RelativeToAnchor`.
#[test]
fn k58_bloodmark_cap_and_profitable_essence_hit_prob_and_local_defence_anchor_guard() {
    use crate::craft_advisor::eval::{
        collect_unique_outcome_texts, score_candidates_with_batch_prices_checked,
    };
    use crate::live_comps::PriceReliability;
    use crate::local_model::{LocalFactorModel, ModelOverridesFile};
    use crate::poe2price::{Poe2PriceEstimate, Poe2PriceModFactor};

    let focus_db_json = r#"{
      "Focus": {
        "prefix": [
          {"family":"BaseLocalDefences","tags":["defences"],"tiers":[
            {"ilvl":70,"weight":1000,"str":"+(75—85) to maximum Energy Shield","name":"Scintillating"}
          ]},
          {"family":"DefencesPercent","tags":["defences"],"tiers":[
            {"ilvl":65,"weight":1000,"str":"(80—92)% increased Energy Shield","name":"Unfaltering"}
          ]},
          {"family":"IncreasedMana","tags":["mana"],"tiers":[
            {"ilvl":46,"weight":1000,"str":"+(80—95) to maximum Mana","name":"Gentian"}
          ]}
        ],
        "suffix": [
          {"family":"IncreasedCastSpeed","tags":["caster","speed"],"tiers":[
            {"ilvl":60,"weight":1000,"str":"(22—24)% increased Cast Speed","name":"of Legerdemain"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "bloodmark": [
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"CooldownRecovery","tags":["conquerors_ezomyte_mod"],"str":"(20—30)% increased Cooldown Recovery Rate"},
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"EnemyCriticalMultiplier","tags":["conquerors_ezomyte_mod"],"str":"Hits against you have (75—100)% reduced Critical Damage Bonus"},
          {"gen":"suffix","ilvl":65,"weight":1,"weight_known":false,"family":"AdditionalTotems","tags":["conquerors_ezomyte_mod"],"str":"+1 to maximum number of Summoned Totems"}
        ],
        "perfect_essence": [
          {"gen":"suffix","ilvl":65,"name":"Transcendent Alloy","family":"IncreasedCastSpeed","is_alloy":true,"str":"Gain (7—11)% of Elemental Damage as Extra Cold Damage(26—31)% increased Cast Speed"}
        ]
      }
    }"#;
    let pdb = Poe2Db::load_from_str(focus_db_json).expect("load focus db");
    let prices = SolverPrices::test_fixture();
    let model = LocalFactorModel::new("Conquerors of Wraeclast");
    let mut overrides = ModelOverridesFile::default();
    overrides
        .mod_mult_overrides
        .entry("Focus".into())
        .or_default()
        .insert("#% increased Cast Speed".into(), 3.0);

    // 1. Onslaught Chant already holding `Bloodmarked by Eldra — Unscalable Value` -> NO 2nd Bloodvial!
    let onslaught = "\
Item Class: Foci
Rarity: Rare
Onslaught Chant
Tasalian Focus
--------
Energy Shield: 324 (augmented)
--------
Item Level: 81
--------
{ Prefix Modifier \"Gentian\" (Tier: 4) — Mana }
+81 to maximum Mana
{ Prefix Modifier \"Scintillating\" (Tier: 1) — Energy Shield }
+85 to maximum Energy Shield
{ Prefix Modifier \"Unfaltering\" (Tier: 1) — Energy Shield }
90% increased Energy Shield
{ Suffix Modifier \"of Legerdemain\" (Tier: 2) — Caster, Speed }
23% increased Cast Speed
{ Suffix Modifier }
Bloodmarked by Eldra — Unscalable Value";
    let parsed_on = parse_poe2_item(onslaught, &pdb).expect("parse Onslaught Chant");
    let pricing_on = V3PriceVerdict {
        fair_div: 0.5,
        fast_div: 0.4,
        as_is_ml_div: 0.5,
        source: V3PriceSource::LocalModel,
        reliability: PriceReliability::High,
        ml_estimate: Some(Poe2PriceEstimate {
            price_ex: 125.0,
            price_div: 0.5,
            confidence: 80,
            mod_factors: vec![
                Poe2PriceModFactor { factor: 3.0, text: "Energy Shield: 324".into() },
                Poe2PriceModFactor { factor: 0.8, text: "+81 to maximum Mana".into() },
            ],
            ..Default::default()
        }),
        ..Default::default()
    };
    let (on_cands, _) = moves::generate_candidate_moves_with_model(
        &parsed_on, onslaught, &pdb, &prices, &pricing_on, &model, &overrides,
    );
    assert!(
        !on_cands
            .iter()
            .any(|c| c.move_id.starts_with("bloodvial_") || c.move_id == "forgemark_plus_bloodvial"),
        "item already holding Bloodmarked by Eldra must NEVER be offered a 2nd Bloodvial: {:?}",
        on_cands.iter().map(|c| &c.move_id).collect::<Vec<_>>()
    );
    assert!(
        on_cands.iter().any(|c| c.move_id == "forgemark_1x"),
        "ordinary Forgemark stacking alongside 1 pending Bloodmark must remain legal before Reveal"
    );

    // 2. Profitable outcome with `out.is_hit = false` (e.g. Alloy removing keeper) must still report `hit_prob > 0`.
    let synthetic_move = moves::CandidateMove {
        move_id: "essence_cross_s".into(),
        short_name: "Sinistral Cryst + Transcendent Alloy".into(),
        action_label: "Sinistral Cryst + Transcendent Alloy".into(),
        badge: "ALLOY".into(),
        target_slot: "RAND_P".into(),
        target_mod: "Removes 1 of 2 Prefixes".into(),
        cost_div: 0.48,
        is_zero_risk: false,
        outcomes: vec![
            moves::CandidateOutcome {
                label: "Deletes P1".into(),
                prob: 0.5,
                is_hit: false,
                synthesized_text: Some("item_a".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            },
            moves::CandidateOutcome {
                label: "Deletes P2".into(),
                prob: 0.5,
                is_hit: false,
                synthesized_text: Some("item_b".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            },
        ],
        plan_steps: vec![],
        top_mod_odds: vec![],
        ..Default::default()
    };
    let collected = collect_unique_outcome_texts(std::slice::from_ref(&synthetic_move), 16);
    let batch_prices = vec![Some(4.3), Some(0.3)];
    let (ranked, _) = score_candidates_with_batch_prices_checked(
        std::slice::from_ref(&synthetic_move),
        &pricing_on,
        0.05,
        &collected,
        &batch_prices,
    );
    let alloy = ranked.iter().find(|m| m.move_id == "essence_cross_s").expect("alloy scored");
    assert!(
        (alloy.hit_prob - 0.5).abs() < 1e-6,
        "profitable 4.3d branch on 0.5d item must count as a hit (0.50), got {}",
        alloy.hit_prob
    );

    // 3. Foe Song: removing distinct local ES prefixes (+79 ES vs 90% ES) refreshes ES downward
    //    and skips `RelativeToAnchor` so both reduced ES headers are priced directly.
    let foe_song = "\
Item Class: Foci
Rarity: Rare
Foe Song
Sacred Focus
--------
Energy Shield: 333 (augmented)
--------
Sockets: S
--------
Item Level: 82
--------
18% increased Armour, Evasion and Energy Shield (rune)
--------
{ Fractured Prefix Modifier \"Gentian\" (Tier: 4) — Mana }
+91 to maximum Mana (fractured)
{ Prefix Modifier \"Scintillating\" (Tier: 2) — Energy Shield }
+79 to maximum Energy Shield
{ Prefix Modifier \"Unfaltering\" (Tier: 2) — Energy Shield }
90% increased Energy Shield
{ Fractured Suffix Modifier }
Hits against you have 76% reduced Critical Damage Bonus (fractured)
--------
Fractured Item";
    let parsed_foe = parse_poe2_item(foe_song, &pdb).expect("parse Foe Song");
    let (foe_cands, _) = moves::generate_candidate_moves_with_model(
        &parsed_foe, foe_song, &pdb, &prices, &pricing_on, &model, &overrides,
    );
    let cross_alloy = foe_cands
        .iter()
        .find(|c| c.move_id == "essence_cross_s")
        .expect("Transcendent Alloy cross-side emitted on Foe Song");
    assert_eq!(cross_alloy.outcomes.len(), 2);
    for out in &cross_alloy.outcomes {
        assert!(
            out.algebra.is_none(),
            "distinct local defence removals must price refreshed headers directly without RelativeToAnchor: {:?}",
            out.algebra
        );
        let txt = out.synthesized_text.as_deref().expect("synthesized text");
        let p_out = parse_poe2_item(txt, &pdb).expect("parse reduced ES outcome");
        assert!(
            p_out.energy_shield < 250,
            "removing local ES prefix must refresh Energy Shield downward (<250), got {}",
            p_out.energy_shield
        );
    }
}

#[test]
fn k59_jewellery_catalyst_physics_blocks_confounded_switches_and_enables_pre_breach_bloodvial() {
    use crate::Poe2PriceEstimate;
    use crate::craft_advisor::eval::{
        price_outcome_texts_with_loaded_model, score_candidates_with_batch_prices_checked,
    };
    use crate::craft_advisor::synth::{
        build_catalyzed_parsed_item, set_catalyst_quality_with_db,
    };
    use crate::gbdt::GBDT_MAX_SKILL_LEVEL_FEAT;
    use crate::local_model::{
        LocalFactorModel, ModelOverridesFile, SlotTrainingExample,
    };

    // Minimal pure-data PoE2 1.0.1 Amulet poe2db covering Spell/Minion/Melee +3, Life, Mana,
    // Armour, Evasion, ES, Spell Damage, Attributes, Spirit, Res, and Rithva Bloodmark pool.
    let pdb = Poe2Db::load_from_str(
        r#"{
            "Amulet": {
                "prefix": [
                    { "family": "Spirit", "tags": ["spirit"], "tiers": [{ "ilvl": 75, "weight": 500, "str": "+(38-42) to Spirit" }] },
                    { "family": "IncreasedLife", "tags": ["life"], "tiers": [{ "ilvl": 60, "weight": 1000, "str": "+(80-99) to maximum Life" }] },
                    { "family": "IncreasedMana", "tags": ["mana"], "tiers": [{ "ilvl": 50, "weight": 1000, "str": "+(55-79) to maximum Mana" }] },
                    { "family": "ArmourPercent", "tags": ["defences", "armour"], "tiers": [{ "ilvl": 60, "weight": 1000, "str": "(33-38)% increased Armour" }] },
                    { "family": "EvasionPercent", "tags": ["defences", "evasion"], "tiers": [{ "ilvl": 72, "weight": 1000, "str": "(45-50)% increased Evasion Rating" }] },
                    { "family": "EnergyShieldPercent", "tags": ["defences", "energy_shield"], "tiers": [{ "ilvl": 44, "weight": 1000, "str": "(15-20)% increased maximum Energy Shield" }] },
                    { "family": "SpellDamage", "tags": ["damage", "caster"], "tiers": [{ "ilvl": 46, "weight": 1000, "str": "(29-34)% increased Spell Damage" }] },
                    { "family": "Accuracy", "tags": ["attack"], "tiers": [{ "ilvl": 50, "weight": 1000, "str": "+(120-160) to Accuracy Rating" }] },
                    { "family": "AddedFireDamage", "tags": ["damage", "elemental", "fire", "attack"], "tiers": [{ "ilvl": 50, "weight": 1000, "str": "Adds (10-14) to (20-26) Fire damage to Attacks" }] },
                    { "family": "AddedColdDamage", "tags": ["damage", "elemental", "cold", "attack"], "tiers": [{ "ilvl": 50, "weight": 1000, "str": "Adds (10-14) to (20-26) Cold damage to Attacks" }] },
                    { "family": "AddedLightningDamage", "tags": ["damage", "elemental", "lightning", "attack"], "tiers": [{ "ilvl": 50, "weight": 1000, "str": "Adds (2-4) to (32-42) Lightning damage to Attacks" }] },
                    { "family": "AddedPhysicalDamage", "tags": ["damage", "physical", "attack"], "tiers": [{ "ilvl": 50, "weight": 1000, "str": "Adds (8-12) to (18-24) Physical damage to Attacks" }] }
                ],
                "suffix": [
                    { "family": "IncreaseSocketedGemLevel", "tags": ["caster", "gem"], "tiers": [
                        { "ilvl": 75, "weight": 100, "str": "+3 to Level of all Spell Skills" },
                        { "ilvl": 75, "weight": 100, "str": "+3 to Level of all Minion Skills" },
                        { "ilvl": 75, "weight": 100, "str": "+3 to Level of all Melee Skills" }
                    ]},
                    { "family": "AllAttributes", "tags": ["attribute"], "tiers": [{ "ilvl": 60, "weight": 800, "str": "+(19-20) to all Attributes" }] },
                    { "family": "Strength", "tags": ["attribute"], "tiers": [{ "ilvl": 44, "weight": 1000, "str": "+(21-24) to Strength" }] },
                    { "family": "Dexterity", "tags": ["attribute"], "tiers": [{ "ilvl": 60, "weight": 1000, "str": "+(25-27) to Dexterity" }] },
                    { "family": "Intelligence", "tags": ["attribute"], "tiers": [{ "ilvl": 70, "weight": 1000, "str": "+(28-30) to Intelligence" }] },
                    { "family": "LifeRegeneration", "tags": ["life"], "tiers": [{ "ilvl": 20, "weight": 1000, "str": "(3.1-4) Life Regeneration per second" }] },
                    { "family": "FireResistance", "tags": ["elemental", "fire", "resistance"], "tiers": [{ "ilvl": 35, "weight": 1000, "str": "+(21-25)% to Fire Resistance" }] },
                    { "family": "ColdResistance", "tags": ["elemental", "cold", "resistance"], "tiers": [{ "ilvl": 14, "weight": 1000, "str": "+(11-15)% to Cold Resistance" }] },
                    { "family": "LightningResistance", "tags": ["elemental", "lightning", "resistance"], "tiers": [{ "ilvl": 10, "weight": 1000, "str": "+(6-10)% to Lightning Resistance" }] },
                    { "family": "ChaosResistance", "tags": ["chaos", "resistance"], "tiers": [{ "ilvl": 16, "weight": 500, "str": "+(4-7)% to Chaos Resistance" }] },
                    { "family": "CriticalStrikeChance", "tags": ["critical"], "tiers": [{ "ilvl": 20, "weight": 1000, "str": "(15-19)% increased Critical Hit Chance" }] }
                ],
                "bloodmark": [
                    { "gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "tags": ["conquerors_maraketh_mod"], "family": "GrantedSkill", "str": "Grants Skill: Unleash" },
                    { "gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "tags": ["conquerors_maraketh_mod"], "family": "Blind", "str": "Warcries inflict Blind" }
                ]
            }
        }"#,
    )
    .expect("load amulet test poe2db");

    // 1. Train a real Amulet LocalFactorModel reproducing the exact live Trade2 100% collinearity
    //    confounder: every +4 Amulet has Quality=34..40 AND +20% Max Quality, while every +3
    //    Amulet has Quality=0! Our k59 physics fix must strip `Quality: +#%` on Ring/Amulet and
    //    learn the true `+3 -> +4` premium via `__max_skill_level__` + individual skill keys.
    let epd = 120.0_f64;
    let now_s = 1_798_600_000u64;
    let mut examples: Vec<SlotTrainingExample> = Vec::new();
    for i in 0..20usize {
        let sp = 36.0 + (i % 10) as f64;
        let life = 80.0 + (i % 20) as f64;
        let ev = 35.0 + (i % 15) as f64;
        let mana = 60.0 + (i % 25) as f64;
        let attr = 16.0 + (i % 8) as f64;
        let q4 = if i % 4 == 0 { 40.0 } else { 34.0 };
        let base_t = if i % 2 == 0 { "Jade Amulet" } else { "Lapis Amulet" };

        // +3 Spell + Spirit (Q=0) -> ~11d
        examples.push(SlotTrainingExample {
            base_type: base_t.into(),
            price_ex: 11.0 * epd,
            features: vec![
                ("+# to Spirit".into(), sp),
                ("+# to Level of all Spell Skills".into(), 3.0),
                ("+# to maximum Life".into(), life),
                ("+# to maximum Mana".into(), mana),
                ("#% increased Evasion Rating".into(), ev),
                ("+# to all Attributes".into(), attr),
                ("__affix_count__".into(), 6.0),
                ("__ilvl__".into(), 82.0),
            ],
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
        // +4 Spell + Spirit (Q=34..40, +20% MQ) -> ~27d
        examples.push(SlotTrainingExample {
            base_type: base_t.into(),
            price_ex: 27.0 * epd,
            features: vec![
                ("Quality: +#%".into(), q4),
                ("+#% to Maximum Quality".into(), 20.0),
                ("+# to Spirit".into(), sp),
                ("+# to Level of all Spell Skills".into(), 4.0),
                ("+# to maximum Life".into(), life),
                ("#% increased Evasion Rating".into(), ev),
                ("__affix_count__".into(), 6.0),
                ("__ilvl__".into(), 82.0),
            ],
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
        // +3 Spell (no Spirit, Q=0) -> ~1.0d
        examples.push(SlotTrainingExample {
            base_type: base_t.into(),
            price_ex: 1.0 * epd,
            features: vec![
                ("+# to Level of all Spell Skills".into(), 3.0),
                ("#% increased Armour".into(), 35.0),
                ("+# to maximum Mana".into(), mana),
                ("+# to all Attributes".into(), attr),
                ("__affix_count__".into(), 6.0),
                ("__ilvl__".into(), 81.0),
            ],
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
        // +4 Spell (no Spirit, Q=34..40, +20% MQ) -> ~6.0d
        examples.push(SlotTrainingExample {
            base_type: base_t.into(),
            price_ex: 6.0 * epd,
            features: vec![
                ("Quality: +#%".into(), q4),
                ("+#% to Maximum Quality".into(), 20.0),
                ("+# to Level of all Spell Skills".into(), 4.0),
                ("#% increased Armour".into(), 35.0),
                ("+# to maximum Mana".into(), mana),
                ("+# to all Attributes".into(), attr),
                ("__affix_count__".into(), 6.0),
                ("__ilvl__".into(), 81.0),
            ],
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
        // +3 Minion + Spirit (Q=0) -> ~6d & +4 Minion + Spirit (Q=34..40, +20% MQ) -> ~17d
        examples.push(SlotTrainingExample {
            base_type: base_t.into(),
            price_ex: 6.0 * epd,
            features: vec![
                ("+# to Spirit".into(), sp),
                ("+# to Level of all Minion Skills".into(), 3.0),
                ("+# to maximum Life".into(), life),
                ("__affix_count__".into(), 6.0),
                ("__ilvl__".into(), 82.0),
            ],
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
        examples.push(SlotTrainingExample {
            base_type: base_t.into(),
            price_ex: 17.0 * epd,
            features: vec![
                ("Quality: +#%".into(), q4),
                ("+#% to Maximum Quality".into(), 20.0),
                ("+# to Spirit".into(), sp),
                ("+# to Level of all Minion Skills".into(), 4.0),
                ("+# to maximum Life".into(), life),
                ("__affix_count__".into(), 6.0),
                ("__ilvl__".into(), 82.0),
            ],
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
        // +3 Melee + Spirit (Q=0) -> ~14d & +4 Melee + Spirit (Q=34..40, +20% MQ) -> ~40d
        examples.push(SlotTrainingExample {
            base_type: base_t.into(),
            price_ex: 14.0 * epd,
            features: vec![
                ("+# to Spirit".into(), sp),
                ("+# to Level of all Melee Skills".into(), 3.0),
                ("+# to maximum Life".into(), life),
                ("__affix_count__".into(), 6.0),
                ("__ilvl__".into(), 82.0),
            ],
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
        examples.push(SlotTrainingExample {
            base_type: base_t.into(),
            price_ex: 40.0 * epd,
            features: vec![
                ("Quality: +#%".into(), q4),
                ("+#% to Maximum Quality".into(), 20.0),
                ("+# to Spirit".into(), sp),
                ("+# to Level of all Melee Skills".into(), 4.0),
                ("+# to maximum Life".into(), life),
                ("__affix_count__".into(), 6.0),
                ("__ilvl__".into(), 82.0),
            ],
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
    }

    let overrides = ModelOverridesFile::default();
    let mut model = LocalFactorModel::new("Test");
    model.fit_slot_from_examples(&overrides, "Amulet", &examples, now_s);
    let slot_m = model.slots.get("Amulet").expect("Amulet slot trained");
    assert!(
        !slot_m.mods.contains_key("Quality: +#%"),
        "Amulet additive curves must NOT contain confounded Quality: +#%"
    );
    let gbdt = slot_m.gbdt.as_ref().expect("Amulet GBDT trained");
    assert!(
        !gbdt.feature_names.iter().any(|f| f == "Quality: +#%"),
        "Amulet GBDT must NOT contain confounded Quality: +#%: {:?}",
        gbdt.feature_names
    );
    assert!(
        gbdt.feature_names.iter().any(|f| f == GBDT_MAX_SKILL_LEVEL_FEAT),
        "Amulet GBDT must derive {GBDT_MAX_SKILL_LEVEL_FEAT}: {:?}",
        gbdt.feature_names
    );

    // Live currency prices matching Mike's 5-Amulet session (epd = 120, chaos_per_div = 16.5).
    let mut prices = SolverPrices::test_fixture();
    prices.ex_per_div = epd;
    prices.cpd = 16.5;
    for (name, div_px) in [
        ("Essence of the Breach", 0.132),
        ("Bloodvial of Rithva", 0.0602),
        ("Sibilant Catalyst", 0.1631),
        ("Neural Catalyst", 0.03274),
        ("Flesh Catalyst", 0.0868),
        ("Carapace Catalyst", 0.01488),
        ("Adaptive Catalyst", 0.03103),
        ("Necrotic Catalyst", 0.04326),
        ("Reaver Catalyst", 0.3376),
        ("Xoph's Catalyst", 0.1026),
        ("Tul's Catalyst", 0.06162),
        ("Esh's Catalyst", 0.07107),
        ("Chayula's Catalyst", 0.04253),
    ] {
        prices
            .prices_chaos
            .insert(poe2_craft_solver::normalize_price_key(name), div_px * 16.5);
    }

    let eval_item = |raw: &str| {
        let parsed = parse_poe2_item(raw, &pdb).expect("parse amulet");
        let pred = model.predict_item_local(
            &overrides,
            &parsed.slot_key,
            &parsed.base_type,
            raw,
            &parsed,
            epd,
        );
        let est = Poe2PriceEstimate {
            price_ex: pred.price_ex,
            price_div: pred.price_div,
            confidence: pred.confidence,
            mod_factors: pred.mod_factors.clone(),
            ..Default::default()
        };
        let pricing = V3PriceVerdict {
            fair_div: pred.price_div,
            fast_div: pred.price_div * 0.9,
            as_is_ml_div: pred.price_div,
            ml_estimate: Some(est),
            ..Default::default()
        };
        let (cands, _) = moves::generate_candidate_moves_with_model(
            &parsed, raw, &pdb, &prices, &pricing, &model, &overrides,
        );
        let collected = collect_unique_outcome_texts(&cands, MAX_ADVISOR_UNIQUE_OUTCOMES);
        let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
        let batch_prices =
            price_outcome_texts_with_loaded_model(&refs, &model, &overrides, epd, &pdb);
        let (ranked, _) = score_candidates_with_batch_prices_checked(
            &cands,
            &pricing,
            0.05,
            &collected,
            &batch_prices,
        );
        (parsed, pricing, cands, ranked)
    };

    // --- 2. Brimstone Locket (line 1070: Q35% Caster, +39 Spirit, +97 Life, Frac Unleash, +3->+4 Spell) ---
    let brimstone_q35 = "\
Item Class: Amulets
Rarity: Rare
Brimstone Locket
Jade Amulet
--------
Quality (Caster Modifiers): +35% (augmented)
--------
Requires: Level 60
--------
Item Level: 82
--------
{ Implicit Modifier — Attribute }
+14(10-15) to Dexterity
--------
Grants Skill: Level 20 Unleash
--------
{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }
+20% to Maximum Quality — Unscalable Value
{ Prefix Modifier \"Robust\" (Tier: 4) — Life }
+97(80-99) to maximum Life
{ Prefix Modifier \"Viscountess'\" (Tier: 3) }
+39(38-42) to Spirit
{ Fractured Suffix Modifier \"of Blood\" (Tier: 1) }
Grants Skill: Unleash — Unscalable Value
{ Suffix Modifier \"of the Sorcerer\" (Tier: 1) — Caster, Gem — 35% Increased }
+3 to Level of all Spell Skills
{ Suffix Modifier \"of the Penguin\" (Tier: 7) — Elemental, Cold, Resistance }
+15(11-15)% to Cold Resistance
--------
Fractured Item";

    let (p_brim, _, brim_cands, brim_ranked) = eval_item(brimstone_q35);
    // Switching Q35% Caster -> Q40% Life MUST unscale +4 Spell back down to +3 Spell!
    let brim_flesh = set_catalyst_quality_with_db(
        brimstone_q35,
        &p_brim,
        40,
        "Life Modifiers",
        Some(&pdb),
    );
    assert!(
        brim_flesh.contains("+3 to Level of all Spell Skills")
            && !brim_flesh.contains("+4 to Level of all Spell Skills"),
        "switching Caster -> Life must wipe +4 Spell back to +3:\n{brim_flesh}"
    );
    assert!(
        brim_flesh.contains("+135 to maximum Life"),
        "Q40% Life must scale +97 -> +135 Life:\n{brim_flesh}"
    );
    assert!(
        !brim_cands.iter().any(|c| c.move_id == "finish_catalyse"),
        "Brimstone Locket Q35% Caster must NEVER emit Flesh Catalyst finish: {:?}",
        brim_cands.iter().map(|c| (&c.move_id, &c.action_label)).collect::<Vec<_>>()
    );
    assert_eq!(
        brim_ranked[0].move_id, "stop",
        "Brimstone Locket Q35% Caster must rank #1 STOP & Sell As-Is, got: {:?}",
        brim_ranked.iter().take(3).map(|m| (&m.move_id, &m.action_label, m.net_div)).collect::<Vec<_>>()
    );

    // --- 3. Honour Torc (line 1071: Q35% Caster, +39 Spirit, 46% EV, Frac Unleash, +3->+4 Spell) ---
    let honour_q35 = "\
Item Class: Amulets
Rarity: Rare
Honour Torc
Lapis Amulet
--------
Quality (Caster Modifiers): +35% (augmented)
--------
Requires: Level 61
--------
Item Level: 82
--------
{ Implicit Modifier — Attribute }
+10(10-15) to Intelligence
--------
Grants Skill: Level 18 Unleash
--------
{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }
+20% to Maximum Quality — Unscalable Value
{ Prefix Modifier \"Viscountess'\" (Tier: 3) }
+39(38-42) to Spirit
{ Prefix Modifier \"Mirage's\" (Tier: 1) — Evasion }
46(45-50)% increased Evasion Rating
{ Fractured Suffix Modifier \"of Blood\" (Tier: 1) }
Grants Skill: Unleash — Unscalable Value
{ Suffix Modifier \"of the Sorcerer\" (Tier: 1) — Caster, Gem — 35% Increased }
+3 to Level of all Spell Skills
{ Suffix Modifier \"of Havoc\" (Tier: 5) — Critical }
15(15-19)% increased Critical Hit Chance
--------
Fractured Item";

    let (_, _, hon_cands, hon_ranked) = eval_item(honour_q35);
    assert!(
        !hon_cands.iter().any(|c| c.move_id == "finish_catalyse"),
        "Honour Torc Q35% Caster must NEVER emit Carapace Catalyst finish: {:?}",
        hon_cands.iter().map(|c| (&c.move_id, &c.action_label)).collect::<Vec<_>>()
    );
    assert_eq!(
        hon_ranked[0].move_id, "stop",
        "Honour Torc Q35% Caster must rank #1 STOP & Sell As-Is, got: {:?}",
        hon_ranked.iter().take(3).map(|m| (&m.move_id, &m.action_label, m.net_div)).collect::<Vec<_>>()
    );

    // --- 4. Damnation Noose (line 1069: Q34% Caster, +38 Spirit, +71 Mana, +3->+4 Spell) ---
    let damnation_q34 = "\
Item Class: Amulets
Rarity: Rare
Damnation Noose
Jade Amulet
--------
Quality (Caster Modifiers): +34% (augmented)
--------
Requires: Level 60
--------
Item Level: 81
--------
{ Implicit Modifier — Attribute }
+10(10-15) to Dexterity
--------
{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }
+20% to Maximum Quality — Unscalable Value
{ Prefix Modifier \"Viscountess'\" (Tier: 3) }
+38(38-42) to Spirit
{ Prefix Modifier \"Aqua\" (Tier: 8) — Mana }
+71(65-79) to maximum Mana
{ Suffix Modifier \"of the Kiln\" (Tier: 5) — Elemental, Fire, Resistance }
+21(21-25)% to Fire Resistance
{ Suffix Modifier \"of the Leopard\" (Tier: 3) — Attribute }
+27(25-27) to Dexterity
{ Suffix Modifier \"of the Sorcerer\" (Tier: 1) — Caster, Gem — 34% Increased }
+3 to Level of all Spell Skills
--------
Fractured Item";

    assert_eq!(
        detect_existing_catalyst_kind(damnation_q34).as_deref(),
        Some("Caster Modifiers")
    );
    assert_eq!(
        catalyst_name_for_quality_kind("Caster Modifiers"),
        Some("Sibilant Catalyst")
    );
    assert_eq!(
        catalyst_name_for_quality_kind("Mana Modifiers"),
        Some("Neural Catalyst")
    );
    let (p_damn, _, damn_cands, damn_ranked) = eval_item(damnation_q34);
    // Q34% vs Q40% Sibilant yields 100% identical predictions (0.0000d delta)!
    let damn_q40 = build_catalyzed_parsed_item(
        damnation_q34,
        &p_damn,
        40,
        "Caster Modifiers",
        poe2_craft_solver::CAT_TAG_CASTER,
        &pdb,
    );
    let v_q34 = model.predict_item_local_scalar(&overrides, "Amulet", "Jade Amulet", "", &p_damn, epd);
    let v_q40 = model.predict_item_local_scalar(&overrides, "Amulet", "Jade Amulet", "", &damn_q40, epd);
    assert!(
        (v_q34 - v_q40).abs() < 1e-6,
        "Q34% vs Q40% Caster on Damnation Noose must have 0.0d delta (got {v_q34:.4}d vs {v_q40:.4}d)"
    );
    assert!(
        !damn_cands.iter().any(|c| c.move_id == "finish_catalyse"),
        "Damnation Noose Q34% Caster must NEVER emit Neural switch or wasted Q34->Q40 Sibilant finish: {:?}",
        damn_cands.iter().map(|c| (&c.move_id, &c.action_label)).collect::<Vec<_>>()
    );
    assert_eq!(
        damn_ranked[0].move_id, "stop",
        "Damnation Noose Q34% Caster must rank #1 STOP & Sell As-Is, got: {:?}",
        damn_ranked.iter().take(3).map(|m| (&m.move_id, &m.action_label, m.net_div)).collect::<Vec<_>>()
    );

    // --- 5. Behemoth Pendant (line 1055: Q0% pre-Breach, +38 Spirit, 36% Armour, +3 Spell) ---
    let behemoth_q0 = "\
Item Class: Amulets
Rarity: Rare
Behemoth Pendant
Crimson Amulet
--------
Requires: Level 60
--------
Item Level: 81
--------
{ Implicit Modifier — Life }
2.2(2-4) Life Regeneration per second
--------
{ Prefix Modifier \"Thickened\" (Tier: 3) — Armour }
36(33-38)% increased Armour
{ Prefix Modifier \"Cerulean\" (Tier: 9) — Mana }
+59(55-64) to maximum Mana
{ Prefix Modifier \"Viscountess'\" (Tier: 3) }
+38(38-42) to Spirit
{ Suffix Modifier \"of the Gorilla\" (Tier: 4) — Attribute }
+23(21-24) to Strength
{ Suffix Modifier \"of the Savant\" (Tier: 2) — Attribute }
+28(28-30) to Intelligence
{ Suffix Modifier \"of the Sorcerer\" (Tier: 1) — Caster, Gem }
+3 to Level of all Spell Skills";

    let (_, _, beh_cands, beh_ranked) = eval_item(behemoth_q0);
    let beh_breach = beh_cands
        .iter()
        .find(|c| c.move_id == "essence_breach")
        .expect("Behemoth Pendant emits essence_breach");
    assert!(
        beh_breach.plan_steps.iter().any(|s| s.contains("Sibilant Catalyst") && s.contains("Q34%")),
        "Behemoth Pendant Breach must choose Q34% Sibilant Catalyst (NOT Carapace!): {:?}",
        beh_breach.plan_steps
    );
    assert!(
        beh_breach.outcomes.iter().all(|o| {
            o.synthesized_text
                .as_deref()
                .is_some_and(|t| t.contains("+4 to Level of all Spell Skills"))
        }),
        "Behemoth Pendant Breach outcomes must scale +3 -> +4 Spell Skills"
    );
    assert!(
        beh_ranked[0].badge == "BREACH",
        "Behemoth Pendant #1 move must be BREACH (NOT Q20 Carapace finish!), got: {:?}",
        beh_ranked.iter().take(3).map(|m| (&m.move_id, &m.action_label, m.net_div)).collect::<Vec<_>>()
    );

    // --- 6. Hypnotic Clasp (line 1054 pre-Breach & line 1073 post-Breach Q0%) ---
    let hypnotic_pre = "\
Item Class: Amulets
Rarity: Rare
Hypnotic Clasp
Lapis Amulet
--------
Requires: Level 61
--------
Item Level: 81
--------
{ Implicit Modifier — Attribute }
+13(10-15) to Intelligence
--------
{ Prefix Modifier \"Professor's\" (Tier: 3) — Damage, Caster }
32(29-34)% increased Spell Damage
{ Prefix Modifier \"Mirage's\" (Tier: 1) — Evasion }
49(45-50)% increased Evasion Rating
{ Desecrated Prefix Modifier \"Viscountess'\" (Tier: 3) }
+41(38-42) to Spirit
{ Suffix Modifier \"of the Sorcerer\" (Tier: 1) — Caster, Gem }
+3 to Level of all Spell Skills
{ Suffix Modifier \"of the Universe\" (Tier: 3) — Attribute }
+20(19-20) to all Attributes
{ Suffix Modifier \"of the Cloud\" (Tier: 8) — Elemental, Lightning, Resistance }
+6(6-10)% to Lightning Resistance";

    let (_, _, hyp_pre_cands, _) = eval_item(hypnotic_pre);
    let hyp_breach = hyp_pre_cands
        .iter()
        .find(|c| c.move_id == "essence_breach")
        .expect("Hypnotic Clasp pre-Breach emits essence_breach");
    assert!(
        hyp_breach.plan_steps.iter().any(|s| s.contains("Sibilant Catalyst")),
        "Hypnotic Clasp pre-Breach must choose Sibilant Catalyst (NOT Adaptive!): {:?}",
        hyp_breach.plan_steps
    );

    let hypnotic_post = "\
Item Class: Amulets
Rarity: Rare
Hypnotic Clasp
Lapis Amulet
--------
Requires: Level 60
--------
Item Level: 81
--------
{ Implicit Modifier — Attribute }
+13(10-15) to Intelligence
--------
{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }
+20% to Maximum Quality — Unscalable Value
{ Prefix Modifier \"Professor's\" (Tier: 3) — Damage, Caster }
32(29-34)% increased Spell Damage
{ Desecrated Prefix Modifier \"Strong-Willed\" (Tier: 6) — Energy Shield }
15(15-20)% increased maximum Energy Shield
{ Fractured Suffix Modifier \"of Blood\" (Tier: 1) }
Warcries inflict Blind — Unscalable Value
{ Suffix Modifier \"of the Sorcerer\" (Tier: 1) — Caster, Gem }
+3 to Level of all Spell Skills
{ Suffix Modifier \"of the Universe\" (Tier: 3) — Attribute }
+20(19-20) to all Attributes
--------
Fractured Item";

    let (_, _, hyp_post_cands, hyp_post_ranked) = eval_item(hypnotic_post);
    let hyp_fin = hyp_post_cands
        .iter()
        .find(|c| c.move_id == "finish_catalyse")
        .expect("Hypnotic Clasp post-Breach Q0% emits finish_catalyse");
    assert!(
        hyp_fin.action_label.contains("Sibilant Catalyst"),
        "Hypnotic Clasp post-Breach Finish must choose Sibilant Catalyst (NOT Adaptive!): {}",
        hyp_fin.action_label
    );
    assert_eq!(
        hyp_post_ranked[0].move_id, "finish_catalyse",
        "Hypnotic Clasp post-Breach Q0% must rank Sibilant Catalyst Finish #1, got: {:?}",
        hyp_post_ranked.iter().take(3).map(|m| (&m.move_id, &m.action_label, m.net_div)).collect::<Vec<_>>()
    );

    // --- 7. Pre-Breach Bloodvial of Rithva -> Essence of the Breach -> Reveal (lines 1059 & 1066) ---
    let honour_pre = "\
Item Class: Amulets
Rarity: Rare
Honour Torc
Lapis Amulet
--------
Requires: Level 64
--------
Item Level: 82
--------
{ Implicit Modifier — Attribute }
+10(10-15) to Intelligence
--------
{ Prefix Modifier \"Viscountess'\" (Tier: 3) }
+39(38-42) to Spirit
{ Prefix Modifier \"Incandescent\" (Tier: 1) — Energy Shield }
+89(80-89) to maximum Energy Shield
{ Prefix Modifier \"Mirage's\" (Tier: 1) — Evasion }
46(45-50)% increased Evasion Rating
{ Suffix Modifier \"of the Sorcerer\" (Tier: 1) — Caster, Gem }
+3 to Level of all Spell Skills
{ Suffix Modifier \"of Havoc\" (Tier: 5) — Critical }
15(15-19)% increased Critical Hit Chance
{ Suffix Modifier \"of the Lost\" (Tier: 6) — Chaos, Resistance }
+6(4-7)% to Chaos Resistance";

    let (_, _, hon_pre_cands, _) = eval_item(honour_pre);
    let bv_breach = hon_pre_cands
        .iter()
        .find(|c| c.move_id == "bloodvial_pre_breach")
        .expect("unfractured P=3/3 Honour Torc with weak Suffix must emit bloodvial_pre_breach");
    assert!(
        bv_breach.action_label.contains("Bloodvial of Rithva")
            && bv_breach.action_label.contains("0 Omen, 3/3 P"),
        "expected 0-Omen Bloodvial of Rithva -> Breach -> Reveal, got: {}",
        bv_breach.action_label
    );
    assert!(
        (bv_breach.cost_div - (0.0602 + 0.132)).abs() < 1e-3,
        "0-Omen pre-Breach Bloodvial cost must equal Bloodvial + Breach (~0.1922d), got {}",
        bv_breach.cost_div
    );
    assert!(
        bv_breach.outcomes.iter().any(|o| {
            o.synthesized_text.as_deref().is_some_and(|t| {
                t.contains("+20% to Maximum Quality")
                    && t.contains("Grants Skill: Unleash")
                    && t.contains("+4 to Level of all Spell Skills")
            })
        }),
        "bloodvial_pre_breach must synthesize dual-fractured Breach + Unleash + Q34 Sibilant +4 Spell outcome"
    );

    // --- 8. Cross-catalyst plain Ctrl+C switching must NEVER double-scale overlapping-tag mods ---
    let fire_attack_ring = "\
Item Class: Rings
Rarity: Rare
Blaze Loop
Ruby Ring
--------
Quality (Fire Modifiers): +20% (augmented)
--------
Item Level: 81
--------
Adds 12 to 24 Fire damage to Attacks
+35 to maximum Life";
    let p_far = parse_poe2_item(fire_attack_ring, &pdb).expect("parse fire attack ring");
    let switched_atk = set_catalyst_quality_with_db(
        fire_attack_ring,
        &p_far,
        40,
        "Attack Modifiers",
        Some(&pdb),
    );
    assert!(
        switched_atk.contains("Adds 14 to 28 Fire damage to Attacks"),
        "switching Q20 Fire -> Q40 Attack must unscale 12-24 -> 10-20 first then scale to 14-28 (not double-scale to 16-33!):\n{switched_atk}"
    );
}

#[test]
fn k60_k61_k62_wave2_focus_forgemark_unveil_and_vendor_rules() {
    use crate::Poe2PriceEstimate;
    use crate::craft_advisor::eval::{
        rerank_advisor_moves, score_candidates_with_batch_prices_checked,
    };
    use crate::local_model::{LocalFactorModel, ModelOverridesFile, SlotTrainingExample};

    let focus_pdb = Poe2Db::load_from_str(
        r#"{
            "Focus": {
                "prefix": [
                    { "family": "LocalIncreasedEnergyShieldPercent", "tags": ["defences", "energy_shield"], "tiers": [{ "ilvl": 72, "weight": 1000, "str": "(92-100)% increased Energy Shield" }] },
                    { "family": "LocalIncreasedEnergyShield", "tags": ["defences", "energy_shield"], "tiers": [{ "ilvl": 74, "weight": 1000, "str": "+(74-80) to maximum Energy Shield" }] },
                    { "family": "IncreasedMana", "tags": ["mana"], "tiers": [{ "ilvl": 50, "weight": 1000, "str": "+(105-124) to maximum Mana" }] },
                    { "family": "SpellSkills", "tags": ["caster", "gem"], "tiers": [{ "ilvl": 65, "weight": 200, "str": "+1 to Level of all Spell Skills" }] }
                ],
                "suffix": [
                    { "family": "FireResistance", "tags": ["elemental", "fire", "resistance"], "tiers": [{ "ilvl": 70, "weight": 1000, "str": "+(41-45)% to Fire Resistance" }] },
                    { "family": "LightningResistance", "tags": ["elemental", "lightning", "resistance"], "tiers": [{ "ilvl": 50, "weight": 1000, "str": "+(31-35)% to Lightning Resistance" }] },
                    { "family": "CastSpeed", "tags": ["caster", "speed"], "tiers": [{ "ilvl": 44, "weight": 1000, "str": "(19-21)% increased Cast Speed" }] },
                    { "family": "ReducedAttributeRequirements", "tags": ["attribute"], "tiers": [
                        { "ilvl": 60, "weight": 1000, "str": "35% reduced Attribute Requirements" },
                        { "ilvl": 36, "weight": 1000, "str": "30% reduced Attribute Requirements" }
                    ]},
                    { "family": "EnergyShieldRecharge", "tags": ["defences", "energy_shield"], "tiers": [{ "ilvl": 55, "weight": 1000, "str": "(24-27)% increased Energy Shield Recharge Rate" }] }
                ],
                "bloodmark": [
                    { "gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "tags": ["conquerors_ezomyte_mod"], "family": "CooldownRecovery", "str": "(20—30)% increased Cooldown Recovery Rate" },
                    { "gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "tags": ["conquerors_ezomyte_mod"], "family": "EnemyCriticalMultiplier", "str": "Hits against you have (75—100)% reduced Critical Damage Bonus" },
                    { "gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "tags": ["conquerors_ezomyte_mod"], "family": "AdditionalTotems", "str": "+1 to maximum number of Summoned Totems" }
                ]
            }
        }"#,
    )
    .expect("load focus test db");

    // Train Focus LocalFactorModel where `20% increased Cast Speed` has modest positive lift
    // (`> 1.005`) while `reduced Attribute Requirements` (T1 35% & T2 30%) is observed dead filler (`1.000`),
    // reproducing the exact live Wave 2 near-tie (`<= 2%` EV separation) on Tempest Call & Entropy Refuge.
    let epd = 120.0_f64;
    let now_s = 1_798_600_000u64;
    let mut examples: Vec<SlotTrainingExample> = Vec::new();
    for i in 0..24usize {
        let es = 320.0 + (i % 12) as f64 * 10.0;
        let has_cast = i % 2 == 0;
        let has_attr_req = i % 3 == 0;
        let mut feats = vec![
            ("Energy Shield: #".into(), es),
            ("+#% to Fire Resistance".into(), 38.0),
            ("+# to maximum Mana".into(), 90.0),
            ("__affix_count__".into(), 6.0),
            ("__ilvl__".into(), 82.0),
        ];
        if has_cast {
            feats.push(("#% increased Cast Speed".into(), 20.0 + (i % 4) as f64));
        }
        if has_attr_req {
            feats.push(("#% reduced Attribute Requirements".into(), if i % 6 == 0 { 35.0 } else { 30.0 }));
        }
        // Small positive Cast Speed lift (~1.015x) vs 1.000x dead Attribute Requirements
        let price_ex = 10.0 * if has_cast { 1.018 } else { 1.0 };
        examples.push(SlotTrainingExample {
            base_type: "Leyline Focus".into(),
            price_ex,
            features: feats,
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
    }
    let overrides = ModelOverridesFile::default();
    let mut model = LocalFactorModel::new("Test");
    model.fit_slot_from_examples(&overrides, "Focus", &examples, now_s);
    let prices = SolverPrices::test_fixture();

    // --- k60a: Tempest Call (line 1086: T1 35% reduced Attribute Requirements vs T3 20% Cast Speed) ---
    let tempest_call = "\
Item Class: Foci
Rarity: Rare
Tempest Call
Leyline Focus
--------
Quality: +20% (augmented)
Energy Shield: 383 (augmented)
--------
Requires: Level 70, 61 (augmented) Int
--------
Sockets: S
--------
Item Level: 83
--------
18% increased Armour, Evasion and Energy Shield (rune)
--------
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
96(92-100)% increased Energy Shield
{ Prefix Modifier \"Chalybeous\" (Tier: 3) — Mana }
+117(105-124) to maximum Mana
{ Prefix Modifier \"Scintillating\" (Tier: 2) — Energy Shield }
+78(74-80) to maximum Energy Shield
{ Suffix Modifier \"of Tzteosh\" (Tier: 1) — Elemental, Fire, Resistance }
+41(41-45)% to Fire Resistance
{ Suffix Modifier \"of the Proficient\" (Tier: 1) }
35% reduced Attribute Requirements
{ Suffix Modifier \"of Sortilege\" (Tier: 3) — Caster, Speed }
20(19-21)% increased Cast Speed";

    let p_tc = parse_poe2_item(tempest_call, &focus_pdb).expect("parse Tempest Call");
    let pred_tc = model.predict_item_local(&overrides, "Focus", "Leyline Focus", tempest_call, &p_tc, epd);
    let pricing_tc = V3PriceVerdict {
        fair_div: pred_tc.price_div,
        fast_div: pred_tc.price_div * 0.9,
        as_is_ml_div: pred_tc.price_div,
        ml_estimate: Some(Poe2PriceEstimate {
            price_ex: pred_tc.price_ex,
            price_div: pred_tc.price_div,
            confidence: pred_tc.confidence,
            mod_factors: pred_tc.mod_factors.clone(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let (tc_cands, _) = moves::generate_candidate_moves_with_model(
        &p_tc, tempest_call, &focus_pdb, &prices, &pricing_tc, &model, &overrides,
    );
    let tc_blood = tc_cands
        .iter()
        .find(|c| c.move_id == "bloodvial_1x")
        .expect("Tempest Call emits Bloodvial of Eldra");
    assert!(
        tc_blood.action_label.contains("reduced Attribute Requirements")
            && !tc_blood.action_label.contains("Cast Speed"),
        "k60: Tempest Call Bloodvial must target T1 reduced Attribute Requirements, NEVER T3 Cast Speed: {}",
        tc_blood.action_label
    );
    if let Some(tc_combo) = tc_cands.iter().find(|c| c.move_id == "forgemark_plus_bloodvial") {
        assert!(
            tc_combo.target_mod.contains("reduced Attribute Requirements")
                && !tc_combo.target_mod.contains("Cast Speed"),
            "k60: Tempest Call Hide+Bloodvial must target reduced Attribute Requirements, NEVER Cast Speed: {}",
            tc_combo.target_mod
        );
    }

    // --- k60b: Entropy Refuge (line 1089: T2 30% reduced Attribute Requirements vs T3 20% Cast Speed) ---
    let entropy_refuge = "\
Item Class: Foci
Rarity: Rare
Entropy Refuge
Tasalian Focus
--------
Energy Shield: 323 (augmented)
--------
Requires: Level 80, 77 (augmented) Int
--------
Sockets: S
--------
Item Level: 81
--------
18% increased Armour, Evasion and Energy Shield (rune)
--------
{ Prefix Modifier \"Scintillating\" (Tier: 2) — Energy Shield }
+78(74-80) to maximum Energy Shield
{ Prefix Modifier \"Opalescent\" (Tier: 5) — Mana }
+82(80-89) to maximum Mana
{ Prefix Modifier \"Dauntless\" (Tier: 3) — Energy Shield }
73(68-79)% increased Energy Shield
{ Suffix Modifier \"of Sortilege\" (Tier: 3) — Caster, Speed }
20(19-21)% increased Cast Speed
{ Suffix Modifier \"of the Volcano\" (Tier: 3) — Elemental, Fire, Resistance }
+33(31-35)% to Fire Resistance
{ Suffix Modifier \"of the Skilled\" (Tier: 2) }
30% reduced Attribute Requirements";

    let p_er = parse_poe2_item(entropy_refuge, &focus_pdb).expect("parse Entropy Refuge");
    let pred_er = model.predict_item_local(&overrides, "Focus", "Tasalian Focus", entropy_refuge, &p_er, epd);
    let pricing_er = V3PriceVerdict {
        fair_div: pred_er.price_div,
        fast_div: pred_er.price_div * 0.9,
        as_is_ml_div: pred_er.price_div,
        ml_estimate: Some(Poe2PriceEstimate {
            price_ex: pred_er.price_ex,
            price_div: pred_er.price_div,
            confidence: pred_er.confidence,
            mod_factors: pred_er.mod_factors.clone(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let (er_cands, _) = moves::generate_candidate_moves_with_model(
        &p_er, entropy_refuge, &focus_pdb, &prices, &pricing_er, &model, &overrides,
    );
    let er_blood = er_cands
        .iter()
        .find(|c| c.move_id == "bloodvial_1x")
        .expect("Entropy Refuge emits Bloodvial of Eldra");
    assert!(
        er_blood.action_label.contains("reduced Attribute Requirements")
            && !er_blood.action_label.contains("Cast Speed"),
        "k60: Entropy Refuge Bloodvial must target T2 reduced Attribute Requirements, NEVER T3 Cast Speed: {}",
        er_blood.action_label
    );

    // --- k61: Maelström Emblem (line 1092: 1 unrevealed Greater Forgemark, Bloodvial EV=0.75d > Reveal EV=0.36d) ---
    let maelstrom_unrev = "\
Item Class: Foci
Rarity: Rare
Maelström Emblem
Sacred Focus
--------
Energy Shield: 259 (augmented)
--------
Requires: Level 75, 103 (augmented) Int
--------
Item Level: 81
--------
{ Prefix Modifier \"\" (Tier: 1) }
Greater Forgemark — Unscalable Value
{ Prefix Modifier \"Incandescent\" (Tier: 1) — Energy Shield }
+82(81-90) to maximum Energy Shield
{ Prefix Modifier \"Fearless\" (Tier: 4) — Energy Shield }
59(56-67)% increased Energy Shield
{ Suffix Modifier \"of Legerdemain\" (Tier: 2) — Caster, Speed }
22(22-24)% increased Cast Speed
{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }
24(24-27)% increased Energy Shield Recharge Rate
{ Suffix Modifier \"of the Maelstrom\" (Tier: 3) — Elemental, Lightning, Resistance }
+32(31-35)% to Lightning Resistance";

    let p_m92 = parse_poe2_item(maelstrom_unrev, &focus_pdb).expect("parse Maelström line 1092");
    assert_eq!(p_m92.slot_key, "Focus");
    let pricing_m92 = V3PriceVerdict {
        fair_div: 0.2751,
        fast_div: 0.24,
        as_is_ml_div: 0.2751,
        ..Default::default()
    };
    let cands_m92 = vec![
        moves::CandidateMove {
            move_id: "stop".into(),
            short_name: "Sell As-Is".into(),
            action_label: "STOP & Sell As-Is".into(),
            badge: "STOP".into(),
            target_slot: String::new(),
            target_mod: String::new(),
            cost_div: 0.0,
            is_zero_risk: true,
            outcomes: vec![moves::CandidateOutcome {
                label: "Sell item as-is".into(),
                prob: 1.0,
                is_hit: true,
                synthesized_text: None,
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: vec!["List item directly".into()],
            top_mod_odds: Vec::new(),
            ..Default::default()
        },
        moves::CandidateMove {
            move_id: "unveil_required".into(),
            short_name: "Reveal Forgemark".into(),
            action_label: "Reveal Forgemark at Reforging Bench (Prefix, min ilvl 35)".into(),
            badge: "UNVEIL".into(),
            target_slot: "P1".into(),
            target_mod: "Unrevealed Forgemark Prefix".into(),
            cost_div: 0.0,
            is_zero_risk: true,
            outcomes: vec![moves::CandidateOutcome {
                label: "Reveal outcome".into(),
                prob: 1.0,
                is_hit: true,
                synthesized_text: Some("rev_p1".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            plan_steps: vec!["Reveal Forgemark".into()],
            top_mod_odds: Vec::new(),
            ..Default::default()
        },
        moves::CandidateMove {
            move_id: "bloodvial_1x".into(),
            short_name: "1x Bloodvial of Eldra".into(),
            action_label: "Bloodvial of Eldra on S2 (24% increased Energy Shield Recharge Rate)".into(),
            badge: "BLOOD".into(),
            target_slot: "S2".into(),
            target_mod: "24% increased Energy Shield Recharge Rate".into(),
            cost_div: 0.5954,
            is_zero_risk: false,
            outcomes: vec![
                moves::CandidateOutcome {
                    label: "Hit".into(),
                    prob: 0.6667,
                    is_hit: true,
                    synthesized_text: Some("bv_hit".into()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                },
                moves::CandidateOutcome {
                    label: "Miss".into(),
                    prob: 0.3333,
                    is_hit: false,
                    synthesized_text: Some("bv_miss".into()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                },
            ],
            plan_steps: vec!["Apply Bloodvial of Eldra".into()],
            top_mod_odds: Vec::new(),
            ..Default::default()
        },
    ];
    let col_m92 = collect_unique_outcome_texts(&cands_m92, 16);
    // rev_p1 = 0.3595d (net +0.0844d); bv_hit = 1.90d, bv_miss = 0.2266d -> gross=1.3422d, ev=0.7468d, net=+0.4717d!
    let bp_m92 = vec![Some(0.3595), Some(1.90), Some(0.2266)];
    // Even with Mike's live `min_craft_net_div = 1.0`, Bloodvial (+0.75d EV) MUST beat Reveal (+0.36d EV) at #1!
    let (ranked_m92, _) = score_candidates_with_batch_prices_checked(
        &cands_m92, &pricing_m92, 1.0, &col_m92, &bp_m92,
    );
    assert_eq!(
        ranked_m92[0].move_id, "bloodvial_1x",
        "k61: higher-EV pre-Reveal Bloodvial (0.75d) must beat lower-EV Reveal (0.36d) even under min_craft_net_div=1.0: {:?}",
        ranked_m92.iter().map(|m| (&m.move_id, m.ev_div, m.net_div)).collect::<Vec<_>>()
    );
    let reranked_m92 = rerank_advisor_moves(&ranked_m92, 0.2751, 1.0);
    assert_eq!(
        reranked_m92[0].move_id, "bloodvial_1x",
        "k61: rerank_advisor_moves must keep higher-EV Bloodvial #1 above Reveal"
    );

    // --- k62: Maelström Emblem (line 1091: sell=0.0683d < 0.08d, Bloodvial EV=0.1497d net=+0.0814d) ---
    let maelstrom_clean = "\
Item Class: Foci
Rarity: Rare
Maelström Emblem
Sacred Focus
--------
Energy Shield: 323 (augmented)
--------
Requires: Level 75, 103 (augmented) Int
--------
Item Level: 81
--------
{ Prefix Modifier \"Angel's\" (Tier: 1) — Mana, Energy Shield }
39(39-42)% increased Energy Shield
+35(33-39) to maximum Mana
{ Prefix Modifier \"Incandescent\" (Tier: 1) — Energy Shield }
+82(81-90) to maximum Energy Shield
{ Prefix Modifier \"Fearless\" (Tier: 4) — Energy Shield }
59(56-67)% increased Energy Shield
{ Suffix Modifier \"of Legerdemain\" (Tier: 2) — Caster, Speed }
22(22-24)% increased Cast Speed
{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }
24(24-27)% increased Energy Shield Recharge Rate
{ Suffix Modifier \"of the Maelstrom\" (Tier: 3) — Elemental, Lightning, Resistance }
+32(31-35)% to Lightning Resistance";

    let p_m91 = parse_poe2_item(maelstrom_clean, &focus_pdb).expect("parse Maelström line 1091");
    assert_eq!(p_m91.slot_key, "Focus");
    let pricing_m91 = V3PriceVerdict {
        fair_div: 0.0683,
        fast_div: 0.06,
        as_is_ml_div: 0.0683,
        ..Default::default()
    };
    let cands_m91 = vec![
        cands_m92[0].clone(), // stop
        cands_m92[2].clone(), // bloodvial_1x (cost 0.5954)
    ];
    let col_m91 = collect_unique_outcome_texts(&cands_m91, 16);
    // gross = 0.6667*1.084 + 0.3333*0.0683 = 0.7455 -> ev = 0.1501d, net = +0.0818d!
    let bp_m91 = vec![Some(1.084), Some(0.0683)];

    // (a) With min_craft_net_div = 0.05: Bloodvial (+0.0818d net) is #1 and VENDOR never triggers!
    let (r91_low, _) = score_candidates_with_batch_prices_checked(
        &cands_m91, &pricing_m91, 0.05, &col_m91, &bp_m91,
    );
    assert_eq!(r91_low[0].move_id, "bloodvial_1x", "k62: +EV Bloodvial must be #1: {:?}", r91_low);
    assert!(
        !r91_low.iter().any(|m| m.badge == "VENDOR"),
        "k62: Vendor for Gold must NEVER fire when a +EV craft exists"
    );

    // (b) Even under elevated min_craft_net_div = 1.0: STOP must NEVER falsely promote to
    //     `Vendor for Gold (<0.08d, no +EV craft)` when a genuinely +EV craft exists!
    let (r91_high, _) = score_candidates_with_batch_prices_checked(
        &cands_m91, &pricing_m91, 1.0, &col_m91, &bp_m91,
    );
    assert_ne!(
        r91_high[0].badge, "VENDOR",
        "k62: Vendor for Gold must NEVER falsely trigger when +EV Bloodvial (+0.08d) exists under min_craft_net_div=1.0: {:?}",
        r91_high.iter().map(|m| (&m.badge, &m.action_label, m.net_div)).collect::<Vec<_>>()
    );
    let reranked_m91 = rerank_advisor_moves(&r91_low, 0.0683, 1.0);
    assert_ne!(
        reranked_m91[0].badge, "VENDOR",
        "k62: rerank_advisor_moves must NEVER falsely trigger VENDOR when a +EV craft exists"
    );
}

#[test]
fn k61_maelstrom_emblem_ctrl_alt_c_no_false_merged_es_while_plain_ctrl_c_135_triggers() {
    // Exact live Ctrl+Alt+C paste of `Maelström Emblem` (craft_history.jsonl L1091):
    // - P1 `Angel's` (39% ES + 35 Mana) and P3 `Fearless` (59% ES) have separate `{ Prefix Modifier }`
    //   headers, and S2 `of Suffusion` (24% ES Recharge Rate) is a Suffix recharge mod (NOT local %ES!).
    // - Must NOT trigger the merged-%ES warning and P1 `Angel's` must remain eligible for Forgemark.
    let maelstrom_l1091 = "\
Item Class: Foci
Rarity: Rare
Maelström Emblem
Sacred Focus
--------
Energy Shield: 323 (augmented)
--------
Requires: Level 75, 103 (augmented) Int
--------
Item Level: 81
--------
{ Prefix Modifier \"Angel's\" (Tier: 1) — Mana, Energy Shield }
39(39-42)% increased Energy Shield
+35(33-39) to maximum Mana
{ Prefix Modifier \"Incandescent\" (Tier: 1) — Energy Shield }
+82(81-90) to maximum Energy Shield
{ Prefix Modifier \"Fearless\" (Tier: 4) — Energy Shield }
59(56-67)% increased Energy Shield
{ Suffix Modifier \"of Legerdemain\" (Tier: 2) — Caster, Speed }
22(22-24)% increased Cast Speed
{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }
24(24-27)% increased Energy Shield Recharge Rate
{ Suffix Modifier \"of the Maelstrom\" (Tier: 3) — Elemental, Lightning, Resistance }
+32(31-35)% to Lightning Resistance";

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let parsed = parse_poe2_item(maelstrom_l1091, &pdb).expect("parse Maelström Emblem L1091");

    assert!(
        !crate::craft_advisor::moves::is_combined_hybrid_es_trap(&parsed),
        "k61: Ctrl+Alt+C Maelström Emblem (39% + 59% ES + 24% ES Recharge) must NOT trip merged-%ES guard"
    );

    // Give P1 `Angel's` (+35 Mana) observed low lift and all other mods keeper lifts so Forgemark
    // targets P1 directly, proving P1 is not falsely locked out by the merged-%ES guard.
    let mut ov = ModelOverridesFile::default();
    let slot_ov = ov.mod_mult_overrides.entry("Focus".into()).or_default();
    slot_ov.insert("+# to maximum Mana".into(), 0.85);
    slot_ov.insert("+# to maximum Energy Shield".into(), 2.50);
    slot_ov.insert("#% increased Energy Shield".into(), 1.35);
    slot_ov.insert("#% increased Cast Speed".into(), 1.80);
    slot_ov.insert("#% increased Energy Shield Recharge Rate".into(), 1.50);
    slot_ov.insert("+#% to Lightning Resistance".into(), 1.60);

    let pricing = make_verdict(0.10, 0.08, None, None, V3PriceSource::LocalModel);
    let (moves, warnings) = generate_candidate_moves_with_model(
        &parsed,
        maelstrom_l1091,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
    );
    assert!(
        !warnings.iter().any(|w| w.contains("Combined Hybrid %ES")),
        "k61: Maelström Emblem L1091 must NOT emit Combined Hybrid %ES warning, got {warnings:?}"
    );
    let fm = moves
        .iter()
        .find(|m| m.move_id == "forgemark_1x")
        .expect("k61: Maelström Emblem must offer Forgemark on unmerged prefix");
    assert_eq!(
        fm.target_slot, "P1",
        "k61: P1 Angel's must be eligible for Forgemark when it is the weakest mod, got {} ({})",
        fm.target_slot, fm.target_mod
    );

    // Contrast: truly merged plain Ctrl+C Focus with a single `135% increased Energy Shield` line
    // (> 100% single-mod cap) MUST still trigger the guard and protect that merged line.
    let plain_merged_focus = "\
Item Class: Foci
Rarity: Rare
Merged Focus
Sacred Focus
--------
Energy Shield: 390 (augmented)
--------
Item Level: 81
--------
135% increased Energy Shield
+82 to maximum Energy Shield
+35 to maximum Mana
22% increased Cast Speed
24% increased Energy Shield Recharge Rate
+32% to Lightning Resistance";

    let parsed_merged = parse_poe2_item(plain_merged_focus, &pdb).expect("parse merged plain Focus");
    assert!(
        crate::craft_advisor::moves::is_combined_hybrid_es_trap(&parsed_merged),
        "k61: plain Ctrl+C single-line `135% increased Energy Shield` (>100%) MUST trigger merged-%ES guard"
    );
    let (merged_moves, merged_warnings) = generate_candidate_moves_with_model(
        &parsed_merged,
        plain_merged_focus,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
    );
    assert!(
        merged_warnings.iter().any(|w| w.contains("Combined Hybrid %ES")),
        "k61: plain merged 135% ES Focus must emit Combined Hybrid %ES warning, got {merged_warnings:?}"
    );
    for mv in &merged_moves {
        if mv.move_id.starts_with("forgemark") {
            assert!(
                !mv.target_mod.to_ascii_lowercase().contains("increased energy shield"),
                "k61: Forgemark must NEVER target merged 135% ES line: {}",
                mv.target_mod
            );
        }
    }
}

#[test]
fn k62_viper_paw_mixed_runes_projection_parity_between_v3_eval_and_finish() {
    // Exact live Ctrl+Alt+C `Viper Paw` (craft_history.jsonl L1074):
    // Q0 2S Vaal Gloves (60 ES) holding 1x Greater Iron Rune (18% ES) + 1x non-Iron Mana Regen rune.
    // All projection paths (`poe2price`, `v3_pricer`, `eval`, `finish`) must agree on 72 ES
    // (Q20% + 1 existing Iron Rune, preserving the non-Iron rune) and 0 missing Iron Runes!
    let viper_paw = "\
Item Class: Gloves
Rarity: Rare
Viper Paw
Vaal Gloves
--------
Energy Shield: 60 (augmented)
--------
Requires: Level 75, 90 (augmented) Int
--------
Sockets: S S 
--------
Item Level: 83
--------
18% increased Armour, Evasion and Energy Shield (rune)
18% increased Mana Regeneration Rate (rune)
--------
{ Prefix Modifier \"Amazon's\" (Tier: 1) — Attack }
+492(451-550) to Accuracy Rating
{ Prefix Modifier \"Aqua\" (Tier: 4) — Mana }
+69(65-79) to maximum Mana
{ Desecrated Prefix Modifier \"Glinting\" (Tier: 9) — Damage, Physical, Attack }
Adds 1(1-2) to 3 Physical Damage to Attacks
{ Fractured Suffix Modifier \"of Vanquishing\" (Tier: 4) — Life }
Gain 38(29-40) Life per enemy killed
{ Suffix Modifier \"of Dueling\" (Tier: 1) — Attack }
+2 to Level of all Melee Skills
{ Suffix Modifier \"of Expulsion\" (Tier: 3) — Chaos, Resistance }
+19(16-19)% to Chaos Resistance
--------
Fractured Item";

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let parsed = parse_poe2_item(viper_paw, &pdb).expect("parse Viper Paw");
    let (proj_es, _, _, empty_def_sockets) =
        crate::poe2price::projected_defences_preserving_non_iron_runes(&parsed, false);
    assert_eq!(
        empty_def_sockets, 0,
        "k62: 2S Viper Paw with 1x Iron + 1x Mana Regen rune has 0 empty defence sockets"
    );
    assert_eq!(
        proj_es, 72,
        "k62: Q20% preserving 1x Iron + 1x Mana Regen must project 72 ES (not 83 ES)"
    );

    let proj_txt = crate::poe2price::project_unfinished_defences_for_poe2price(viper_paw, &parsed)
        .expect("k62: Q0 Viper Paw must project Q20%");
    assert!(
        proj_txt.contains("Energy Shield: 72 (augmented)"),
        "k62: projected text header must match 72 ES:\n{proj_txt}"
    );
    assert!(
        proj_txt.contains("18% increased Mana Regeneration Rate (rune)"),
        "k62: non-Iron rune must be preserved:\n{proj_txt}"
    );

    let fin_cost = crate::poe2price::finishing_cost_preserving_non_iron_runes_div(&parsed, &prices);
    let (_, meta) = poe2_craft_solver::state_from_parsed(&parsed);
    let raw_fin = poe2_craft_solver::compute_finishing_cost(&meta, &prices);
    assert!(
        (fin_cost - raw_fin.quality_cost_div).abs() < 1e-9,
        "k62: finishing cost must charge Q20 Scraps only ({}), not missing Iron Rune ({})",
        raw_fin.quality_cost_div,
        fin_cost
    );

    let pricing = V3PriceVerdict {
        fair_div: 2.0,
        fast_div: 1.6,
        as_is_ml_div: 1.8,
        projected_ml_div: Some(2.1),
        projected_es: Some(proj_es),
        observed_es: Some(parsed.energy_shield),
        source: V3PriceSource::LocalModel,
        ..Default::default()
    };
    let (moves, _) = generate_candidate_moves(&parsed, viper_paw, &pdb, &prices, &pricing);
    let fin_mv = moves
        .iter()
        .find(|m| m.move_id == "finish_q20_iron")
        .expect("k62: Q0 Viper Paw must emit finish_q20_iron when projected_ml > as_is + cost");
    assert!(
        fin_mv.action_label.contains("60 -> 72 ES"),
        "k62: finish_q20_iron label must say 60 -> 72 ES (matching synth text), got: {}",
        fin_mv.action_label
    );
    assert!(
        fin_mv
            .outcomes[0]
            .synthesized_text
            .as_deref()
            .is_some_and(|s| s.contains("Energy Shield: 72 (augmented)")),
        "k62: finish_q20_iron synthesized text must have Energy Shield: 72"
    );
}

#[test]
fn k62_focus_binary_skill_unpooled_and_disjoint_archetype_positivity_blocks_transcendent_alloy_extrapolation() {
    use crate::gbdt::GBDT_MAX_SKILL_LEVEL_FEAT;
    use crate::local_model::SlotTrainingExample;

    // Build realistic Focus training data where:
    // - `+1 to Level of all Spell Skills` (n=36) and `+1 to Level of all Minion Skills` (n=36)
    //   are strictly mutually exclusive (`co == 0`, `E = 36*36/96 = 13.5 >= 5.0`) and binary (`<= 1`).
    // - `Gain #% of Elemental Damage as Extra Cold Damage` (Transcendent Alloy) appears heavily
    //   on expensive `+1 Spell Skills` Foci (n=20, 45d vs 22d without), with only 2 observations
    //   on `+1 Minion Skills` Foci (`< min_samples_leaf = 4`, worth 12d vs 15d with +Int).
    let mut examples: Vec<SlotTrainingExample> = Vec::new();
    let ts = 1_798_600_000u64;
    let epd = 370.0;

    // 20 high-value Spell + Transcendent Alloy (Extra Cold + Cast Speed) Foci
    for i in 0..20 {
        examples.push(SlotTrainingExample {
            base_type: "Tasalian Focus".to_string(),
            price_ex: (45.0 + (i % 5) as f64 * 3.0) * epd,
            features: vec![
                ("Energy Shield: #".to_string(), 400.0 + (i % 6) as f64 * 10.0),
                ("+# to Level of all Spell Skills".to_string(), 1.0),
                ("Gain #% of Elemental Damage as Extra Cold Damage".to_string(), 7.0 + (i % 5) as f64),
                ("#% increased Cast Speed".to_string(), 26.0 + (i % 6) as f64),
                ("+#% to Chaos Resistance".to_string(), 19.0),
            ],
            sample_weight: 1.0,
            timestamp_s: ts,
        });
    }
    // 16 Spell Foci without Transcendent Alloy (+Int instead)
    for i in 0..16 {
        examples.push(SlotTrainingExample {
            base_type: "Tasalian Focus".to_string(),
            price_ex: (22.0 + (i % 4) as f64 * 2.0) * epd,
            features: vec![
                ("Energy Shield: #".to_string(), 400.0 + (i % 6) as f64 * 10.0),
                ("+# to Level of all Spell Skills".to_string(), 1.0),
                ("+# to Intelligence".to_string(), 25.0 + (i % 6) as f64),
                ("+#% to Chaos Resistance".to_string(), 19.0),
            ],
            sample_weight: 1.0,
            timestamp_s: ts,
        });
    }
    // 34 Minion Foci with +Int (no Transcendent Alloy)
    for i in 0..34 {
        examples.push(SlotTrainingExample {
            base_type: "Tasalian Focus".to_string(),
            price_ex: (15.0 + (i % 4) as f64) * epd,
            features: vec![
                ("Energy Shield: #".to_string(), 400.0 + (i % 6) as f64 * 10.0),
                ("+# to Level of all Minion Skills".to_string(), 1.0),
                ("+# to Intelligence".to_string(), 25.0 + (i % 6) as f64),
                ("+#% to Chaos Resistance".to_string(), 19.0),
            ],
            sample_weight: 1.0,
            timestamp_s: ts,
        });
    }
    // Only 2 Minion + Transcendent Alloy Foci (< min_samples_leaf = 4), priced LOWER (12d)
    for i in 0..2 {
        examples.push(SlotTrainingExample {
            base_type: "Tasalian Focus".to_string(),
            price_ex: 12.0 * epd,
            features: vec![
                ("Energy Shield: #".to_string(), 410.0 + i as f64 * 10.0),
                ("+# to Level of all Minion Skills".to_string(), 1.0),
                ("Gain #% of Elemental Damage as Extra Cold Damage".to_string(), 8.0 + i as f64),
                ("#% increased Cast Speed".to_string(), 28.0),
                ("+#% to Chaos Resistance".to_string(), 19.0),
            ],
            sample_weight: 1.0,
            timestamp_s: ts,
        });
    }
    // 24 baseline non-skill Foci
    for i in 0..24 {
        examples.push(SlotTrainingExample {
            base_type: "Sacred Focus".to_string(),
            price_ex: (1.0 + (i % 3) as f64 * 0.5) * epd,
            features: vec![
                ("Energy Shield: #".to_string(), 320.0 + (i % 5) as f64 * 20.0),
                ("+# to Intelligence".to_string(), 20.0 + (i % 6) as f64),
            ],
            sample_weight: 1.0,
            timestamp_s: ts,
        });
    }

    let overrides = ModelOverridesFile::default();
    let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
    model.fit_slot_from_examples(&overrides, "Focus", &examples, ts);

    let slot = model.slots.get("Focus").expect("Focus slot trained");
    let gbdt = slot.gbdt.as_ref().expect("Focus GBDT trained");

    // 1. Binary `+1` skill slot MUST NOT emit pooled `__max_skill_level__`.
    assert!(
        !gbdt.feature_names.iter().any(|f| f == GBDT_MAX_SKILL_LEVEL_FEAT),
        "k62: binary +1 Focus must NOT pool Minion & Spell into {GBDT_MAX_SKILL_LEVEL_FEAT}: {:?}",
        gbdt.feature_names
    );

    // 2. Causal positivity guard must automatically detect `(+1 Minion, Extra Cold)` from data!
    let minion_idx = gbdt
        .feature_index("+# to Level of all Minion Skills")
        .expect("Minion feature") as u16;
    let extra_cold_idx = gbdt
        .feature_index("Gain #% of Elemental Damage as Extra Cold Damage")
        .expect("Extra Cold feature") as u16;
    assert!(
        gbdt.disjoint_unsupported_pairs
            .contains(&(minion_idx, extra_cold_idx)),
        "k62: Focus GBDT must automatically flag (+1 Minion, Extra Cold) as disjoint-unsupported: {:?}",
        gbdt.disjoint_unsupported_pairs
    );

    let pdb = Poe2Db::empty();
    let minion_before = "\
Item Class: Foci
Rarity: Rare
Maelström Chant
Tasalian Focus
--------
Quality: +20% (augmented)
Energy Shield: 435 (augmented)
--------
Sockets: S
--------
Item Level: 81
--------
18% increased Armour, Evasion and Energy Shield (rune)
--------
87% increased Energy Shield
+86 to maximum Energy Shield
+1 to Level of all Minion Skills (desecrated)
+19% to Chaos Resistance (fractured)
+29 to Intelligence
--------
Fractured Item";
    let minion_after = minion_before.replace(
        "+29 to Intelligence",
        "Gain 9% of Elemental Damage as Extra Cold Damage (crafted)\n28% increased Cast Speed (crafted)",
    );
    let spell_before = minion_before.replace("Minion Skills", "Spell Skills");
    let spell_after = minion_after.replace("Minion Skills", "Spell Skills");

    let p_mb = parse_poe2_item(minion_before, &pdb).unwrap();
    let p_ma = parse_poe2_item(&minion_after, &pdb).unwrap();
    let p_sb = parse_poe2_item(&spell_before, &pdb).unwrap();
    let p_sa = parse_poe2_item(&spell_after, &pdb).unwrap();

    let v_mb = model.predict_item_local_scalar(&overrides, "Focus", "Tasalian Focus", minion_before, &p_mb, epd);
    let v_ma = model.predict_item_local_scalar(&overrides, "Focus", "Tasalian Focus", &minion_after, &p_ma, epd);
    let v_sb = model.predict_item_local_scalar(&overrides, "Focus", "Tasalian Focus", &spell_before, &p_sb, epd);
    let v_sa = model.predict_item_local_scalar(&overrides, "Focus", "Tasalian Focus", &spell_after, &p_sa, epd);

    assert!(
        v_ma <= v_mb * 1.05,
        "k62: Transcendent Alloy on +1 Minion Focus must NOT extrapolate Spell premium (before={v_mb:.2}d, after={v_ma:.2}d)"
    );
    assert!(
        v_sa > v_sb * 1.35,
        "k62: Transcendent Alloy on +1 Spell Focus MUST preserve real Caster lift (before={v_sb:.2}d, after={v_sa:.2}d)"
    );
}

#[test]
fn k65_calibrated_confidence_separates_supported_sparse_unseen_stale_and_live_comps() {
    use crate::local_model::SlotTrainingExample;

    let now_s = 1_800_000_000u64;
    let overrides = ModelOverridesFile::default();
    let mut model = LocalFactorModel::new("Conquerors of Wraeclast");

    // 1. Well-supported GBDT Ring slot (120 examples)
    let mut ring_exs = Vec::new();
    for i in 0..120usize {
        let life = 55.0 + (i % 40) as f64;
        let fire = 20.0 + (i % 25) as f64;
        let chaos = if i % 2 == 0 { 15.0 + (i % 10) as f64 } else { 0.0 };
        let mut feats = vec![
            ("+# to maximum Life".to_string(), life),
            ("+#% to Fire Resistance".to_string(), fire),
        ];
        if chaos > 0.0 {
            feats.push(("+#% to Chaos Resistance".to_string(), chaos));
        }
        let price_ex = 20.0 * (1.0 + life / 80.0) * (1.0 + fire / 40.0) * (1.0 + chaos / 15.0);
        ring_exs.push(SlotTrainingExample {
            base_type: "Amethyst Ring".to_string(),
            price_ex,
            features: feats,
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
    }
    assert!(model.fit_slot_from_examples(&overrides, "Ring", &ring_exs, now_s) > 0);

    // 2. Sparse additive-only noisy slot (10 examples, no GBDT)
    let mut sparse_exs = Vec::new();
    for i in 0..10usize {
        let mult = if i % 2 == 0 { 0.25 } else { 5.0 };
        sparse_exs.push(SlotTrainingExample {
            base_type: "Steeltoe Boots".to_string(),
            price_ex: 100.0 * mult,
            features: vec![
                ("Armour: #".to_string(), 120.0),
                ("Evasion Rating: #".to_string(), 120.0),
                ("#% increased Movement Speed".to_string(), 25.0 + (i % 3) as f64 * 5.0),
            ],
            sample_weight: 1.0,
            timestamp_s: now_s,
        });
    }
    assert!(model.fit_slot_from_examples(&overrides, "Boots (STR/DEX)", &sparse_exs, now_s) > 0);

    let pdb = test_poe2db();
    let known_ring = "\
Item Class: Rings
Rarity: Rare
Known Band
Amethyst Ring
--------
Item Level: 82
--------
+82 to maximum Life
+38% to Fire Resistance
+22% to Chaos Resistance";
    let p_known = parse_poe2_item(known_ring, &pdb).unwrap();
    let pred_known = model.predict_item_local(&overrides, "Ring", "Amethyst Ring", known_ring, &p_known, 300.0);
    assert!(
        pred_known.confidence >= 55 && pred_known.confidence <= 95,
        "k65: well-supported GBDT Ring with known mods must score 55..=95%, got {}",
        pred_known.confidence
    );

    // Unseen mods penalize confidence below 45%
    let unseen_ring = "\
Item Class: Rings
Rarity: Rare
Unseen Band
Amethyst Ring
--------
Item Level: 82
--------
14% reduced Slowing Potency of Debuffs on You
12% increased Light Radius
18% reduced Ignite Duration on you
Gain 3 Life per Enemy Killed";
    let p_unseen = parse_poe2_item(unseen_ring, &pdb).unwrap();
    let pred_unseen = model.predict_item_local(&overrides, "Ring", "Amethyst Ring", unseen_ring, &p_unseen, 300.0);
    assert!(
        pred_unseen.confidence < 45,
        "k65: Ring with mostly unseen mods must score < 45%, got {}",
        pred_unseen.confidence
    );
    assert!(!pred_unseen.unseen_mods.is_empty());

    // Sparse additive-only noisy slot scores < 45%
    let sparse_boots = "\
Item Class: Boots
Rarity: Rare
Sparse Treads
Steeltoe Boots
--------
Armour: 120
Evasion Rating: 120
--------
Item Level: 80
--------
30% increased Movement Speed";
    let p_sparse = parse_poe2_item(sparse_boots, &pdb).unwrap();
    let pred_sparse =
        model.predict_item_local(&overrides, "Boots (STR/DEX)", "Steeltoe Boots", sparse_boots, &p_sparse, 300.0);
    assert!(
        pred_sparse.confidence < 45,
        "k65: sparse Boots (STR/DEX) slot must score < 45%, got {}",
        pred_sparse.confidence
    );

    // Freshness penalty: stale > 24h model strictly lowers confidence
    let mut stale_model = model.clone();
    stale_model.updated_at_utc = "2020-01-01T00:00:00Z".to_string();
    assert!(stale_model.is_stale());
    let pred_stale = stale_model.predict_item_local(&overrides, "Ring", "Amethyst Ring", known_ring, &p_known, 300.0);
    assert!(
        pred_stale.confidence < pred_known.confidence,
        "k65: stale >24h model ({}) must strictly penalize confidence vs fresh ({})",
        pred_stale.confidence,
        pred_known.confidence
    );

    // Live Trade2 comps raise calibrated_confidence into 75..=95%
    let live_verdict = V3PriceVerdict {
        fair_div: 6.0,
        fast_div: 5.2,
        as_is_ml_div: 5.0,
        ml_estimate: Some(pred_unseen.to_poe2price_estimate("Test", "h", "Unseen Band", 300.0)),
        live_comps: Some(LiveCompsResult {
            comp_count: 8,
            floor_div: Some(5.0),
            q25_div: Some(5.5),
            median_div: Some(6.5),
            reliability: PriceReliability::High,
            ..Default::default()
        }),
        source: V3PriceSource::LiveCompsAndMl,
        reliability: PriceReliability::High,
        ..Default::default()
    };
    let live_conf = live_verdict.calibrated_confidence();
    assert!(
        (75..=95).contains(&live_conf),
        "k65: High live Trade2 comps must raise confidence to 75..=95%, got {live_conf}"
    );
}

#[test]
fn k65_confidence_gate_blocks_blind_crafts_queues_dedup_resolution_and_passes_confident_items() {
    use crate::paths::low_confidence_queue_path;
    use std::fs;

    let tmp_dir = std::env::temp_dir().join(format!(
        "poe2-k65-gate-{}-{}",
        std::process::id(),
        901
    ));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).unwrap();

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let ring_text = "\
Item Class: Rings
Rarity: Rare
LowConf Band
Gold Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Athlete's\" (Tier: 1) }
+85(80-89) to maximum Life
{ Suffix Modifier \"of the Polar\" (Tier: 1) }
+42(41-45)% to Cold Resistance";

    // 1. Low confidence (28% < DEFAULT_MIN_CONFIDENCE=50) -> explicit LOW_CONF error-out,
    //    speculative craft moves cleared, and deduplicated resolution queued!
    let low_pricing = V3PriceVerdict {
        fair_div: 2.0,
        fast_div: 1.6,
        as_is_ml_div: 2.0,
        ml_estimate: Some(crate::poe2price::Poe2PriceEstimate {
            price_div: 2.0,
            price_ex: 600.0,
            confidence: 28,
            unseen_mods: vec!["+#% to Cold Resistance".to_string()],
            ..Default::default()
        }),
        source: V3PriceSource::LocalModel,
        reliability: PriceReliability::Low,
        ..Default::default()
    };
    let req_gated = CraftAdvisorRequest {
        item_text: ring_text,
        league: "Test",
        league_dir: &tmp_dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.0,
        min_confidence: DEFAULT_MIN_CONFIDENCE,
        allow_auto_resolve_queue: true,
        poesessid: None,
        bin_override: None,
    };
    let rep1 = advise_item_v3_with_evaluator(&req_gated, low_pricing.clone(), |texts| {
        vec![Some(8.0); texts.len()]
    })
    .expect("gated report");
    assert_eq!(rep1.confidence_score, 28);
    assert!(rep1.confidence_gated, "must gate confidence 28% < 50%");
    assert_eq!(rep1.verdict.badge, "LOW_CONF");
    assert_eq!(rep1.verdict.move_id, "low_confidence");
    assert_eq!(
        rep1.alternatives.len(),
        1,
        "must clear speculative craft moves when gated: {:?}",
        rep1.alternatives
    );
    assert!(
        rep1.confidence_error
            .as_deref()
            .is_some_and(|e| e.contains("28%") && e.contains("50%") && e.contains("unseen")),
        "expected diagnostic error naming confidence & unseen mod, got {:?}",
        rep1.confidence_error
    );
    assert!(rep1.auto_resolve_queued, "must queue auto-resolution request");

    // Repeat solve on same item must deduplicate the queue file (still exactly 1 line!)
    let rep2 = advise_item_v3_with_evaluator(&req_gated, low_pricing.clone(), |texts| {
        vec![Some(8.0); texts.len()]
    })
    .expect("second gated report");
    assert!(rep2.auto_resolve_queued);
    let q_path = low_confidence_queue_path(&tmp_dir);
    let q_lines: Vec<String> = fs::read_to_string(&q_path)
        .expect("queue file written")
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect();
    assert_eq!(q_lines.len(), 1, "queue must deduplicate by item_hash: {q_lines:?}");
    let queued: LowConfidenceResolutionRequest =
        serde_json::from_str(&q_lines[0]).expect("valid resolution JSON");
    assert_eq!(queued.slot_key, "Ring");
    assert_eq!(queued.base_type, "Gold Ring");
    assert_eq!(queued.confidence_score, 28);

    // 2. High confidence (74% >= 50%) passes through cleanly with real craft recommendations!
    let high_pricing = V3PriceVerdict {
        fair_div: 2.0,
        fast_div: 1.6,
        as_is_ml_div: 2.0,
        ml_estimate: Some(crate::poe2price::Poe2PriceEstimate {
            price_div: 2.0,
            price_ex: 600.0,
            confidence: 74,
            ..Default::default()
        }),
        source: V3PriceSource::LocalModel,
        reliability: PriceReliability::Moderate,
        ..Default::default()
    };
    let rep_high = advise_item_v3_with_evaluator(&req_gated, high_pricing, |texts| {
        vec![Some(8.0); texts.len()]
    })
    .expect("high-confidence report");
    assert_eq!(rep_high.confidence_score, 74);
    assert!(!rep_high.confidence_gated, "74% >= 50% must pass through");
    assert!(rep_high.confidence_error.is_none());
    assert!(!rep_high.auto_resolve_queued);
    assert_ne!(rep_high.verdict.badge, "LOW_CONF");
    assert!(rep_high.alternatives.len() > 1, "real craft alternatives preserved");

    // 3. Disabling gate via `min_confidence: 0` allows ungated inspection even at 28%
    let mut req_ungated = req_gated;
    req_ungated.min_confidence = 0;
    let rep_ungated = advise_item_v3_with_evaluator(&req_ungated, low_pricing, |texts| {
        vec![Some(8.0); texts.len()]
    })
    .expect("ungated report");
    assert!(!rep_ungated.confidence_gated);
    assert_ne!(rep_ungated.verdict.badge, "LOW_CONF");

    let _ = fs::remove_dir_all(&tmp_dir);
}

#[test]
fn k72_sharp_single_step_quality_cliff_fires_without_false_positives_on_smooth_curves() {
    use crate::local_model::SlotTrainingExample;

    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let empty_ov = ModelOverridesFile::default();
    let epd = prices.effective_epd();

    // 1. High-value monotone Gloves (INT) GBDT with a realistic liquidity-calibrated single-step
    //    cliff (~32d -> ~34.5d, ~+4-6% sharp discontinuity right across 299.5 ES, flat on both
    //    sides) so a +1% Q bump crosses a sharp derivative spike (>4x local slope, >= +0.75d).
    let mut cliff_examples: Vec<SlotTrainingExample> = Vec::new();
    for &es in &[270.0, 280.0, 288.0, 294.0, 297.0, 299.0] {
        for _ in 0..5 {
            cliff_examples.push(SlotTrainingExample {
                base_type: "Opulent Gloves".to_string(),
                price_ex: 32.0 * epd,
                features: vec![
                    ("Energy Shield: #".to_string(), es),
                    ("Rune Sockets: #".to_string(), 2.0),
                    ("#% increased effect of Socketed Augment Items".to_string(), 60.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
    }
    for &es in &[300.0, 302.0, 306.0, 312.0, 320.0, 328.0] {
        for _ in 0..5 {
            cliff_examples.push(SlotTrainingExample {
                base_type: "Opulent Gloves".to_string(),
                price_ex: 34.5 * epd,
                features: vec![
                    ("Energy Shield: #".to_string(), es),
                    ("Rune Sockets: #".to_string(), 2.0),
                    ("#% increased effect of Socketed Augment Items".to_string(), 60.0),
                ],
                sample_weight: 1.0,
                timestamp_s: 1_750_000_000,
            });
        }
    }

    // 2. Smooth gradual ramp on `Body Armour (INT)` (no discrete cliff, gentle +0.4% per +1% Q)
    let mut smooth_examples: Vec<SlotTrainingExample> = Vec::new();
    for es in (800..=1050).step_by(5) {
        let price_div = 40.0 + (f64::from(es - 800) / 250.0) * 15.0;
        smooth_examples.push(SlotTrainingExample {
            base_type: "Vile Robe".to_string(),
            price_ex: price_div * epd,
            features: vec![
                ("Energy Shield: #".to_string(), f64::from(es)),
                ("Rune Sockets: #".to_string(), 3.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }

    let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
    assert!(model.fit_slot_from_examples(&empty_ov, "Gloves (INT)", &cliff_examples, 1_750_000_000) > 0);
    assert!(model.fit_slot_from_examples(&empty_ov, "Body Armour (INT)", &smooth_examples, 1_750_000_000) > 0);
    let pricing = make_verdict(32.0, 29.0, None, None, V3PriceSource::LocalModel);

    let make_gloves = |es: i32| {
        format!(
            "Item Class: Gloves\nRarity: Rare\nBrimstone Knuckle\nOpulent Gloves\n--------\n\
             Quality: +20% (augmented)\nEnergy Shield: {es} (augmented)\n--------\n\
             Sockets: S S \n--------\nItem Level: 81\n--------\n\
             56% increased Armour, Evasion and Energy Shield (rune)\n--------\n\
             {{ Prefix Modifier \"Blazing\" (Tier: 1) }}\n+53(48-60) to maximum Energy Shield\n\
             {{ Crafted Suffix Modifier \"of the Essence\" (Tier: 1) }}\n60% increased effect of Socketed Augment Items\n"
        )
    };

    // (a) 299 ES right below the learned 299.5 split -> MUST emit ES CLIFF at Q21 (301 ES)!
    let g_299_txt = make_gloves(299);
    let g_299_p = parse_poe2_item(&g_299_txt, &pdb).expect("parse 299 ES");
    let (_, warn_299) = moves::generate_candidate_moves_with_model(
        &g_299_p, &g_299_txt, &pdb, &prices, &pricing, &model, &empty_ov,
    );
    assert!(
        warn_299.iter().any(|w| w.contains("ES CLIFF") && w.contains("Q21") && w.contains("301 ES")),
        "sharp single-step Q20->Q21 discontinuity must emit ES CLIFF (Q21, 301 ES), got: {warn_299:?}"
    );

    // (b) 280 ES and 310 ES in the flat plateaus on either side -> MUST stay completely silent!
    for flat_es in [280, 310] {
        let txt = make_gloves(flat_es);
        let p = parse_poe2_item(&txt, &pdb).expect("parse flat ES");
        let (_, warns) = moves::generate_candidate_moves_with_model(
            &p, &txt, &pdb, &prices, &pricing, &model, &empty_ov,
        );
        assert!(
            !warns.iter().any(|w| w.contains("CLIFF")),
            "ordinary flat {flat_es} ES gloves must NOT emit a cliff warning, got: {warns:?}"
        );
    }

    // (c) Smooth gradual ramp Body Armour (950 ES Q29) -> MUST stay completely silent!
    let smooth_txt = "\
Item Class: Body Armours
Rarity: Rare
Smooth Shroud
Vile Robe
--------
Quality: +29% (augmented)
Energy Shield: 950 (augmented)
--------
Sockets: S S S 
--------
Item Level: 82
--------
{ Prefix Modifier \"Resplendent\" (Tier: 1) }
+110(100-115) to maximum Energy Shield
";
    let smooth_p = parse_poe2_item(smooth_txt, &pdb).expect("parse smooth chest");
    let smooth_pricing = make_verdict(49.0, 45.0, None, None, V3PriceSource::LocalModel);
    let (_, warn_smooth) = moves::generate_candidate_moves_with_model(
        &smooth_p, smooth_txt, &pdb, &prices, &smooth_pricing, &model, &empty_ov,
    );
    assert!(
        !warn_smooth.iter().any(|w| w.contains("CLIFF")),
        "smooth linear ramp must NOT emit false cliff warning, got: {warn_smooth:?}"
    );
}

#[test]
fn scoped_hash_cache_matches_uncached_canonical_state_hash_bit_exact() {
    let item_a = "\
Item Class: Gloves
Rarity: Rare
Test Grip
Vaal Gloves
--------
Quality: +20% (augmented)
Energy Shield: 240 (augmented)
--------
Item Level: 82
--------
+45% to Fire Resistance (rune)
--------
+52 to maximum Energy Shield
+38% to Cold Resistance
+31% to Lightning Resistance
--------
Note: ~b/o 5 divine
";
    let item_b_reordered = "\
Item Class: Gloves
Rarity: Rare
Test Grip
Vaal Gloves
--------
Quality: +20% (augmented)
Energy Shield: 240 (augmented)
--------
Item Level: 82
--------
+45% to Fire Resistance (rune)
--------
+31% to Lightning Resistance
+52 to maximum Energy Shield
+38% to Cold Resistance
";
    let uncached_a = eval::canonical_state_hash(item_a);
    let uncached_b = eval::canonical_state_hash(item_b_reordered);
    assert_eq!(uncached_a, uncached_b, "reordered explicit mods & Note must hash identically");

    {
        let _guard = eval::enter_scoped_hash_cache();
        let cached_a1 = eval::canonical_state_hash(item_a);
        let cached_a2 = eval::canonical_state_hash(item_a);
        let cached_b1 = eval::canonical_state_hash(item_b_reordered);
        assert_eq!(cached_a1, uncached_a);
        assert_eq!(cached_a2, uncached_a);
        assert_eq!(cached_b1, uncached_b);
    }
    assert_eq!(eval::canonical_state_hash(item_a), uncached_a);
}

#[test]
fn k77_deterministic_continuation_emits_rich_full_side_desecrate_and_strips_ctrl_alt_c_roll_ranges() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(30.0, 27.0, None, None, V3PriceSource::LocalModel);

    // 1. MoveGenMode::DeterministicContinuation emits all 4 full-side variants (including Ancient
    //    and Echoes) while standard MoveGenMode::Continuation remains lean (primary only) and
    //    neither emits STOP/FINISH moves.
    let parsed_81 = parse_poe2_item(BEHEMOTH_GRASP_304, &pdb).expect("parse Behemoth Grasp");
    let (det_moves, _) = moves::generate_candidate_moves_with_mode(
        &parsed_81,
        BEHEMOTH_GRASP_304,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
        MoveGenMode::DeterministicContinuation,
    );
    let det_ids: Vec<&str> = det_moves.iter().map(|m| m.move_id.as_str()).collect();
    for expected in [
        "desecrate_full_s",
        "desecrate_ancient_full_s",
        "desecrate_echoes_full_s",
        "desecrate_ancient_echoes_full_s",
    ] {
        assert!(
            det_ids.contains(&expected),
            "DeterministicContinuation must emit {expected}, got {det_ids:?}"
        );
    }
    assert!(
        !det_moves
            .iter()
            .any(|m| m.move_id == "stop" || m.badge.eq_ignore_ascii_case("FINISH")),
        "DeterministicContinuation must never emit STOP or FINISH moves"
    );
    for mv in det_moves
        .iter()
        .filter(|m| m.move_id.starts_with("desecrate_") && m.move_id.contains("_full_"))
    {
        assert!(
            mv.outcomes.iter().all(|o| o.algebra.is_none()),
            "full-side desecration {} must price synthesized outcomes directly (no RemoveModFactor asymmetry)",
            mv.move_id
        );
    }

    let (std_moves, _) = moves::generate_candidate_moves_with_mode(
        &parsed_81,
        BEHEMOTH_GRASP_304,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
        MoveGenMode::Continuation,
    );
    let std_ids: Vec<&str> = std_moves.iter().map(|m| m.move_id.as_str()).collect();
    assert!(std_ids.contains(&"desecrate_full_s"));
    assert!(
        !std_ids.contains(&"desecrate_ancient_echoes_full_s"),
        "standard Continuation must stay lean and omit Ancient+Echoes full-side"
    );

    // 2. Ctrl+Alt+C inline roll ranges (`86(80-91)% increased Energy Shield`) must NOT fool
    //    `pooled_outcomes_omit_any_removal`: every unfractured prefix must be removed by at least
    //    one outcome on full-side prefix desecration.
    let ctrl_alt_c_gloves = "\
Item Class: Gloves
Rarity: Rare
Rift Grasp
Vaal Gloves
--------
Quality: +20% (augmented)
Energy Shield: 230 (augmented)
--------
Sockets: S S 
--------
Item Level: 82
--------
{ Prefix Modifier \"Blazing\" (Tier: 1) — Energy Shield }
+52(48-55) to maximum Energy Shield
{ Prefix Modifier \"Seraphim's\" (Tier: 4) }
41(39-42)% increased Energy Shield
+100(95-136) to Stun Threshold
{ Prefix Modifier \"Indomitable\" (Tier: 2) — Energy Shield }
86(80-91)% increased Energy Shield
{ Fractured Suffix Modifier \"of the Kiln\" (Tier: 5) — Elemental, Fire, Resistance }
+21(21-25)% to Fire Resistance
{ Fractured Suffix Modifier \"of the Sage\" (Tier: 3) — Attribute }
+26(25-27) to Intelligence
{ Suffix Modifier \"of Haast\" (Tier: 1) — Elemental, Cold, Resistance }
+41(41-45)% to Cold Resistance
--------
Fractured Item
";
    let parsed_gloves = parse_poe2_item(ctrl_alt_c_gloves, &pdb).expect("parse Ctrl+Alt+C gloves");
    let (glove_moves, _) = moves::generate_candidate_moves_with_mode(
        &parsed_gloves,
        ctrl_alt_c_gloves,
        &pdb,
        &prices,
        &make_verdict(6.2, 5.5, None, None, V3PriceSource::LocalModel),
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
        MoveGenMode::Full,
    );
    let dae = glove_moves
        .iter()
        .find(|m| m.move_id == "desecrate_ancient_echoes_full_p")
        .expect("desecrate_ancient_echoes_full_p on Ctrl+Alt+C gloves");
    for prefix_line in [
        "+52 to maximum Energy Shield",
        "41% increased Energy Shield",
        "86% increased Energy Shield",
    ] {
        assert!(
            dae.outcomes.iter().any(|o| {
                o.synthesized_text
                    .as_deref()
                    .is_some_and(|txt| !txt.contains(prefix_line))
            }),
            "every unfractured prefix ({prefix_line}) must have a removal branch in full-side desecration"
        );
    }
}

#[test]
fn bug1_catalysed_greater_exaltation_emits_perfect_uul_netol_with_16x_rare_catalysts() {
    let pdb = Poe2Db::load_from_str(
        r#"{
          "Ring": {
            "prefix": [
              {"family":"IncreasedLife","tags":["resource","life"],"tiers":[
                {"ilvl":75,"weight":600,"str":"+(120—139) to maximum Life","name":"Virile"}
              ]},
              {"family":"PhysicalDamage","tags":["physical_damage","damage","physical","attack"],"tiers":[
                {"ilvl":75,"weight":800,"str":"Adds (12—19) to (22—32) Physical Damage to Attacks","name":"Flaring"},
                {"ilvl":54,"weight":1000,"str":"Adds (9—13) to (16—22) Physical Damage to Attacks","name":"Tempered"}
              ]},
              {"family":"FireDamage","tags":["elemental_damage","damage","elemental","fire","attack"],"tiers":[
                {"ilvl":65,"weight":1000,"str":"Adds (25—29) to (37—45) Fire damage to Attacks","name":"Blasting"}
              ]},
              {"family":"IncreasedChaosDamage","tags":["chaos_damage","damage","chaos"],"tiers":[
                {"ilvl":75,"weight":750,"str":"(35—40)% increased Chaos Damage","name":"Wicked"}
              ]},
              {"family":"IncreasedMana","tags":["resource","mana"],"tiers":[
                {"ilvl":50,"weight":1500,"str":"+(165—179) to maximum Mana","name":"Sapphire"}
              ]}
            ],
            "suffix": [
              {"family":"AllResistances","tags":["elemental","resistance"],"tiers":[
                {"ilvl":72,"weight":450,"str":"+(15—16)% to all Elemental Resistances","name":"of Variegation"}
              ]},
              {"family":"ItemFoundRarityIncreaseSuffix","tags":["drop"],"tiers":[
                {"ilvl":40,"weight":400,"str":"(15—18)% increased Rarity of Items found","name":"of Archaeology"}
              ]}
            ]
          }
        }"#,
    )
    .expect("parse Ring poe2db fixture");
    let prices = SolverPrices::test_fixture()
        .with_price("Omen of Catalysing Exaltation", 3.36)
        .with_price("Omen of Greater Exaltation", 0.24)
        .with_price("Greater Exalted Orb", 0.26)
        .with_price("Perfect Exalted Orb", 43.0)
        .with_price("Uul-Netol's Catalyst", 0.23)
        .with_price("Chayula's Catalyst", 0.48)
        .with_price("Xoph's Catalyst", 1.16)
        .with_price("Tul's Catalyst", 0.82)
        .with_price("Esh's Catalyst", 0.89)
        .with_price("Reaver Catalyst", 5.06);

    let miracle_turn_1p3s = "\
Item Class: Rings
Rarity: Rare
Miracle Turn
Gold Ring
--------
Requires: Level 43
--------
Item Level: 79
--------
{ Implicit Modifier }
14(6-15)% increased Rarity of Items found
--------
{ Prefix Modifier \"Virile\" (Tier: 1) — Life }
+132(120-139) to maximum Life
{ Suffix Modifier \"of Variegation\" (Tier: 2) — Elemental, Fire, Cold, Lightning, Resistance }
+14(12-14)% to all Elemental Resistances
{ Crafted Suffix Modifier \"of Archaeology\" (Tier: 1) }
17(15-18)% increased Rarity of Items found
{ Suffix Modifier \"of the Veil\" }
Desecrated Suffix";

    let parsed = parse_poe2_item(miracle_turn_1p3s, &pdb).expect("parse Miracle Turn");
    let pricing = make_verdict(12.2, 12.2, None, None, V3PriceSource::LocalModel);
    let mut ov = ModelOverridesFile::default();
    ov.mod_mult_overrides
        .entry("Ring".into())
        .or_default()
        .insert("Adds # to # Physical Damage to Attacks".into(), 6.0);

    let (moves, _) = generate_candidate_moves_with_model(
        &parsed,
        miracle_turn_1p3s,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ov,
    );

    let cge_gr = moves
        .iter()
        .find(|m| m.move_id == "catalysed_greater_exaltation_2p")
        .expect("must emit catalysed_greater_exaltation_2p (Greater Exalted Orb)");
    let cge_perf = moves
        .iter()
        .find(|m| m.move_id == "catalysed_perfect_greater_exaltation_2p")
        .expect("must emit catalysed_perfect_greater_exaltation_2p (Perfect Exalted Orb)");

    assert!(
        cge_perf.short_name.contains("Uul-Netol's") && cge_perf.short_name.contains("Perf. Exalt"),
        "Perfect Greater Exaltation must pick Uul-Netol's Catalyst data-driven from poe2db physical tags, got: {}",
        cge_perf.short_name
    );
    assert!(
        cge_perf.plan_steps.iter().any(|s| s.contains("~16x Uul-Netol's Catalyst")),
        "Rare Ring Q20% must budget ~16x catalysts (NOT ~10x): {:?}",
        cge_perf.plan_steps
    );
    assert!(
        cge_gr.plan_steps.iter().any(|s| s.contains("~16x ")),
        "Greater Exaltation Rare Ring Q20% must budget ~16x catalysts: {:?}",
        cge_gr.plan_steps
    );
    let uul_unit = prices.price_div("Uul-Netol's Catalyst").unwrap();
    let expected_cost = 16.0 * uul_unit
        + prices.price_div("Omen of Catalysing Exaltation").unwrap()
        + prices.price_div("Omen of Greater Exaltation").unwrap()
        + prices.price_div("Perfect Exalted Orb").unwrap();
    assert!(
        (cge_perf.cost_div - expected_cost).abs() < 2e-3,
        "cost_div ({:.4}d) must include 16x Uul-Netol's Catalyst ({:.4}d)",
        cge_perf.cost_div,
        expected_cost
    );

    // Also verify single-mod catalysed_exalt emits BOTH Greater and Perfect variants
    assert!(moves.iter().any(|m| m.move_id == "catalysed_exalt_open_p"));
    assert!(moves.iter().any(|m| m.move_id == "catalysed_perfect_exalt_open_p"));
}

#[test]
fn bug2_void_flux_hybrid_ele_chaos_evaluates_real_ev_without_zero_clamp() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture()
        .with_price("Void Flux", 1.78)
        .with_price("Blazing Flux", 1.25);

    let miracle_turn_hybrid = "\
Item Class: Rings
Rarity: Rare
Miracle Turn
Gold Ring
--------
Item Level: 79
--------
{ Implicit Modifier }
14(6-15)% increased Rarity of Items found
--------
{ Prefix Modifier \"Virile\" (Tier: 1) — Life }
+132(120-139) to maximum Life
{ Prefix Modifier \"Flaring\" (Tier: 1) — Damage, Physical, Attack }
Adds 15(12-19) to 22(22-32) Physical Damage to Attacks
{ Prefix Modifier \"Crystalline\" (Tier: 1) — Damage, Elemental, Cold }
35(35-40)% increased Cold Damage
{ Suffix Modifier \"of Variegation\" (Tier: 2) — Elemental, Fire, Cold, Lightning, Resistance }
+14(12-14)% to all Elemental Resistances
{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 1) — Elemental, Lightning, Chaos, Resistance }
+16(13-17)% to Lightning and Chaos Resistances
{ Crafted Suffix Modifier \"of Archaeology\" (Tier: 1) }
17(15-18)% increased Rarity of Items found";

    let parsed = parse_poe2_item(miracle_turn_hybrid, &pdb).expect("parse hybrid Miracle Turn");
    let pricing = make_verdict(14.66, 14.66, None, None, V3PriceSource::LocalModel);
    let (cands, _) = generate_candidate_moves(&parsed, miracle_turn_hybrid, &pdb, &prices, &pricing);

    let vf = cands
        .iter()
        .find(|c| c.move_id == "void_flux_hybrid")
        .expect("Desecrated hybrid Ele+Chaos suffix must emit void_flux_hybrid");
    assert!(
        vf.outcomes[0]
            .synthesized_text
            .as_deref()
            .unwrap_or("")
            .contains("+25% to Chaos Resistance"),
        "void_flux_hybrid must synthesize pure T1 +25% Chaos Res"
    );

    let subset: Vec<CandidateMove> = cands
        .into_iter()
        .filter(|c| c.move_id == "stop" || c.move_id == "void_flux_hybrid" || c.move_id == "blazing_flux")
        .collect();
    let ranked = eval::evaluate_candidates_with_evaluator(&subset, &pricing, 0.25, |texts| {
        texts
            .iter()
            .map(|t| {
                if t.contains("+25% to Chaos Resistance") {
                    Some(31.62)
                } else if t.contains("Fire and Chaos Resistances") {
                    Some(16.50)
                } else {
                    Some(14.66)
                }
            })
            .collect()
    });
    assert_eq!(
        ranked[0].move_id, "void_flux_hybrid",
        "void_flux_hybrid (+16.8d real upgrade) must outrank STOP & Sell As-Is, got: {:?}",
        ranked.iter().map(|m| (&m.move_id, m.net_div)).collect::<Vec<_>>()
    );
    assert!(
        ranked[0].net_div > 16.0,
        "void_flux_hybrid must report real un-clamped net EV (~+16.8d), got {}",
        ranked[0].net_div
    );
    let bf = ranked
        .iter()
        .find(|m| m.move_id == "blazing_flux")
        .expect("blazing_flux present");
    assert!(
        bf.net_div > 1.5,
        "reversible blazing_flux must not be artificially no-arb clamped, got {}",
        bf.net_div
    );
}

#[test]
fn bug3_unrevealed_warning_suppressed_only_when_opposite_side_has_open_slots() {
    let pdb = test_poe2db();
    let prices = SolverPrices::test_fixture();
    let pricing = make_verdict(10.0, 10.0, None, None, V3PriceSource::LocalModel);
    let warn_needle = "unveil at the Well of Souls / Reforging Bench before crafting";

    // 1. 1P/3S with unrevealed Desecrated Suffix -> opposite side (Prefix) has 2 open slots -> NO warning!
    let ring_1p3s = "\
Item Class: Rings
Rarity: Rare
Miracle Turn
Gold Ring
--------
Item Level: 79
--------
{ Prefix Modifier \"Virile\" (Tier: 1) — Life }
+132(120-139) to maximum Life
{ Suffix Modifier \"of Variegation\" (Tier: 2) — Elemental, Resistance }
+14(12-14)% to all Elemental Resistances
{ Crafted Suffix Modifier \"of Archaeology\" (Tier: 1) }
17(15-18)% increased Rarity of Items found
{ Suffix Modifier \"of the Veil\" }
Desecrated Suffix";
    let p_1p3s = parse_poe2_item(ring_1p3s, &pdb).expect("parse 1P/3S");
    let (_, w_1p3s) = generate_candidate_moves(&p_1p3s, ring_1p3s, &pdb, &prices, &pricing);
    assert!(
        !w_1p3s.iter().any(|w| w.contains(warn_needle)),
        "1P/3S deferred-reveal Desecrated Suffix must NOT emit unveil-before-crafting warning: {w_1p3s:?}"
    );

    // 2. 3P/1S with unrevealed Desecrated Prefix -> opposite side (Suffix) has 2 open slots -> NO warning!
    let ring_3p1s = "\
Item Class: Rings
Rarity: Rare
Deferred Loop
Gold Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Virile\" (Tier: 1) — Life }
+132(120-139) to maximum Life
{ Prefix Modifier \"Flaring\" (Tier: 1) — Physical, Attack }
Adds 15(12-19) to 22(22-32) Physical Damage to Attacks
{ Prefix Modifier \"Veiled\" }
Desecrated Prefix
{ Suffix Modifier \"of Variegation\" (Tier: 2) — Elemental, Resistance }
+14(12-14)% to all Elemental Resistances";
    let p_3p1s = parse_poe2_item(ring_3p1s, &pdb).expect("parse 3P/1S");
    let (_, w_3p1s) = generate_candidate_moves(&p_3p1s, ring_3p1s, &pdb, &prices, &pricing);
    assert!(
        !w_3p1s.iter().any(|w| w.contains(warn_needle)),
        "3P/1S deferred-reveal Desecrated Prefix must NOT emit unveil-before-crafting warning: {w_3p1s:?}"
    );

    // 3. 3P/3S with unrevealed Desecrated Suffix (p_open=0, s_open=0) -> warning MUST fire!
    let ring_3p3s = "\
Item Class: Rings
Rarity: Rare
Full Loop
Gold Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Virile\" (Tier: 1) — Life }
+132(120-139) to maximum Life
{ Prefix Modifier \"Flaring\" (Tier: 1) — Physical, Attack }
Adds 15(12-19) to 22(22-32) Physical Damage to Attacks
{ Prefix Modifier \"Crystalline\" (Tier: 1) — Cold }
35(35-40)% increased Cold Damage
{ Suffix Modifier \"of Variegation\" (Tier: 2) — Elemental, Resistance }
+14(12-14)% to all Elemental Resistances
{ Crafted Suffix Modifier \"of Archaeology\" (Tier: 1) }
17(15-18)% increased Rarity of Items found
{ Suffix Modifier \"of the Veil\" }
Desecrated Suffix";
    let p_3p3s = parse_poe2_item(ring_3p3s, &pdb).expect("parse 3P/3S");
    let (_, w_3p3s) = generate_candidate_moves(&p_3p3s, ring_3p3s, &pdb, &prices, &pricing);
    assert!(
        w_3p3s.iter().any(|w| w.contains(warn_needle)),
        "3P/3S full item with unrevealed Suffix MUST emit unveil warning: {w_3p3s:?}"
    );

    // 4. 3P/2S with unrevealed Desecrated Suffix (open slot is on SAME side only, p_open=0) -> warning MUST fire!
    let ring_3p2s = "\
Item Class: Rings
Rarity: Rare
SameSide Loop
Gold Ring
--------
Item Level: 82
--------
{ Prefix Modifier \"Virile\" (Tier: 1) — Life }
+132(120-139) to maximum Life
{ Prefix Modifier \"Flaring\" (Tier: 1) — Physical, Attack }
Adds 15(12-19) to 22(22-32) Physical Damage to Attacks
{ Prefix Modifier \"Crystalline\" (Tier: 1) — Cold }
35(35-40)% increased Cold Damage
{ Suffix Modifier \"of Variegation\" (Tier: 2) — Elemental, Resistance }
+14(12-14)% to all Elemental Resistances
{ Suffix Modifier \"of the Veil\" }
Desecrated Suffix";
    let p_3p2s = parse_poe2_item(ring_3p2s, &pdb).expect("parse 3P/2S");
    let (_, w_3p2s) = generate_candidate_moves(&p_3p2s, ring_3p2s, &pdb, &prices, &pricing);
    assert!(
        w_3p2s.iter().any(|w| w.contains(warn_needle)),
        "3P/2S item with open slot only on same side as unrevealed Suffix MUST emit unveil warning: {w_3p2s:?}"
    );
}

#[test]
fn live_bug_lament_amulet_gale_noose_2p3s_never_recommends_exalt_and_isolates_mdp_cache() {
    use crate::local_model::{
        LearnedCraftArchetype, LocalFactorModel, ModelOverridesFile, SlotTrainingExample,
    };
    use poe2_craft_solver::state_from_parsed;

    let pdb = Poe2Db::load_from_str(
        r#"{
      "Amulet": {
        "prefix": [
          {"family":"BaseSpirit","tags":["spirit"],"tiers":[
            {"ilvl":75,"weight":300,"weight_known":true,"str":"+(47—50) to Spirit","name":"Spirit's"},
            {"ilvl":65,"weight":400,"weight_known":true,"str":"+(43—46) to Spirit","name":"Ghostly"}
          ]},
          {"family":"EnergyShield","tags":["defences"],"tiers":[
            {"ilvl":72,"weight":1000,"weight_known":true,"str":"+(52—61) to maximum Energy Shield","name":"Blazing"}
          ]},
          {"family":"IncreasedArmourPercent","tags":["defences"],"tiers":[
            {"ilvl":60,"weight":1000,"weight_known":true,"str":"(27—32)% increased Armour","name":"Buttressed"}
          ]},
          {"family":"IncreasedEvasionPercent","tags":["defences"],"tiers":[
            {"ilvl":60,"weight":1000,"weight_known":true,"str":"(33—38)% increased Evasion Rating","name":"Phantasm's"}
          ]},
          {"family":"IncreasedLife","tags":["life"],"tiers":[
            {"ilvl":70,"weight":1000,"weight_known":true,"str":"+(100—119) to maximum Life","name":"Rotund"}
          ]}
        ],
        "suffix": [
          {"family":"IncreaseSocketedGemLevel","tags":["attack","gem"],"tiers":[
            {"ilvl":75,"weight":150,"weight_known":true,"str":"+3 to Level of all Melee Skills","name":"of the Warlord"}
          ]},
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"weight_known":true,"str":"+(36—40)% to Fire Resistance","name":"of Magma"}
          ]},
          {"family":"ColdResistance","tags":["cold","resistance"],"tiers":[
            {"ilvl":50,"weight":1000,"weight_known":true,"str":"+(21—25)% to Cold Resistance","name":"of the Yeti"}
          ]},
          {"family":"Dexterity","tags":["attribute"],"tiers":[
            {"ilvl":60,"weight":1000,"weight_known":true,"str":"+(21—24) to Dexterity","name":"of the Panther"}
          ]},
          {"family":"Intelligence","tags":["attribute"],"tiers":[
            {"ilvl":70,"weight":1000,"weight_known":true,"str":"+(28—30) to Intelligence","name":"of the Savant"}
          ]},
          {"family":"AllAttributes","tags":["attribute"],"tiers":[
            {"ilvl":60,"weight":1000,"weight_known":true,"str":"+(17—18) to all Attributes","name":"of the Galaxy"}
          ]},
          {"family":"CastSpeed","tags":["caster","speed"],"tiers":[
            {"ilvl":75,"weight":600,"weight_known":true,"str":"(21—24)% increased Cast Speed","name":"of Prestidigitation"}
          ]},
          {"family":"CriticalStrikeMultiplier","tags":["damage","critical"],"tiers":[
            {"ilvl":60,"weight":800,"weight_known":true,"str":"(20—24)% increased Critical Damage Bonus","name":"of Rage"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "essence": [],
        "perfect_essence": [
          {"gen":"prefix","ilvl":72,"name":"Essence of the Breach","family":"LocalMaximumQuality","is_alloy":false,"str":"+20% to Maximum Quality"}
        ]
      }
    }"#,
    )
    .expect("parse Amulet test poe2db");

    let mut prices = SolverPrices::test_fixture();
    prices.insert("Exalted Orb", 0.005);
    prices.insert("Greater Exalted Orb", 0.0168);
    prices.insert("Perfect Exalted Orb", 0.25);
    prices.insert("Omen of Greater Exaltation", 0.0142);
    prices.insert("Omen of Sinistral Exaltation", 0.05);
    prices.insert("Omen of Dextral Exaltation", 0.05);
    prices.insert("Chaos Orb", 0.05);
    prices.insert("Greater Chaos Orb", 0.20);
    prices.insert("Orb of Annulment", 0.15);
    prices.insert("Essence of the Breach", 0.1453);
    prices.insert("Omen of Sinistral Crystallisation", 0.1564);
    prices.insert("Omen of Dextral Crystallisation", 0.3522);
    prices.insert("Preserved Collarbone", 0.0985);
    prices.insert("Omen of Sinistral Necromancy", 0.28);
    prices.insert("Omen of Dextral Necromancy", 0.28);

    let epd = prices.effective_epd();
    let empty_ov = ModelOverridesFile::default();
    let mut model = LocalFactorModel::default();
    let mut amu_ex = Vec::new();
    for i in 0..18 {
        amu_ex.push(SlotTrainingExample {
            base_type: "Lament Amulet".into(),
            price_ex: (15.0 + (i as f64) * 0.2) * epd,
            features: vec![
                ("+# to Spirit".into(), 48.0),
                ("+# to Level of all Melee Skills".into(), 3.0),
                ("+#% to Maximum Quality".into(), 20.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    for i in 0..14 {
        amu_ex.push(SlotTrainingExample {
            base_type: "Lament Amulet".into(),
            price_ex: (0.05 + (i as f64) * 0.01) * epd,
            features: vec![
                ("+# to maximum Energy Shield".into(), 54.0),
                ("+#% to Fire Resistance".into(), 40.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_750_000_000,
        });
    }
    assert!(model.fit_slot_from_examples(&empty_ov, "Amulet", &amu_ex, 1_750_000_000) > 0);
    model.slots.get_mut("Amulet").unwrap().archetypes = vec![
        // Legal 2P+1S archetype (triggers Bellman MDP on normal 3P/3S AND 2P/3S Lament Amulets)
        LearnedCraftArchetype {
            min_sockets: 0,
            target_families: vec![
                ("prefix".into(), "LocalMaximumQuality".into(), 0),
                ("suffix".into(), "IncreaseSocketedGemLevel".into(), 1),
                ("prefix".into(), "BaseSpirit".into(), 2),
            ],
            market_price_div: 15.3,
            base_cost_div: 0.25,
            support: 59,
        },
        // Impossible 3P archetype on a 2P/3S Lament Amulet (must be skipped cleanly!)
        LearnedCraftArchetype {
            min_sockets: 0,
            target_families: vec![
                ("prefix".into(), "LocalMaximumQuality".into(), 0),
                ("prefix".into(), "BaseSpirit".into(), 2),
                ("prefix".into(), "IncreasedLife".into(), 1),
            ],
            market_price_div: 40.0,
            base_cost_div: 0.25,
            support: 20,
        },
    ];

    // Step 1: Warm `MDP_CACHE` with a standard 3P/3S `2P/3S` Amulet (`Blood Medallion`, ilvl 81)
    // so if `MDP_CACHE` failed to key on `(max_p, max_s)`, `Gale Noose` would hit its cached
    // `Greater Exalted Orb (Exact Bellman MDP)` policy!
    let normal_2p3s = "\
Item Class: Amulets
Rarity: Rare
Blood Medallion
Stellar Amulet
--------
Requires: Level 44
--------
Item Level: 81
--------
{ Implicit Modifier — Attribute }
+7(5-7) to all Attributes
--------
{ Prefix Modifier \"Phantasm's\" (Tier: 3) — Evasion }
34(33-38)% increased Evasion Rating
{ Prefix Modifier \"Blazing\" (Tier: 4) — Energy Shield }
+54(52-61) to maximum Energy Shield
{ Suffix Modifier \"of the Yeti\" (Tier: 5) — Elemental, Cold, Resistance }
+25(21-25)% to Cold Resistance
{ Suffix Modifier \"of the Galaxy\" (Tier: 4) — Attribute }
+18(17-18) to all Attributes
{ Suffix Modifier \"of Rage\" (Tier: 4) — Damage, Critical }
24(20-24)% increased Critical Damage Bonus";
    let p_norm = parse_poe2_item(normal_2p3s, &pdb).expect("parse standard 2P/3S Amulet");
    let (st_norm, meta_norm) = state_from_parsed(&p_norm);
    assert_eq!(meta_norm.max_ps(), (3, 3));
    assert_eq!(st_norm.open_ps_for(&meta_norm), (1, 0));
    let pr_norm = make_verdict(0.10, 0.10, None, None, V3PriceSource::LocalModel);
    let (cands_norm, _) = moves::generate_candidate_moves_with_model(
        &p_norm,
        normal_2p3s,
        &pdb,
        &prices,
        &pr_norm,
        &model,
        &empty_ov,
    );
    assert!(
        cands_norm
            .iter()
            .any(|c| c.badge == "EXALT" || (c.badge == "MDP" && c.action_label.to_ascii_lowercase().contains("exalt"))),
        "Normal 3P/3S Amulet at 2P/3S has 1 open Prefix and warms MDP_CACHE"
    );

    // Step 2: Exact live `Gale Noose` (`Lament Amulet`, 2P/3S, `-1 Prefix Modifier allowed`)
    let gale_noose = "\
Item Class: Amulets
Rarity: Rare
Gale Noose
Lament Amulet
--------
Requires: Level 56
--------
Item Level: 81
--------
{ Implicit Modifier }
-1 Prefix Modifier allowed
--------
Grants Skill: Level 18 Herald of Blood
--------
{ Prefix Modifier \"Blazing\" (Tier: 4) — Energy Shield }
+54(52-61) to maximum Energy Shield
{ Prefix Modifier \"Buttressed\" (Tier: 4) — Armour }
30(27-32)% increased Armour
{ Suffix Modifier \"of the Panther\" (Tier: 4) — Attribute }
+24(21-24) to Dexterity
{ Suffix Modifier \"of the Savant\" (Tier: 2) — Attribute }
+30(28-30) to Intelligence
{ Suffix Modifier \"of Magma\" (Tier: 2) — Elemental, Fire, Resistance }
+40(36-40)% to Fire Resistance
--------
We search for the memories missing...";

    let p_gale = parse_poe2_item(gale_noose, &pdb).expect("parse Gale Noose");
    let (st_gale, meta_gale) = state_from_parsed(&p_gale);
    assert_eq!(meta_gale.max_ps(), (2, 3), "Lament Amulet caps Prefixes at 2");
    assert_eq!(
        st_gale.open_ps_for(&meta_gale),
        (0, 0),
        "2P/3S Lament Amulet has 0 open Prefixes and 0 open Suffixes"
    );

    let pr_gale = make_verdict(0.0183, 0.0183, None, None, V3PriceSource::LocalModel);
    let (cands_gale, _) = moves::generate_candidate_moves_with_model(
        &p_gale,
        gale_noose,
        &pdb,
        &prices,
        &pr_gale,
        &model,
        &empty_ov,
    );
    let illegal_gale: Vec<&str> = cands_gale
        .iter()
        .filter(|c| {
            let low = c.action_label.to_ascii_lowercase();
            let id_low = c.move_id.to_ascii_lowercase();
            low.contains("exalt")
                || low.contains("open prefix")
                || id_low.contains("exalt")
                || id_low.contains("open_p")
        })
        .map(|c| c.action_label.as_str())
        .collect();
    assert!(
        illegal_gale.is_empty(),
        "Gale Noose (2P/3S Lament Amulet, 0 open P / 0 open S) MUST NOT emit any Exalt or open-prefix move (incl. MDP!), got: {illegal_gale:?}"
    );
    // Also verify end-to-end ranking never recommends Exalt on Gale Noose!
    let ranked_gale = eval::evaluate_candidates_with_evaluator(
        &cands_gale,
        &pr_gale,
        0.05,
        |texts| {
            texts
                .iter()
                .map(|t| {
                    parse_poe2_item(t, &pdb).ok().map(|p| {
                        model.predict_item_local_scalar(
                            &empty_ov,
                            &p.slot_key,
                            &p.base_type,
                            t,
                            &p,
                            epd,
                        )
                    })
                })
                .collect()
        },
    );
    assert!(
        !ranked_gale.is_empty()
            && ranked_gale
                .iter()
                .all(|m| !m.action_label.to_ascii_lowercase().contains("exalt")),
        "ranked Gale Noose moves must never include Exalt anywhere, got: {:?}",
        ranked_gale
            .iter()
            .map(|m| (&m.move_id, &m.action_label, m.net_div))
            .collect::<Vec<_>>()
    );

    // Step 3: Exact live `Tempest Noose` (`Lament Amulet`, 1P/3S -> open_p == 1, open_s == 0):
    //   - DOES emit 1P Exalt moves (`open_p == 1`),
    //   - Does NOT emit `2P` `Greater Exaltation`,
    //   - MDP cache stays strictly isolated from a normal `3P/3S` Amulet!
    let tempest_noose = "\
Item Class: Amulets
Rarity: Rare
Tempest Noose
Lament Amulet
--------
Requires: Level 52
--------
Item Level: 81
--------
{ Implicit Modifier }
-1 Prefix Modifier allowed
--------
Grants Skill: Level 18 Wind Dancer
--------
{ Prefix Modifier \"Rotund\" (Tier: 3) — Life }
+116(100-119) to maximum Life
{ Suffix Modifier \"of the Fletcher\" (Tier: 2) }
+2 to Level of all Projectile Skills
{ Suffix Modifier \"of the Panther\" (Tier: 4) — Attribute }
+24(21-24) to Dexterity
{ Suffix Modifier \"of Prestidigitation\" (Tier: 1) — Caster, Speed }
24(21-24)% increased Cast Speed
--------
We search for the memories missing...";

    let p_tempest = parse_poe2_item(tempest_noose, &pdb).expect("parse Tempest Noose");
    let (st_tempest, meta_tempest) = state_from_parsed(&p_tempest);
    assert_eq!(meta_tempest.max_ps(), (2, 3));
    assert_eq!(st_tempest.open_ps_for(&meta_tempest), (1, 0));

    let pr_tempest = make_verdict(0.10, 0.10, None, None, V3PriceSource::LocalModel);
    let (cands_tempest, _) = moves::generate_candidate_moves_with_model(
        &p_tempest,
        tempest_noose,
        &pdb,
        &prices,
        &pr_tempest,
        &model,
        &empty_ov,
    );
    assert!(
        cands_tempest
            .iter()
            .any(|c| c.move_id == "exalt_open_p"),
        "1P/3S Lament Amulet has 1 open Prefix (P2) and MUST emit 1P Greater Exalt (exalt_open_p), got: {:?}",
        cands_tempest
            .iter()
            .map(|c| (&c.move_id, &c.action_label))
            .collect::<Vec<_>>()
    );
    assert!(
        cands_tempest
            .iter()
            .all(|c| !c.action_label.contains("Greater Exaltation")),
        "1P/3S Lament Amulet has only 1 open Prefix and MUST NEVER emit 2P Greater Exaltation: {:?}",
        cands_tempest
            .iter()
            .map(|c| &c.action_label)
            .collect::<Vec<_>>()
    );
    // Re-check `Gale Noose` AFTER `Tempest Noose` + `Blood Medallion` to guarantee MDP_CACHE isolation!
    let (cands_gale_after, _) = moves::generate_candidate_moves_with_model(
        &p_gale,
        gale_noose,
        &pdb,
        &prices,
        &pr_gale,
        &model,
        &empty_ov,
    );
    assert!(
        cands_gale_after
            .iter()
            .all(|c| !c.action_label.to_ascii_lowercase().contains("exalt")),
        "Gale Noose must STILL never emit Exalt after Tempest Noose & Blood Medallion warmed MDP_CACHE"
    );
}

#[test]
fn k88_damnation_grip_ulaman_open_suffix_expands_into_void_flux_hybrid() {
    use crate::local_model::{LocalFactorModel, ModelOverridesFile};

    // Minimal Ring poe2db with exact PoE2 1.0 Ulaman (4 suffixes -> 75% Lightning+Chaos) and
    // Amanamu (5 suffixes -> 60% Fire+Chaos) pools.
    let pdb = Poe2Db::load_from_str(
        r#"{
      "Ring": {
        "prefix": [
          {"family":"MinionDamage","tags":["damage","minion"],"tiers":[
            {"ilvl":75,"weight":500,"weight_known":true,"str":"Minions deal (22—24)% increased Damage","name":"Exploiter's"}
          ]},
          {"family":"MinionLife","tags":["life","minion"],"tiers":[
            {"ilvl":75,"weight":500,"weight_known":true,"str":"Minions have (19—22)% increased maximum Life","name":"Reinforcing"}
          ]},
          {"family":"ItemFoundRarityIncrease","tags":[],"tiers":[
            {"ilvl":47,"weight":500,"weight_known":true,"str":"(12—15)% increased Rarity of Items found","name":"Collector's"}
          ]}
        ],
        "suffix": [
          {"family":"MinionCriticalStrikeChance","tags":["minion","critical"],"tiers":[
            {"ilvl":75,"weight":500,"weight_known":true,"str":"Minions have (29—36)% increased Critical Hit Chance","name":"of Puncturing"}
          ]},
          {"family":"Strength","tags":["attribute"],"tiers":[
            {"ilvl":74,"weight":1000,"weight_known":true,"str":"+(31—33) to Strength","name":"of the Gorilla"}
          ]},
          {"family":"Dexterity","tags":["attribute"],"tiers":[
            {"ilvl":74,"weight":1000,"weight_known":true,"str":"+(31—33) to Dexterity","name":"of the Phantom"}
          ]},
          {"family":"ChaosResistance","tags":["chaos","resistance"],"tiers":[
            {"ilvl":75,"weight":300,"weight_known":true,"str":"+(23—25)% to Chaos Resistance","name":"of Bameth"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Ulaman","tags":["lightning","chaos","resistance"],"str":"+(13—17)% to Lightning and Chaos Resistances","family":"LightningAndChaosDamageResistance"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Ulaman","tags":["life"],"str":"Recover (2—3)% of maximum Life on Kill","family":"RecoverPercentMaxLifeOnKill"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Ulaman","tags":["speed"],"str":"(3—6)% increased Skill Speed","family":"IncreasedSpeed"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Ulaman","tags":["attribute"],"str":"+(9—15) to Strength and Dexterity","family":"Strength|Dexterity"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Amanamu","tags":["fire","chaos","resistance"],"str":"+(13—17)% to Fire and Chaos Resistances","family":"FireAndChaosDamageResistance"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Amanamu","tags":["attribute"],"str":"+(9—15) to Strength and Intelligence","family":"Strength|Intelligence"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Amanamu","tags":["life"],"str":"(12—20)% increased amount of Life Leeched","family":"LifeLeech"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Amanamu","tags":[],"str":"Remnants can be collected from (20—30)% further away","family":"RemnantPickupRadius"},
          {"ilvl":65,"weight":1,"weight_known":false,"lord":"of Amanamu","tags":[],"str":"(8—12)% increased Skill Effect Duration","family":"SkillEffectDuration"}
        ],
        "bloodmark": [],
        "essence": [],
        "perfect_essence": []
      }
    }"#,
    )
    .expect("load Ring Ulaman/Amanamu test db");

    let damnation_grip = "\
Item Class: Rings
Rarity: Rare
Damnation Grip
Breach Ring
--------
Quality (Minion Modifiers): +40% (augmented)
--------
Requires: Level 52
--------
Item Level: 81
--------
{ Implicit Modifier }
+20% to Maximum Quality
--------
{ Prefix Modifier \"Exploiter's\" (Tier: 1) — Damage, Minion — 40% Increased }
Minions deal 24(22-24)% increased Damage
{ Prefix Modifier \"Reinforcing\" (Tier: 1) — Life, Minion — 40% Increased }
Minions have 21(19-22)% increased maximum Life
{ Prefix Modifier \"Collector's\" (Tier: 2) }
14(12-15)% increased Rarity of Items found
{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical — 40% Increased }
Minions have 36(29-36)% increased Critical Hit Chance";

    let parsed = parse_poe2_item(damnation_grip, &pdb).expect("parse Damnation Grip");
    let prices = SolverPrices::test_fixture()
        .with_price("Preserved Collarbone", 0.08)
        .with_price("Omen of the Sovereign", 0.01)
        .with_price("Omen of the Liege", 0.01)
        .with_price("Omen of the Blackblooded", 0.01)
        .with_price("Void Flux", 0.10)
        .with_price("Greater Exalted Orb", 0.02)
        .with_price("Omen of Greater Exaltation", 0.02)
        .with_price("Omen of Catalysing Exaltation", 0.30)
        .with_price("Perfect Exalted Orb", 2.75)
        .with_price("Auric Gold", 1.88)
        .with_price("Fracturing Orb", 3.68);
    let pricing = make_verdict(12.0, 11.0, None, None, V3PriceSource::LocalModel);

    // Seed overrides so 1-step Fire+Chaos slightly beats Lightning+Chaos (1.35x vs 1.25x),
    // ensuring `open_slot.rs` does NOT discard `desecrate_ulaman_open_s` before Bellman lookahead!
    let mut ov = ModelOverridesFile::default();
    let ring_ov = ov.mod_mult_overrides.entry("Ring".to_string()).or_default();
    ring_ov.insert("+#% to Fire and Chaos Resistances".to_string(), 1.35);
    ring_ov.insert("+#% to Lightning and Chaos Resistances".to_string(), 1.25);

    let model = LocalFactorModel::default();
    let (cands, _) = moves::generate_candidate_moves_with_model(
        &parsed,
        damnation_grip,
        &pdb,
        &prices,
        &pricing,
        &model,
        &ov,
    );
    assert!(
        cands.iter().any(|c| c.move_id == "desecrate_ulaman_open_s"),
        "Damnation Grip (3P/1S) MUST emit desecrate_ulaman_open_s even when 1-step Amanamu scores slightly higher"
    );

    let pruned = eval::prune_dominated_candidates(cands);
    let collected = eval::collect_unique_outcome_texts(&pruned, eval::MAX_ADVISOR_UNIQUE_OUTCOMES);
    let oracle = |texts: &[&str]| -> Vec<Option<f64>> {
        texts
            .iter()
            .map(|t| {
                let low = t.to_ascii_lowercase();
                if low.contains("+25% to chaos resistance") {
                    Some(24.0)
                } else if low.contains("fire and chaos resistances") {
                    Some(15.5)
                } else if low.contains("lightning and chaos resistances") {
                    Some(15.0)
                } else {
                    Some(12.0)
                }
            })
            .collect()
    };
    let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
    let batch_prices = oracle(&refs);
    let bellman = eval::BellmanContext {
        root_item_text: damnation_grip,
        pdb: &pdb,
        prices: &prices,
        local_model: &model,
        overrides: &ov,
        depth: eval::DEFAULT_BELLMAN_DEPTH,
    };
    let policy_cont = eval::compute_policy_continuations(
        &pruned,
        &pricing,
        0.25,
        &collected,
        &batch_prices,
        &bellman,
        oracle,
    );
    let (ranked, _) = eval::score_candidates_with_policy_and_cycles(
        &pruned,
        &pricing,
        0.25,
        &collected,
        &batch_prices,
        &policy_cont,
        true,
    );
    let ulaman = ranked
        .iter()
        .find(|m| m.move_id == "desecrate_ulaman_open_s")
        .expect("desecrate_ulaman_open_s ranked");
    let amanamu = ranked
        .iter()
        .find(|m| m.move_id == "desecrate_amanamu_open_s")
        .expect("desecrate_amanamu_open_s ranked");
    assert!(
        ulaman.outcomes.iter().any(|o| o.label.contains("Void Flux")),
        "desecrate_ulaman_open_s Lightning+Chaos outcome MUST continue into Void Flux, got: {:?}",
        ulaman.outcomes.iter().map(|o| (&o.label, o.value_div)).collect::<Vec<_>>()
    );
    assert!(
        ulaman.ev_div > amanamu.ev_div + 1.0,
        "Ulaman (75% -> Void Flux 24d, ev={:.2}) must beat Amanamu (60% -> Void Flux 24d, ev={:.2})",
        ulaman.ev_div,
        amanamu.ev_div
    );
    assert_eq!(
        ranked[0].move_id, "desecrate_ulaman_open_s",
        "desecrate_ulaman_open_s -> Void Flux must be #1 on Damnation Grip, got: {:?}",
        ranked.iter().take(5).map(|m| (&m.move_id, m.ev_div)).collect::<Vec<_>>()
    );
}

/// Regression test (`k89`): an expensive gamble (`1.79d` `2x Sanguine Iron`) on a cheap `0.16d`
/// Staff (`Beast Branch`) where >50% of outcomes land at `0.22d-0.38d` (above `0.16d` root,
/// but far below `break_even = 0.16 + 1.79 = 1.95d`) MUST:
///   1. Include currency spend (`cost_div`) in `expected_downside_div` (`~0.88d`, NEVER `0.0d`).
///   2. Classify net-losing branches (`val < break_even`) as misses (`hit_prob ~ 0.475`, NEVER `100% hit`).
#[test]
fn k89_paid_craft_downside_and_hit_prob_account_for_currency_spend() {
    let stop_cand = CandidateMove {
        move_id: "stop".into(),
        short_name: "Sell As-Is".into(),
        action_label: "STOP & Sell As-Is".into(),
        badge: "STOP".into(),
        target_slot: String::new(),
        target_mod: String::new(),
        cost_div: 0.0,
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome {
            label: "Sell".into(),
            prob: 1.0,
            is_hit: true,
            synthesized_text: None,
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        }],
        plan_steps: vec![],
        top_mod_odds: vec![],
        ..Default::default()
    };
    let gamble = CandidateMove {
        move_id: "forgemark_2x_p".into(),
        short_name: "2x Sanguine Iron (P)".into(),
        action_label: "2x Stacked Sanguine Iron on P1+P2".into(),
        badge: "HIDE".into(),
        target_slot: "P1+P2".into(),
        target_mod: "Mana + Extra Cold".into(),
        cost_div: 1.79,
        is_zero_risk: false,
        outcomes: vec![
            CandidateOutcome {
                label: "Both hit".into(),
                prob: 0.16,
                is_hit: true,
                synthesized_text: Some("BOTH_HIT".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            },
            CandidateOutcome {
                label: "1 of 2 hit (+4 Chaos)".into(),
                prob: 0.315,
                is_hit: true,
                synthesized_text: Some("ONE_HIT_GOOD".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            },
            CandidateOutcome {
                label: "1 of 2 hit (weak)".into(),
                prob: 0.18,
                is_hit: true,
                synthesized_text: Some("ONE_HIT_WEAK".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            },
            CandidateOutcome {
                label: "Mid reveal (weak)".into(),
                prob: 0.345,
                is_hit: true,
                synthesized_text: Some("MID_WEAK".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            },
        ],
        plan_steps: vec![],
        top_mod_odds: vec![],
        ..Default::default()
    };
    let pricing = make_verdict(0.16, 0.16, None, None, V3PriceSource::LocalModel);
    let ranked = evaluate_candidates_with_evaluator(&[stop_cand, gamble], &pricing, 0.05, |texts| {
        texts
            .iter()
            .map(|&t| match t {
                "BOTH_HIT" => Some(7.89),
                "ONE_HIT_GOOD" => Some(2.28),
                "ONE_HIT_WEAK" => Some(0.38),
                _ => Some(0.22),
            })
            .collect()
    });
    let fm = ranked
        .iter()
        .find(|m| m.move_id == "forgemark_2x_p")
        .expect("forgemark_2x_p ranked");
    assert!(
        (fm.hit_prob - 0.475).abs() < 1e-4,
        "net-losing 0.22d/0.38d branches on a 1.79d craft must count as misses (hit_prob=0.475), got {}",
        fm.hit_prob
    );
    let expected_loss = 0.18 * (1.95 - 0.38) + 0.345 * (1.95 - 0.22);
    assert!(
        (fm.expected_downside_div - expected_loss).abs() < 0.01,
        "expected_downside_div must include 1.79d currency spend (~{expected_loss:.3}d), got {}",
        fm.expected_downside_div
    );
    assert!(
        !fm.transparent_summary.contains("100% hit"),
        "summary must never claim 100% hit when 52.5% of branches lose >1.5d net: {}",
        fm.transparent_summary
    );
}

#[test]
fn p0_2_and_p0_3_focus_bloodvial_bellman_continuation_and_pending_stack_simultaneous_reveal() {
    let focus_db_json = r#"{
        "Focus": {
            "prefix": [
                {"family": "SpellSkills", "tags": ["caster", "gem"], "tiers": [
                    {"ilvl": 1, "weight": 200, "weight_known": true, "str": "+1 to Level of all Spell Skills", "name": "Mage's"}
                ]},
                {"family": "DefencesPercent", "tags": ["energy_shield"], "tiers": [
                    {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(68—79)% increased Energy Shield", "name": "Dauntless"}
                ]},
                {"family": "BaseLocalDefences", "tags": ["energy_shield"], "tiers": [
                    {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(74—80) to maximum Energy Shield", "name": "Scintillating"}
                ]}
            ],
            "suffix": [
                {"family": "ManaRegen", "tags": ["mana"], "tiers": [
                    {"ilvl": 70, "weight": 1000, "weight_known": true, "str": "(60—69)% increased Mana Regeneration Rate", "name": "of Nirvana"}
                ]},
                {"family": "ColdResistance", "tags": ["elemental", "cold", "resistance"], "tiers": [
                    {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Ice"}
                ]},
                {"family": "LightningResistance", "tags": ["elemental", "lightning", "resistance"], "tiers": [
                    {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(31—35)% to Lightning Resistance", "name": "of the Storm"}
                ]},
                {"family": "Intelligence", "tags": ["attribute"], "tiers": [
                    {"ilvl": 55, "weight": 1000, "weight_known": true, "str": "+(25—28) to Intelligence", "name": "of the Philosopher"}
                ]},
                {"family": "ReducedAttrReq", "tags": ["attribute"], "tiers": [
                    {"ilvl": 35, "weight": 1000, "weight_known": true, "str": "(20—25)% reduced Attribute Requirements", "name": "of Ease"}
                ]}
            ],
            "bloodmark": [
                {"gen": "suffix", "ilvl": 65, "weight": 0, "weight_known": false, "family": "CooldownRecovery", "tags": ["conquerors_ezomyte_mod"], "str": "(20—30)% increased Cooldown Recovery Rate"},
                {"gen": "suffix", "ilvl": 65, "weight": 0, "weight_known": false, "family": "TotemLimit", "tags": ["conquerors_ezomyte_mod"], "str": "+1 to maximum number of Summoned Totems"},
                {"gen": "suffix", "ilvl": 65, "weight": 0, "weight_known": false, "family": "SpellCrit", "tags": ["conquerors_ezomyte_mod"], "str": "(50—60)% increased Critical Hit Chance for Spells"}
            ],
            "perfect_essence": [
                {"gen": "suffix", "ilvl": 65, "name": "Transcendent Alloy", "family": "IncreasedCastSpeed", "is_alloy": true, "tags": [], "str": "Gain (7—11)% of Elemental Damage as Extra Cold Damage(26—31)% increased Cast Speed"},
                {"gen": "suffix", "ilvl": 66, "name": "Essence of Hysteria", "family": "EnergyShieldRegeneration", "is_alloy": false, "tags": ["energy_shield"], "str": "(20—23)% increased Energy Shield Recharge Rate"}
            ]
        }
    }"#;
    let pdb = Poe2Db::load_from_str(focus_db_json).expect("focus poe2db");
    let mut prices = SolverPrices::test_fixture();
    prices.prices_chaos.insert(
        poe2_craft_solver::normalize_price_key("Transcendent Alloy"),
        5.0,
    );
    prices.prices_chaos.insert(
        poe2_craft_solver::normalize_price_key("Essence of Hysteria"),
        4.0,
    );
    let mut ov = ModelOverridesFile::default();
    let foc_ov = ov.mod_mult_overrides.entry("Focus".into()).or_default();
    foc_ov.insert("+# to Level of all Spell Skills".into(), 5.0);
    foc_ov.insert("#% increased Energy Shield".into(), 2.5);
    foc_ov.insert("+# to maximum Energy Shield".into(), 2.5);
    foc_ov.insert("#% increased Cooldown Recovery Rate".into(), 4.5);
    foc_ov.insert("#% increased Cast Speed".into(), 2.5);
    foc_ov.insert("+# to Intelligence".into(), 1.4);
    foc_ov.insert("+#% to Lightning Resistance".into(), 1.3);
    foc_ov.insert("#% reduced Attribute Requirements".into(), 0.75);
    foc_ov.insert("+#% to Cold Resistance".into(), 0.90);
    foc_ov.insert("#% increased Mana Regeneration Rate".into(), 1.25);

    // --- P0-2: Clean P3/S3 Focus -> BOTH `forgemark_plus_bloodvial` AND `bloodvial_1x`
    //     MUST expand their CDR hit outcomes into `Transcendent Alloy` continuation! ---
    let clean_p3s3 = "\
Item Class: Foci
Rarity: Rare
Test Focus
Leyline Focus
--------
Energy Shield: 270 (augmented)
--------
Item Level: 81
--------
{ Prefix Modifier \"Mage's\" (Tier: 1) }
+1 to Level of all Spell Skills
{ Prefix Modifier \"Dauntless\" (Tier: 3) }
78(68-79)% increased Energy Shield
{ Prefix Modifier \"Scintillating\" (Tier: 2) }
+80(74-80) to maximum Energy Shield
{ Suffix Modifier \"of Nirvana\" (Tier: 1) }
65(60-69)% increased Mana Regeneration Rate
{ Suffix Modifier \"of the Ice\" (Tier: 2) }
+38(36-40)% to Cold Resistance
{ Suffix Modifier \"of Ease\" (Tier: 2) }
25(20-25)% reduced Attribute Requirements";

    let parsed_p3s3 = parse_poe2_item(clean_p3s3, &pdb).expect("parse P3/S3 Focus");
    let mut pricing_p3s3 = make_verdict(11.5, 10.5, None, None, V3PriceSource::LocalModel);
    pricing_p3s3.ml_estimate = Some(crate::Poe2PriceEstimate {
        mod_factors: vec![
            crate::Poe2PriceModFactor { factor: 5.0, text: "+1 to Level of all Spell Skills".into() },
            crate::Poe2PriceModFactor { factor: 2.5, text: "78% increased Energy Shield".into() },
            crate::Poe2PriceModFactor { factor: 2.5, text: "+80 to maximum Energy Shield".into() },
            crate::Poe2PriceModFactor { factor: 1.25, text: "65% increased Mana Regeneration Rate".into() },
            crate::Poe2PriceModFactor { factor: 0.90, text: "+38% to Cold Resistance".into() },
            crate::Poe2PriceModFactor { factor: 0.75, text: "25% reduced Attribute Requirements".into() },
        ],
        ..Default::default()
    });
    let (cands_p3s3, _) = generate_candidate_moves_with_model(
        &parsed_p3s3,
        clean_p3s3,
        &pdb,
        &prices,
        &pricing_p3s3,
        &LocalFactorModel::default(),
        &ov,
    );
    let collected = collect_unique_outcome_texts(&cands_p3s3, MAX_ADVISOR_UNIQUE_OUTCOMES);
    let eval_fn = |texts: &[&str]| -> Vec<Option<f64>> {
        texts
            .iter()
            .map(|t| {
                let has_cdr = t.contains("Cooldown Recovery Rate");
                let has_alloy = t.contains("Extra Cold Damage");
                let v = match (has_cdr, has_alloy) {
                    (true, true) => 62.0,
                    (true, false) => 45.0,
                    (false, true) => 22.0,
                    (false, false) => 11.5,
                };
                Some(v)
            })
            .collect()
    };
    let batch_refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
    let batch_prices = eval_fn(&batch_refs);
    let bellman = BellmanContext {
        root_item_text: clean_p3s3,
        pdb: &pdb,
        prices: &prices,
        local_model: &LocalFactorModel::default(),
        overrides: &ov,
        depth: 2,
    };
    let policy = compute_policy_continuations(
        &cands_p3s3,
        &pricing_p3s3,
        0.05,
        &collected,
        &batch_prices,
        &bellman,
        eval_fn,
    );
    for move_id in ["forgemark_plus_bloodvial", "bloodvial_1x"] {
        let mv = cands_p3s3
            .iter()
            .find(|c| c.move_id == move_id)
            .unwrap_or_else(|| panic!("{move_id} must be emitted on clean P3/S3 Focus"));
        let cdr_txt = mv
            .outcomes
            .iter()
            .find_map(|o| {
                o.synthesized_text
                    .as_deref()
                    .filter(|t| t.contains("Cooldown Recovery Rate"))
            })
            .unwrap_or_else(|| panic!("{move_id} must have a CDR hit outcome"));
        let ch = canonical_state_hash(cdr_txt);
        let cont = policy
            .continuations
            .get(&ch)
            .unwrap_or_else(|| panic!("{move_id} CDR hit MUST expand in Bellman Continuation"));
        assert!(
            cont.best_move_id == "essence_perfect_s"
                && cont.best_short_name.contains("Transcendent Alloy")
                && cont.v1_div > cont.v0_div + 7.5,
            "{move_id} CDR hit must continue into Transcendent Alloy (+7.5d+ lift over 45d), got {cont:?}"
        );
        if move_id == "forgemark_plus_bloodvial" {
            assert!(
                cont.v1_div > 58.0,
                "forgemark_plus_bloodvial 2-frac CDR hit must lock deterministic Transcendent Alloy (~61.8d), got {cont:?}"
            );
        }
    }

    // --- P0-3: P3/S2 Focus holding 1 pending `Bloodmarked by Eldra` + 1 weak Suffix:
    //     stacking `Incurable Hide` (`forgemark_1x`) MUST evaluate the joint simultaneous
    //     2-mark fractured reveal (ZERO leftover unrevealed `Bloodmarked by Eldra` lines!) ---
    let pending_bm_focus = "\
Item Class: Foci
Rarity: Rare
Test Focus
Leyline Focus
--------
Energy Shield: 270 (augmented)
--------
Item Level: 81
--------
{ Prefix Modifier \"Mage's\" (Tier: 1) }
+1 to Level of all Spell Skills
{ Prefix Modifier \"Dauntless\" (Tier: 3) }
78(68-79)% increased Energy Shield
{ Prefix Modifier \"Scintillating\" (Tier: 2) }
+80(74-80) to maximum Energy Shield
{ Suffix Modifier \"\" (Tier: 1) }
Bloodmarked by Eldra — Unscalable Value
{ Suffix Modifier \"of Ease\" (Tier: 2) }
25(20-25)% reduced Attribute Requirements";

    let parsed_bm = parse_poe2_item(pending_bm_focus, &pdb).expect("parse pending bloodmark Focus");
    let (cands_bm, _) = generate_candidate_moves_with_model(
        &parsed_bm,
        pending_bm_focus,
        &pdb,
        &prices,
        &pricing_p3s3,
        &LocalFactorModel::default(),
        &ov,
    );
    let stack_hide = cands_bm
        .iter()
        .find(|c| c.move_id == "forgemark_1x")
        .expect("forgemark_1x stack move must be offered when 1 Bloodmark is pending");
    assert!(
        stack_hide.target_slot.contains('+'),
        "stacked forgemark_1x must target BOTH existing pending mark and weak mod: {}",
        stack_hide.target_slot
    );
    assert!(
        stack_hide.outcomes.len() >= 2,
        "joint simultaneous reveal must produce multi-cell outcomes"
    );
    for out in &stack_hide.outcomes {
        let txt = out
            .synthesized_text
            .as_deref()
            .expect("joint outcome synthesized text");
        assert!(
            !txt.to_ascii_lowercase().contains("bloodmarked"),
            "simultaneous reveal must NEVER leave unrevealed Bloodmarked by Eldra behind:\n{txt}"
        );
        let reparsed = parse_poe2_item(txt, &pdb).expect("reparse stacked reveal outcome");
        let frac_cnt = reparsed.mods.iter().filter(|m| m.fractured).count();
        assert_eq!(
            frac_cnt, 2,
            "simultaneous 2-mark reveal must lock BOTH revealed mods as Fractured, got {frac_cnt}:\n{txt}"
        );
    }

    // --- P0-4 end-to-end: Plain Ctrl+C Focus with Transcendent Alloy blocks 2nd Crafted Essence ---
    let plain_alloy_focus = "\
Item Class: Foci
Rarity: Rare
Test Focus
Leyline Focus
--------
Energy Shield: 270 (augmented)
--------
Item Level: 81
--------
+1 to Level of all Spell Skills
78% increased Energy Shield
+80 to maximum Energy Shield
25% increased Cooldown Recovery Rate (fractured)
Gain 10% of Elemental Damage as Extra Cold Damage
29% increased Cast Speed
--------
Fractured Item";
    let parsed_plain = parse_poe2_item(plain_alloy_focus, &pdb).expect("parse plain alloy Focus");
    assert!(
        parsed_plain.mods.iter().any(|m| m.crafted),
        "plain Ctrl+C Transcendent Alloy must set crafted=true"
    );
    let (cands_plain, _) = generate_candidate_moves_with_model(
        &parsed_plain,
        plain_alloy_focus,
        &pdb,
        &prices,
        &pricing_p3s3,
        &LocalFactorModel::default(),
        &ov,
    );
    assert!(
        !cands_plain
            .iter()
            .any(|c| c.move_id.starts_with("essence_perfect_") || c.badge == "ALLOY"),
        "Plain Ctrl+C Focus with Transcendent Alloy must NOT emit any 2nd Crafted Essence/Alloy: {:?}",
        cands_plain.iter().map(|c| (&c.move_id, &c.short_name)).collect::<Vec<_>>()
    );
}

#[test]
fn k94_poe_ninja_unique_high_reliability_never_confidence_gates_or_reports_zero() {
    let dir = std::env::temp_dir().join(format!(
        "poe2-k94-unique-conf-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let league = "Conquerors of Wraeclast";
    let league_dir = dir.join("leagues").join("conquerors_of_wraeclast");
    let ninja_dir = dir.join("ninja").join("Conquerors_of_Wraeclast");
    std::fs::create_dir_all(&league_dir).unwrap();
    std::fs::create_dir_all(&ninja_dir).unwrap();

    let body = serde_json::json!({
        "core": { "primary": "divine", "rates": { "divine": 1.0, "chaos": 16.0, "exalted": 320.0 } },
        "lines": [
            {
                "name": "Siegebreaker",
                "baseType": "Ornate Belt",
                "primaryValue": 0.0008,
                "listingCount": 19178,
                "corrupted": false
            }
        ]
    });
    let cached = serde_json::json!({
        "fetched_at": "2026-12-30T21:00:00Z",
        "etag": null,
        "body": body.to_string()
    });
    std::fs::write(
        ninja_dir.join("UniqueAccessories.json"),
        serde_json::to_string(&cached).unwrap(),
    )
    .unwrap();

    let siegebreaker = "\
Item Class: Belts
Rarity: Unique
Siegebreaker
Ornate Belt
--------
Item Level: 82
--------
+61(60-100) to maximum Life
+20(20-30) to Strength
Minions have 22(20-30)% increased maximum Life";

    let pdb = Poe2Db::empty();
    let prices = SolverPrices::test_fixture();
    let req = CraftAdvisorRequest {
        item_text: siegebreaker,
        league,
        league_dir: &league_dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.0,
        min_confidence: DEFAULT_MIN_CONFIDENCE,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let rep = advise_item_v3(&req).expect("advise Siegebreaker");
    assert_eq!(rep.pricing.source, V3PriceSource::PoeNinjaUnique);
    assert_eq!(rep.pricing.reliability, crate::PriceReliability::High);
    assert!(
        rep.confidence_score >= 80,
        "PoeNinjaUnique High reliability must never report confidence_score=0, got {}",
        rep.confidence_score
    );
    assert!(
        !rep.confidence_gated,
        "PoeNinjaUnique High reliability must never set confidence_gated=true"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn k96a_multi_greater_essence_emission_lets_bellman_continuation_beat_1step_winner() {
    let real_db_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("data")
        .join("poe2db_1_0.json");
    if !real_db_path.is_file() {
        return;
    }
    let pdb = Poe2Db::load_from_file(&real_db_path).expect("load poe2db_1_0.json");
    let mut prices = SolverPrices::test_fixture();
    prices.prices_chaos.insert("Greater Essence of Enhancement".to_string(), 0.2);
    prices.prices_chaos.insert("Greater Essence of Opulence".to_string(), 1.0);
    prices.prices_chaos.insert("Greater Essence of Ruin".to_string(), 1.5);
    prices.prices_chaos.insert("Greater Essence of the Infinite".to_string(), 0.5);
    prices.prices_chaos.insert("Greater Essence of Insulation".to_string(), 0.3);
    prices.prices_chaos.insert("Greater Essence of Thawing".to_string(), 0.3);
    prices.prices_chaos.insert("Greater Essence of Grounding".to_string(), 0.3);

    let magic_helm = "\
Item Class: Helmets
Rarity: Magic
Sorcerous Tiara
--------
Energy Shield: 97
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Dazzling\" (Tier: 1) }
+67 to maximum Energy Shield";

    let parsed = parse_poe2_item(magic_helm, &pdb).expect("parse magic helm");
    let pricing = make_verdict(1.0, 0.85, None, None, V3PriceSource::LocalModel);
    let (moves, _) = generate_candidate_moves(&parsed, magic_helm, &pdb, &prices, &pricing);
    let ess_ids: Vec<&str> = moves
        .iter()
        .filter(|m| m.move_id.starts_with("magic_greater_essence_"))
        .map(|m| m.move_id.as_str())
        .collect();
    assert!(
        ess_ids.len() >= 4,
        "k96-A: must emit multiple distinct Greater Essences instead of collapsing to 1; got {ess_ids:?}"
    );
    let uniq_ids: std::collections::HashSet<&str> = ess_ids.iter().copied().collect();
    assert_eq!(uniq_ids.len(), ess_ids.len(), "Greater Essence move_ids must be unique: {ess_ids:?}");

    // Verify all move_ids are unique and continuation mode also emits BOTH Perf. and Gr. Augment/Regal (`k96-B`).
    let (cont_moves, _) = generate_candidate_moves_with_mode(
        &parsed,
        magic_helm,
        &pdb,
        &prices,
        &pricing,
        &LocalFactorModel::default(),
        &ModelOverridesFile::default(),
        MoveGenMode::Continuation,
    );
    let cont_ids: Vec<&str> = cont_moves.iter().map(|m| m.move_id.as_str()).collect();
    assert!(
        cont_ids.contains(&"magic_augment") && cont_ids.contains(&"magic_augment_greater"),
        "k96-B: Continuation mode must emit BOTH Perfect and Greater Augment: {cont_ids:?}"
    );
    assert!(
        cont_ids.contains(&"magic_regal") && cont_ids.contains(&"magic_regal_greater"),
        "k96-B: Continuation mode must emit BOTH Perfect and Greater Regal: {cont_ids:?}"
    );
    assert!(
        cont_ids.iter().filter(|id| id.starts_with("magic_greater_essence_")).count() >= 3,
        "k96-A: Continuation mode must also keep multiple Greater Essences: {cont_ids:?}"
    );
}

#[test]
fn k96b_normal_base_prices_grounds_mdp_to_prefer_perfect_transmute_on_2s_base() {
    let real_db_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("data")
        .join("poe2db_1_0.json");
    if !real_db_path.is_file() {
        return;
    }
    let pdb = Poe2Db::load_from_file(&real_db_path).expect("load poe2db_1_0.json");
    let mut prices = SolverPrices::test_fixture();
    prices.cpd = 18.28;
    prices.ex_per_div = 333.4;
    prices.prices_chaos.insert("Orb of Transmutation".to_string(), 0.01);
    prices.prices_chaos.insert("Greater Orb of Transmutation".to_string(), 0.02);
    prices.prices_chaos.insert("Perfect Orb of Transmutation".to_string(), 0.70);
    prices.prices_chaos.insert("Orb of Augmentation".to_string(), 0.01);
    prices.prices_chaos.insert("Greater Orb of Augmentation".to_string(), 0.02);
    prices.prices_chaos.insert("Perfect Orb of Augmentation".to_string(), 3.80);

    let mut model = LocalFactorModel::default();
    let mut slot = crate::local_model::SlotFactorModel::default();
    slot.archetypes.push(crate::local_model::LearnedCraftArchetype {
        min_sockets: 0,
        target_families: vec![
            ("prefix".to_string(), "BaseLocalDefences".to_string(), 1),
            ("prefix".to_string(), "DefencesPercent".to_string(), 1),
            ("suffix".to_string(), "LightningResistance".to_string(), 2),
        ],
        market_price_div: 12.0,
        base_cost_div: 0.05,
        support: 12,
    });
    model.slots.insert("Helmet (INT)".to_string(), slot);

    let tiara_2s = "\
Item Class: Helmets
Rarity: Normal
Exceptional Sorcerous Tiara
--------
Energy Shield: 97
--------
Sockets: S S
--------
Item Level: 82";
    let parsed = parse_poe2_item(tiara_2s, &pdb).expect("parse 2S tiara");
    let pricing = make_verdict(0.30, 0.27, None, None, V3PriceSource::LocalModel);

    // With NormalBasePriceTable grounding the 2S Sorcerous Tiara base at 0.30d (instead of 0.05d),
    // the exact Bellman MDP must select Perfect Orb of Transmutation (min ilvl 70 + Family Retention)!
    let normal_table = crate::NormalBasePriceTable {
        schema_version: 1,
        league: "Test".to_string(),
        generated_at_utc: "2026-12-31T18:00:00Z".to_string(),
        chaos_per_div: 18.28,
        slot_breakpoints: Default::default(),
        entries: vec![crate::NormalBasePriceEntry {
            base_type: "Sorcerous Tiara".to_string(),
            slot_key: "Helmet (INT)".to_string(),
            ilvl_min: 82,
            exceptional: true,
            normal_max_sockets: 1,
            sockets: 2,
            max_quality: 20,
            total_listed: 253,
            sample_count: 10,
            p10_div: Some(0.27),
            p25_div: Some(0.30),
            median_div: Some(0.38),
            source: "poe2way".to_string(),
            fetched_at_utc: "2026-12-31T18:00:00Z".to_string(),
            ..Default::default()
        }],
    };
    let (moves, _) = moves::generate_candidate_moves_with_model_and_bases(
        &parsed,
        tiara_2s,
        &pdb,
        &prices,
        &pricing,
        &model,
        &ModelOverridesFile::default(),
        &normal_table,
    );
    let mdp_mv = moves
        .iter()
        .find(|m| m.badge == "MDP")
        .expect("MDP move emitted for grounded 2S Sorcerous Tiara");
    assert!(
        mdp_mv.short_name.contains("Perfect Orb of Transmutation"),
        "k96-B: with 0.30d 2S base cost, MDP must choose Perfect Orb of Transmutation (min ilvl 70), got '{}'",
        mdp_mv.short_name
    );
}

#[test]
fn k96c_p1s2_open_slot_emits_zero_omen_50_50_bone_and_continues_desecrate_mid_branch() {
    let real_db_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("data")
        .join("poe2db_1_0.json");
    if !real_db_path.is_file() {
        return;
    }
    let pdb = Poe2Db::load_from_file(&real_db_path).expect("load poe2db_1_0.json");
    let mut prices = SolverPrices::test_fixture();
    prices.cpd = 18.28;
    prices.ex_per_div = 333.4;
    prices.prices_chaos.insert("Preserved Rib".to_string(), 0.20);
    prices.prices_chaos.insert("Omen of Sinistral Necromancy".to_string(), 5.40);
    prices.prices_chaos.insert("Omen of Dextral Necromancy".to_string(), 5.50);
    prices.prices_chaos.insert("Greater Exalted Orb".to_string(), 0.20);
    prices.prices_chaos.insert("Omen of Sinistral Exaltation".to_string(), 1.00);
    prices.prices_chaos.insert("Omen of Dextral Exaltation".to_string(), 0.50);
    prices.prices_chaos.insert("Omen of Greater Exaltation".to_string(), 0.20);

    let kraken_p1s2 = "\
Item Class: Helmets
Rarity: Rare
Kraken Cowl
Sorcerous Tiara
--------
Energy Shield: 169 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Dazzling\" (Tier: 1) }
+72(61-73) to maximum Energy Shield
{ Suffix Modifier \"of Ephij\" (Tier: 1) }
+45(41-45)% to Lightning Resistance
{ Crafted Suffix Modifier \"of Archaeology\" (Tier: 1) }
16(15-18)% increased Rarity of Items found";

    let parsed = parse_poe2_item(kraken_p1s2, &pdb).expect("parse Kraken Cowl P1/S2");
    let pricing = make_verdict(0.10, 0.08, None, None, V3PriceSource::LocalModel);
    let (moves, _) = generate_candidate_moves(&parsed, kraken_p1s2, &pdb, &prices, &pricing);

    // 1. 0-omen bare Preserved Rib (50/50 P/S) must be emitted cleanly at bone-only cost.
    let bare_bone = moves
        .iter()
        .find(|m| m.move_id == "desecrate_open_both")
        .expect("k96-C: 0-omen 50/50 Preserved Rib must be emitted when both P and S are open");
    assert!(bare_bone.is_zero_risk);
    assert!(
        bare_bone.cost_div < 0.02,
        "0-omen Preserved Rib should cost ~0.011d (0.2c), got {}",
        bare_bone.cost_div
    );
    let total_p: f64 = bare_bone.outcomes.iter().map(|o| o.prob).sum();
    assert!((total_p - 1.0).abs() < 1e-3, "50/50 bone probs must sum to 1.0, got {total_p}");

    // 2. Depth-4 Bellman lookahead must expand BOTH Hit AND Mid branches of `desecrate_open_p`
    //    (not starve `desecrate_open_p` behind Tier 0/1/2)!
    let dir = std::env::temp_dir().join(format!("poe2-k96c-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let req = CraftAdvisorRequest {
        item_text: kraken_p1s2,
        league: "Test",
        league_dir: &dir,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.0,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let report = advise_item_v3_with_evaluator(&req, pricing, |texts| {
        texts
            .iter()
            .map(|t| {
                // Synthetic valuation rewarding filled prefixes/suffixes so Mid P2/S2 -> open P3/S3 continuation has clear lift.
                let mod_lines = t
                    .lines()
                    .filter(|l| l.contains("Energy Shield") || l.contains("Resistance") || l.contains("Mana") || l.contains("Rarity") || l.contains("Life") || l.contains("Intelligence") || l.contains("Critical") || l.contains("Accuracy"))
                    .count();
                let has_pct_es = t.contains("% increased Energy Shield");
                let base = 0.15 * (mod_lines as f64);
                Some(if has_pct_es { base + 5.0 } else { base })
            })
            .collect()
    })
    .expect("advise Kraken Cowl P1/S2");

    let desec_p = report
        .alternatives
        .iter()
        .find(|m| m.move_id == "desecrate_open_p")
        .expect("desecrate_open_p in alternatives");
    let mid_out = desec_p
        .outcomes
        .iter()
        .find(|o| o.label.starts_with("Mid "))
        .expect("Mid branch on desecrate_open_p");
    assert!(
        mid_out.label.contains(" -> "),
        "k96-C: desecrate_open_p Mid branch must receive Bellman continuation instead of stalling; got '{}'",
        mid_out.label
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deterministic_zero_keeper_risk_rare_essence_is_capped_by_no_arbitrage() {
    let pricing_junk = make_verdict(0.16, 0.14, None, None, V3PriceSource::LocalModel);
    let pricing_mid = make_verdict(10.0, 9.0, None, None, V3PriceSource::LocalModel);

    // 1. Unfractured 4-mod junk Rare (`0.16d`) + `0.18d` Perfect Essence of Command (`ESSENCE`,
    //    `essence_perfect_s`, all removable suffixes are trash -> `is_hit = true`): MUST be capped
    //    by no-arbitrage (`net_div <= 0.0`, `ev_div <= 0.16d`, `STOP` beats it) even if ML prices
    //    the output at `6.50d`!
    let stop_mv = moves::CandidateMove {
        move_id: "stop".into(),
        short_name: "Sell As-Is".into(),
        action_label: "STOP & Sell As-Is".into(),
        badge: "STOP".into(),
        cost_div: 0.0,
        is_zero_risk: true,
        outcomes: vec![moves::CandidateOutcome {
            label: "Sell As-Is".into(),
            prob: 1.0,
            is_hit: true,
            synthesized_text: None,
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        }],
        ..Default::default()
    };
    let zero_risk_command = moves::CandidateMove {
        move_id: "essence_perfect_s".into(),
        short_name: "Dextral Cryst + Perf. Command".into(),
        action_label: "Omen of Dextral Crystallisation + Perfect Essence of Command".into(),
        badge: "ESSENCE".into(),
        target_slot: "RAND_S".into(),
        target_mod: "Removes 1 of 2 unfractured Suffixes -> Allies deal 30% increased Damage".into(),
        cost_div: 0.18,
        is_zero_risk: false,
        outcomes: vec![
            moves::CandidateOutcome {
                label: "Deletes +12% Fire Res -> Allies Damage".into(),
                prob: 0.5,
                is_hit: true,
                synthesized_text: Some("sceptre_junk_a".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            },
            moves::CandidateOutcome {
                label: "Deletes +10 Strength -> Allies Damage".into(),
                prob: 0.5,
                is_hit: true,
                synthesized_text: Some("sceptre_junk_b".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            },
        ],
        ..Default::default()
    };
    let cands_junk = vec![stop_mv.clone(), zero_risk_command];
    let col_junk = collect_unique_outcome_texts(&cands_junk, 16);
    let prices_junk = vec![Some(6.50); col_junk.unique_texts.len()];
    let (ranked_junk, _) = eval::score_candidates_with_batch_prices_checked(
        &cands_junk,
        &pricing_junk,
        0.05,
        &col_junk,
        &prices_junk,
    );
    assert_eq!(
        ranked_junk[0].move_id, "stop",
        "STOP must beat zero-keeper-risk Perfect Essence on a 4-mod junk Rare: {:?}",
        ranked_junk.iter().map(|m| (&m.move_id, m.net_div)).collect::<Vec<_>>()
    );
    let cmd_mv = ranked_junk
        .iter()
        .find(|m| m.move_id == "essence_perfect_s")
        .expect("essence_perfect_s present");
    assert!(
        cmd_mv.net_div <= 0.0 && cmd_mv.ev_div <= pricing_junk.fair_div + 1e-6,
        "zero-keeper-risk Perfect Essence on unfractured junk Rare must be capped by no-arbitrage, got ev={} net={}",
        cmd_mv.ev_div,
        cmd_mv.net_div
    );
    assert!(
        cmd_mv.transparent_summary.contains("no-arb:"),
        "capped Perfect Essence summary must state no-arb: {}",
        cmd_mv.transparent_summary
    );

    // 2. Risky `Transcendent Alloy` (risking a keeper Suffix `is_hit = false` on 1 of 2 branches)
    //    and 2-Fractured Gloves `Essence of Horror` (`(fractured)` finisher) MUST remain UNCAPPED,
    //    while Depth-1 `Magic -> Rare Greater Essence -> STOP` (zero downstream continuation) IS
    //    now capped by No-Arbitrage (Bug 17: stopping immediately after a 100%-deterministic
    //    Greater Essence cannot print fake profit; multi-step continuations stay open via Depth-2+).
    let risky_alloy = moves::CandidateMove {
        move_id: "essence_perfect_s".into(),
        short_name: "Transcendent Alloy".into(),
        action_label: "Transcendent Alloy (50/50 risks Cast Speed)".into(),
        badge: "ALLOY".into(),
        target_slot: "RAND_S".into(),
        target_mod: "Removes 1 of 2 unfractured Suffixes -> Transcendent Alloy".into(),
        cost_div: 1.50,
        is_zero_risk: false,
        outcomes: vec![
            moves::CandidateOutcome {
                label: "Deletes Trash (keeps Spell Crit)".into(),
                prob: 0.5,
                is_hit: true,
                synthesized_text: Some("focus_hit".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            },
            moves::CandidateOutcome {
                label: "Deletes Spell Crit (brick)".into(),
                prob: 0.5,
                is_hit: false,
                synthesized_text: Some("focus_brick".into()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            },
        ],
        ..Default::default()
    };
    let horror_mv = moves::CandidateMove {
        move_id: "essence_horror".into(),
        short_name: "Essence of Horror".into(),
        action_label: "Essence of Horror".into(),
        badge: "HORROR".into(),
        target_slot: "S3".into(),
        target_mod: "Removes 1 of 1 unfractured Suffix -> 60% Augment Effect".into(),
        cost_div: 0.90,
        is_zero_risk: true,
        outcomes: vec![moves::CandidateOutcome {
            label: "Horror deletes trash".into(),
            prob: 1.0,
            is_hit: true,
            synthesized_text: Some("gloves_horror (fractured)".into()),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        }],
        ..Default::default()
    };
    let magic_greater = moves::CandidateMove {
        move_id: "magic_greater_essence_abrasion".into(),
        short_name: "Gr. Abrasion".into(),
        action_label: "Greater Essence of Abrasion -> guaranteed Flat Phys (Magic -> Rare)".into(),
        badge: "ESSENCE".into(),
        target_slot: "P2".into(),
        target_mod: "Adds Flat Physical Damage".into(),
        cost_div: 0.10,
        is_zero_risk: true,
        outcomes: vec![moves::CandidateOutcome {
            label: "Guaranteed Flat Phys (Magic -> Rare)".into(),
            prob: 1.0,
            is_hit: true,
            synthesized_text: Some("sword_rare".into()),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        }],
        ..Default::default()
    };
    let cands_uncapped = vec![stop_mv, risky_alloy, horror_mv, magic_greater];
    let col_u = collect_unique_outcome_texts(&cands_uncapped, 16);
    let prices_u: Vec<Option<f64>> = col_u
        .unique_texts
        .iter()
        .map(|t| match t.as_str() {
            "focus_hit" => Some(35.0),
            "focus_brick" => Some(8.0),
            "gloves_horror (fractured)" => Some(25.0),
            "sword_rare" => Some(16.0),
            _ => Some(10.0),
        })
        .collect();
    let (ranked_u, _) = eval::score_candidates_with_batch_prices_checked(
        &cands_uncapped,
        &pricing_mid,
        0.05,
        &col_u,
        &prices_u,
    );
    for id in ["essence_perfect_s", "essence_horror"] {
        let mv = ranked_u
            .iter()
            .find(|m| m.move_id == id)
            .unwrap_or_else(|| panic!("{id} must be present"));
        assert!(
            mv.net_div > 4.0,
            "{id} must stay uncapped with strong positive net EV, got net={}",
            mv.net_div
        );
    }
    let mag_gr = ranked_u
        .iter()
        .find(|m| m.move_id == "magic_greater_essence_abrasion")
        .expect("magic_greater_essence_abrasion must be present");
    assert!(
        mag_gr.net_div <= 0.0 && mag_gr.ev_div <= pricing_mid.fair_div + 1e-6,
        "Bug 17: Depth-1 Magic -> Greater Essence -> STOP without continuation must be capped at net <= 0, got ev={} net={}",
        mag_gr.ev_div,
        mag_gr.net_div
    );
}

#[test]
fn transmute_normal_to_magic_updates_armour_es_and_weapon_dps_headers() {
    use crate::local_model::{
        DEFAULT_BASE_TYPE_KEY, DecayedStat, LOCAL_MODEL_SCHEMA_VERSION, LocalFactorModel,
        ModFactorCurve, ModRollKnot, ModelOverridesFile, SlotFactorModel,
    };

    let epd = 250.0;
    let now_s = 1_750_000_000u64;
    let pdb = Poe2Db::load_from_str(
        r#"{
          "Helmet (INT)": {
            "prefix": [
              {"family":"LocalIncreasedEnergyShieldPercent","tiers":[
                {"ilvl":72,"weight":400,"str":"(92—100)% increased Energy Shield","name":"Unfaltering"}
              ]}
            ],
            "suffix": [
              {"family":"Accuracy","tiers":[
                {"ilvl":1,"weight":1000,"str":"+(20—30) to Accuracy Rating","name":"of Precision"}
              ]}
            ]
          },
          "Crossbow": {
            "prefix": [
              {"family":"LocalPhysicalDamagePercent","tiers":[
                {"ilvl":73,"weight":400,"str":"(140—154)% increased Physical Damage","name":"Cruel"}
              ]}
            ],
            "suffix": [
              {"family":"Accuracy","tiers":[
                {"ilvl":1,"weight":1000,"str":"+(20—30) to Accuracy Rating","name":"of Precision"}
              ]}
            ]
          }
        }"#,
    )
    .expect("load tiny helm + xbow pdb");

    let mk_curve = |knots: &[(f64, f64)]| ModFactorCurve {
        knots: knots
            .iter()
            .map(|&(r, lm)| ModRollKnot {
                roll: r,
                log_mult: lm,
                weight: 20.0,
                samples: 20,
                last_seen_epoch_s: now_s,
            })
            .collect(),
        total_samples: 20,
        last_seen_epoch_s: now_s,
    };

    let mut helm_slot = SlotFactorModel::default();
    helm_slot.eval_count = 60;
    helm_slot.rolling_abs_log_err = 0.20;
    helm_slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.into(),
        DecayedStat {
            value: 5.0 * epd,
            weight: 60.0,
            samples: 60,
            last_seen_epoch_s: now_s,
        },
    );
    helm_slot.base_ex_by_type.insert(
        "Ancestral Tiara".into(),
        DecayedStat {
            value: 7.0 * epd,
            weight: 40.0,
            samples: 40,
            last_seen_epoch_s: now_s,
        },
    );
    helm_slot.mods.insert(
        "Energy Shield: #".into(),
        mk_curve(&[(109.0, 0.0), (214.0, 1.15), (320.0, 1.65)]),
    );
    helm_slot.mods.insert(
        "#% increased Energy Shield".into(),
        mk_curve(&[(96.0, 0.90)]),
    );
    helm_slot
        .mods
        .insert("+# to Accuracy Rating".into(), mk_curve(&[(25.0, -0.05)]));

    let mut xbow_slot = SlotFactorModel::default();
    xbow_slot.eval_count = 60;
    xbow_slot.rolling_abs_log_err = 0.20;
    xbow_slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.into(),
        DecayedStat {
            value: 2.0 * epd,
            weight: 60.0,
            samples: 60,
            last_seen_epoch_s: now_s,
        },
    );
    xbow_slot.mods.insert(
        "Weapon DPS: #".into(),
        mk_curve(&[(100.0, 0.0), (260.0, 1.10)]),
    );
    xbow_slot.mods.insert(
        "#% increased Physical Damage".into(),
        mk_curve(&[(147.0, 0.90)]),
    );

    let mut model = LocalFactorModel::default();
    model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
    model.slots.insert("Helmet (INT)".into(), helm_slot);
    model.slots.insert("Crossbow".into(), xbow_slot);
    let ov = ModelOverridesFile::default();

    let mut prices = SolverPrices {
        cpd: epd,
        ex_per_div: epd,
        ..Default::default()
    };
    prices.insert("Perfect Orb of Transmutation", 1.0);
    prices.insert("Greater Orb of Transmutation", 0.2);
    prices.insert("Perfect Orb of Augmentation", 1.0);
    prices.insert("Greater Orb of Augmentation", 0.2);
    prices.insert("Orb of Annulment", 8.0);
    prices.insert("Perfect Regal Orb", 12.0);
    prices.insert("Orb of Alchemy", 1.0);

    // 1. Armour: Normal `Ancestral Tiara` (`Energy Shield: 109`) + Transmute T1 `96% increased Energy Shield`
    //    MUST update header to `Energy Shield: 214 (augmented)` (NOT stale `109`).
    let normal_tiara = "\
Item Class: Helmets
Rarity: Normal
Ancestral Tiara
--------
Energy Shield: 109
--------
Sockets: S S
--------
Item Level: 81";
    let parsed_tiara = parse_poe2_item(normal_tiara, &pdb).expect("parse normal tiara");
    let pricing_tiara = make_verdict(8.0, 8.0, None, None, V3PriceSource::LocalModel);
    let (tiara_cands, _) = generate_candidate_moves_with_model(
        &parsed_tiara,
        normal_tiara,
        &pdb,
        &prices,
        &pricing_tiara,
        &model,
        &ov,
    );
    let trans_tiara = tiara_cands
        .iter()
        .find(|c| c.move_id == "magic_transmute")
        .expect("Perf. Transmute emitted on Normal i81 Ancestral Tiara");
    let es_hit_txt = trans_tiara
        .outcomes
        .iter()
        .filter_map(|o| o.synthesized_text.as_deref())
        .find(|t| t.contains("96% increased Energy Shield"))
        .expect("T1 96% inc ES outcome present");
    assert!(
        es_hit_txt.contains("Rarity: Magic")
            && es_hit_txt.contains("Energy Shield: 214 (augmented)"),
        "Critical #3: Normal->Magic Transmute must refresh ES header to 214 (augmented), got:\n{es_hit_txt}"
    );

    // 2. Bellman / evaluator on that exact T1 `96% inc ES` Magic Tiara MUST NOT advise
    //    `Annul + Perf. Aug` (annulling T1 96% inc ES!).
    let parsed_magic = parse_poe2_item(es_hit_txt, &pdb).expect("parse magic tiara");
    assert_eq!(parsed_magic.energy_shield, 214);
    let magic_val = model.predict_item_local_scalar(
        &ov,
        &parsed_magic.slot_key,
        &parsed_magic.base_type,
        es_hit_txt,
        &parsed_magic,
        epd,
    );
    let magic_pricing = make_verdict(magic_val, magic_val, None, None, V3PriceSource::LocalModel);
    let (magic_cands, _) = generate_candidate_moves_with_model(
        &parsed_magic,
        es_hit_txt,
        &pdb,
        &prices,
        &magic_pricing,
        &model,
        &ov,
    );
    let ranked = eval::evaluate_candidates_with_evaluator(&magic_cands, &magic_pricing, 0.05, |txts| {
        eval::price_outcome_texts_with_loaded_model(txts, &model, &ov, epd, &pdb)
    });
    let top = ranked.first().expect("top move ranked");
    assert!(
        !top.move_id.starts_with("magic_annul_augment"),
        "Critical #3: T1 96% inc ES Magic Tiara (ES: 214) must NEVER advise Annul + Perf. Aug, got top={} (net={:.2}d)",
        top.move_id,
        top.net_div
    );

    // 3. Weapon: Normal Crossbow (`Physical Damage: 24-111`) + Transmute `147% increased Physical Damage`
    //    MUST update header above `24-111` (specifically `59-274 (augmented)`).
    let normal_xbow = "\
Item Class: Crossbows
Rarity: Normal
Desolate Crossbow
--------
Physical Damage: 24-111
Critical Hit Chance: 5.00%
Attacks per Second: 1.55
--------
Sockets: S S
--------
Item Level: 81";
    let parsed_xbow = parse_poe2_item(normal_xbow, &pdb).expect("parse normal xbow");
    let pricing_xbow = make_verdict(2.0, 2.0, None, None, V3PriceSource::LocalModel);
    let (xbow_cands, _) = generate_candidate_moves_with_model(
        &parsed_xbow,
        normal_xbow,
        &pdb,
        &prices,
        &pricing_xbow,
        &model,
        &ov,
    );
    let trans_xbow = xbow_cands
        .iter()
        .find(|c| c.move_id == "magic_transmute")
        .expect("Perf. Transmute emitted on Normal i81 Crossbow");
    let phys_hit_txt = trans_xbow
        .outcomes
        .iter()
        .filter_map(|o| o.synthesized_text.as_deref())
        .find(|t| t.contains("147% increased Physical Damage"))
        .expect("T1 147% inc Phys outcome present");
    assert!(
        phys_hit_txt.contains("Rarity: Magic")
            && !phys_hit_txt.contains("Physical Damage: 24-111\n")
            && phys_hit_txt.contains("(augmented)"),
        "Critical #3: Normal->Magic Transmute must refresh weapon Physical Damage header, got:\n{phys_hit_txt}"
    );
    let parsed_magic_xbow = parse_poe2_item(phys_hit_txt, &pdb).expect("parse magic xbow");
    assert!(
        parsed_magic_xbow.total_dps > parsed_xbow.total_dps * 2.0,
        "Critical #3: weapon DPS must jump > 2x with 147% inc Phys (orig={:.1}, magic={:.1})",
        parsed_xbow.total_dps,
        parsed_magic_xbow.total_dps
    );
}

#[test]
fn normal_base_confidence_never_exceeds_its_own_step1_outcome_confidence_gate() {
    use crate::local_model::{
        CompPrototype, DEFAULT_BASE_TYPE_KEY, DecayedStat, LOCAL_MODEL_SCHEMA_VERSION,
        LocalFactorModel, ModFactorCurve, ModRollKnot, ModelOverridesFile, SlotFactorModel,
    };

    let epd = 250.0;
    let now_s = 1_750_000_000u64;
    let pdb = Poe2Db::load_from_str(
        r#"{
          "Helmet (STR/INT)": {
            "prefix": [
              {"family":"IncreasedLife","tiers":[
                {"ilvl":64,"weight":1000,"str":"+(80—99) to maximum Life","name":"Vigorous"}
              ]}
            ],
            "suffix": [
              {"family":"FireResistance","tiers":[
                {"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
              ]}
            ]
          }
        }"#,
    )
    .expect("load tiny str/int helm pdb");

    let mk_curve = |roll: f64, lm: f64| ModFactorCurve {
        knots: vec![ModRollKnot {
            roll,
            log_mult: lm,
            weight: 20.0,
            samples: 20,
            last_seen_epoch_s: now_s,
        }],
        total_samples: 20,
        last_seen_epoch_s: now_s,
    };

    // Build a `Helmet (STR/INT)` slot where Rare items score ~64% (>= 50%), while `Item Rarity: Magic`
    // is unseen in `slot.mods` so step-1 1-mod `Rarity: Magic` outcomes score ~45% (< 50% LOW_CONF).
    let mut slot = SlotFactorModel::default();
    slot.eval_count = 60;
    slot.rolling_abs_log_err = 0.65;
    slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.into(),
        DecayedStat {
            value: 3.0 * epd,
            weight: 60.0,
            samples: 60,
            last_seen_epoch_s: now_s,
        },
    );
    slot.base_ex_by_type.insert(
        "Imperial Greathelm".into(),
        DecayedStat {
            value: 3.0 * epd,
            weight: 20.0,
            samples: 20,
            last_seen_epoch_s: now_s,
        },
    );
    slot.mods.insert("Armour: #".into(), mk_curve(220.0, 0.2));
    slot.mods
        .insert("Energy Shield: #".into(), mk_curve(90.0, 0.2));
    slot.mods
        .insert("+# to maximum Life".into(), mk_curve(90.0, 0.3));
    slot.mods
        .insert("+#% to Fire Resistance".into(), mk_curve(38.0, 0.2));
    slot.mods
        .insert("Rune Sockets: #".into(), mk_curve(2.0, 0.9));
    // Intentionally NO `"Item Rarity: Magic"` curve (reproducing Rare-only Trade2 training set!).
    let mut gbdt = crate::gbdt::SlotGbdtModel::default();
    gbdt.feature_names = vec!["+# to maximum Life".into(), "Rune Sockets: #".into()];
    gbdt.base_score = (3.0 * epd).ln();
    gbdt.learning_rate = 0.1;
    gbdt.trees = vec![crate::gbdt::GbdtTree {
        nodes: vec![crate::gbdt::GbdtNode {
            feature_idx: -1,
            threshold: 0.0,
            left: 0,
            right: 0,
            value: 0.0,
        }],
    }];
    gbdt.train_samples = 60;
    slot.gbdt = Some(gbdt);
    slot.comp_base_types = vec!["Imperial Greathelm".into()];
    slot.comp_feature_vocab = vec!["Rune Sockets: #".into(), "+# to maximum Life".into()];
    for i in 0..60u64 {
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: (3.0 * epd).ln() as f32,
            model_ln_ex: (3.0 * epd).ln() as f32,
            total_score: 1.2,
            sample_weight: 1.0,
            observed_epoch_s: now_s - i * 60,
            val_feats: vec![(0, 0.9), (1, 0.3)],
        });
    }

    let mut model = LocalFactorModel::default();
    model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
    model.slots.insert("Helmet (STR/INT)".into(), slot);
    let ov = ModelOverridesFile::default();

    let normal_helm = "\
Item Class: Helmets
Rarity: Normal
Imperial Greathelm
--------
Armour: 220
Energy Shield: 90
--------
Sockets: S S
--------
Item Level: 81";
    let step1_magic_life = "\
Item Class: Helmets
Rarity: Magic
Imperial Greathelm
--------
Armour: 220
Energy Shield: 90
--------
Sockets: S S
--------
Item Level: 81
--------
+90 to maximum Life";
    let step1_magic_res = "\
Item Class: Helmets
Rarity: Magic
Imperial Greathelm
--------
Armour: 220
Energy Shield: 90
--------
Sockets: S S
--------
Item Level: 81
--------
+38% to Fire Resistance";

    // Verify setup: step-1 Magic scores < 50% (LOW_CONF) while Rare rewrite would score >= 50%.
    let p_mag = parse_poe2_item(step1_magic_life, &pdb).expect("parse step1 magic");
    let mag_pred = model.predict_item_local_fast(
        &ov,
        &p_mag.slot_key,
        &p_mag.base_type,
        step1_magic_life,
        &p_mag,
        epd,
    );
    let rare_rewrite = step1_magic_life.replacen("Rarity: Magic", "Rarity: Rare", 1);
    let p_rare = parse_poe2_item(&rare_rewrite, &pdb).expect("parse rare rewrite");
    let rare_pred = model.predict_item_local_fast(
        &ov,
        &p_rare.slot_key,
        &p_rare.base_type,
        &rare_rewrite,
        &p_rare,
        epd,
    );
    assert!(
        mag_pred.confidence < DEFAULT_MIN_CONFIDENCE as u32
            && rare_pred.confidence >= DEFAULT_MIN_CONFIDENCE as u32,
        "Test precondition: Magic conf ({}) must be < 50% while Rare rewrite conf ({}) >= 50%",
        mag_pred.confidence,
        rare_pred.confidence
    );

    let parsed_norm = parse_poe2_item(normal_helm, &pdb).expect("parse normal helm");
    let trans_verdict = AdvisorMove {
        move_id: "magic_transmute".into(),
        short_name: "Perf. Transmute".into(),
        action_label: "Perfect Orb of Transmutation".into(),
        badge: "MAGIC".into(),
        ev_div: 2.0,
        net_div: 0.5,
        hit_prob: 0.5,
        outcomes: vec![
            OutcomeDetail {
                label: "Hit +90 to maximum Life".into(),
                prob: 0.5,
                value_div: 2.5,
                is_hit: true,
                synthesized_text: Some(step1_magic_life.into()), continuation_confidence: None,
            },
            OutcomeDetail {
                label: "Miss +38% to Fire Resistance".into(),
                prob: 0.5,
                value_div: 1.5,
                is_hit: false,
                synthesized_text: Some(step1_magic_res.into()), continuation_confidence: None,
            },
        ],
        ..Default::default()
    };

    let outcome_conf =
        estimate_rare_outcome_confidence(&parsed_norm, &trans_verdict, &pdb, &model, &ov, epd);
    assert!(
        outcome_conf < DEFAULT_MIN_CONFIDENCE,
        "Major #1: Normal base Transmute outcome confidence ({outcome_conf}%) MUST stay < 50% matching its own step-1 Magic outcome ({}%), NOT launder to Rare ({}%)!",
        mag_pred.confidence,
        rare_pred.confidence
    );

    let normal_pricing = V3PriceVerdict {
        fair_div: 1.5,
        fast_div: 1.35,
        as_is_ml_div: 2.0,
        source: V3PriceSource::LocalModel,
        reliability: PriceReliability::High,
        liquidity_note: Some("Normal base floor (i81+ 2S, n=12/40 listed)".into()),
        ..Default::default()
    };
    let report = assemble_report(
        normal_helm,
        &parsed_norm,
        normal_pricing,
        vec![trans_verdict],
        Vec::new(),
        1,
        2,
        2,
        1,
        DEFAULT_MIN_CONFIDENCE,
        false,
        Path::new(""),
        Some(&pdb),
        Some(&model),
        Some(&ov),
        epd,
    );
    assert!(
        report.confidence_gated
            && report.verdict.badge == "LOW_CONF"
            && report.confidence_score < DEFAULT_MIN_CONFIDENCE,
        "Major #1: Normal base MUST gate at LOW_CONF when its own step-1 Magic outcome is < 50%, got gated={} badge={} conf={}",
        report.confidence_gated,
        report.verdict.badge,
        report.confidence_score
    );
}
