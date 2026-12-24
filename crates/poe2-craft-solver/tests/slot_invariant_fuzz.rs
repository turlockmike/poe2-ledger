//! Objective 16: Comprehensive 19-Slot Invariant & Property Fuzz Suite + Wave G2 Core Regressions.
//!
//! Covers all 19 supported PoE2 1.0 slots across Normal, Magic, Rare, Fractured, Desecrated,
//! Corrupted, Lament Amulet, Breach Ring, 2S/3S, Astrid's Creativity, and i64 vs i82 states.
//! Asserts:
//! - Zero panics, zero NaN/inf EVs, costs, or branch probabilities
//! - Zero illegal moves (Greater Essence on Rare, Lord Omen on Armour/Focus/Jewel, ineligible
//!   Bloodvial, Fracturing Orb with <4 non-desecrated mods, Base/Gnawed on i65+, Recombinator/Homogenising)
//! - Bit-exact determinism across repeated solves
//! - `astrid_socketed` preservation across Forgemark Reveal / 2x Forgemark / `abstract_state`
//! - Non-negative weapon physical damage on `ACT_SOCKET_ASTRID`
//! - `eval_terminal_net_with_valuator` Astrid rune-cost adjustment & Breach Ring 60% GBDT uplift

use std::collections::HashMap;
use std::path::Path;

use poe2_craft_solver::gbdt::MAX_SLOT_FEATURES;
use poe2_craft_solver::parser::{parse_poe2_item, state_from_parsed};
use poe2_craft_solver::poe2db::Poe2Db;
use poe2_craft_solver::solver::{
    ACT_ELDRA, ACT_FRACTURE, ACT_G_ESSENCE, ACT_GNAWED_RIB_P, ACT_GNAWED_RIB_S, ACT_HIDE_1,
    ACT_HIDE_2X_P, ACT_HIDE_S_1, ACT_LORD_DESEC, ACT_UNVEIL_FM, Action, ModPools, SolverPrices,
    abstract_state, action_label_with_pools, eval_terminal_net_with_valuator,
    legal_actions_with_pools, run_expectimax_with_valuator, transitions,
};
use poe2_craft_solver::state::*;
use poe2_craft_solver::{CraftSolverEngine, LeafValuator};

fn load_fuzz_poe2db() -> Poe2Db {
    let mut candidates = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/poe2db_1_0.json")];
    if let Some(la) = std::env::var_os("LOCALAPPDATA") {
        let root = Path::new(&la).join("poe2-ledger");
        candidates.push(root.join("poe2db_1_0.json"));
        let leagues_dir = root.join("leagues");
        if let Ok(entries) = std::fs::read_dir(&leagues_dir) {
            let mut league_paths: Vec<_> = entries
                .flatten()
                .map(|e| e.path().join("poe2db_1_0.json"))
                .collect();
            league_paths.sort();
            candidates.extend(league_paths);
        }
    }
    for path in candidates {
        if path.is_file()
            && let Ok(db) = Poe2Db::load_from_file(&path)
        {
            return db;
        }
    }
    // Self-contained synthetic fallback for clean CI environments without local poe2db_1_0.json
    let mut slots_json = serde_json::Map::new();
    for s in ALL_19_SLOTS {
        slots_json.insert(
            s.slot_key.to_string(),
            serde_json::json!({
                "prefix": [
                    {
                        "family": "BaseLocalDefences",
                        "tiers": [
                            {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(50—65) to maximum Energy Shield", "name": "Dazzling"},
                            {"ilvl": 35, "weight": 1000, "weight_known": true, "str": "+(25—35) to maximum Energy Shield", "name": "Glimmering"}
                        ]
                    },
                    {
                        "family": "IncreasedLife",
                        "tiers": [
                            {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(80—99) to maximum Life", "name": "Athlete's"},
                            {"ilvl": 30, "weight": 1000, "weight_known": true, "str": "+(45—59) to maximum Life", "name": "Vigorous"}
                        ]
                    },
                    {
                        "family": "IncreasedMana",
                        "tiers": [
                            {"ilvl": 55, "weight": 1000, "weight_known": true, "str": "+(70—89) to maximum Mana", "name": "Cobalt"}
                        ]
                    }
                ],
                "suffix": [
                    {
                        "family": "FireResistance",
                        "tiers": [
                            {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"},
                            {"ilvl": 35, "weight": 1000, "weight_known": true, "str": "+(26—30)% to Fire Resistance", "name": "of the Volcano"}
                        ]
                    },
                    {
                        "family": "ColdResistance",
                        "tiers": [
                            {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Yeti"}
                        ]
                    },
                    {
                        "family": "Intelligence",
                        "tiers": [
                            {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(25—30) to Intelligence", "name": "of the Genius"}
                        ]
                    }
                ],
                "desecrated_prefix": [
                    {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecLife", "str": "+(50—65) to maximum Life"}
                ],
                "desecrated_suffix": [
                    {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecRes", "str": "+(14—16)% to Fire and Chaos Resistances"}
                ],
                "essence": [],
                "perfect_essence": [],
                "bloodmark": []
            }),
        );
    }
    Poe2Db::load_from_str(&serde_json::Value::Object(slots_json).to_string())
        .expect("synthetic 19-slot poe2db")
}

fn default_test_prices() -> SolverPrices {
    let mut prices = HashMap::new();
    for (name, c) in [
        ("Chaos Orb", 1.0),
        ("Greater Chaos Orb", 6.0),
        ("Perfect Chaos Orb", 25.0),
        ("Exalted Orb", 0.10),
        ("Greater Exalted Orb", 1.5),
        ("Perfect Exalted Orb", 12.0),
        ("Regal Orb", 0.08),
        ("Greater Regal Orb", 0.5),
        ("Perfect Regal Orb", 4.0),
        ("Orb of Transmutation", 0.02),
        ("Greater Orb of Transmutation", 0.3),
        ("Perfect Orb of Transmutation", 2.0),
        ("Orb of Augmentation", 0.02),
        ("Greater Orb of Augmentation", 0.3),
        ("Perfect Orb of Augmentation", 2.0),
        ("Orb of Alchemy", 0.25),
        ("Orb of Annulment", 8.0),
        ("Fracturing Orb", 60.0),
        ("Divine Orb", 25.0),
        ("Greater Iron Rune", 2.0),
        ("Perfect Iron Rune", 35.0),
        ("Astrid's Creativity", 12.0),
        ("Essence of Horror", 100.0),
        ("Essence of the Breach", 40.0),
        ("Essence of Insanity", 45.0),
        ("Omen of Whittling", 35.0),
        ("Omen of Sinistral Erasure", 18.0),
        ("Omen of Dextral Erasure", 18.0),
        ("Omen of Sinistral Annulment", 16.0),
        ("Omen of Dextral Annulment", 16.0),
        ("Omen of Sinistral Exaltation", 12.0),
        ("Omen of Dextral Exaltation", 12.0),
        ("Omen of Greater Exaltation", 20.0),
        ("Omen of Sinistral Crystallisation", 15.0),
        ("Omen of Dextral Crystallisation", 15.0),
        ("Omen of Sinistral Necromancy", 12.0),
        ("Omen of Dextral Necromancy", 12.0),
        ("Omen of Light", 250.0),
        ("Omen of Abyssal Echoes", 25.0),
        ("Omen of the Sovereign", 35.0),
        ("Omen of the Liege", 30.0),
        ("Omen of the Blackblooded", 30.0),
        ("Preserved Rib", 2.0),
        ("Ancient Rib", 20.0),
        ("Gnawed Rib", 1.0),
        ("Preserved Collarbone", 3.0),
        ("Ancient Collarbone", 24.0),
        ("Gnawed Collarbone", 1.0),
        ("Preserved Jawbone", 3.0),
        ("Ancient Jawbone", 24.0),
        ("Gnawed Jawbone", 1.0),
        ("Preserved Cranium", 4.0),
        ("Scarlet Hide", 1.0),
        ("Incurable Hide", 10.0),
        ("Undying Hide", 40.0),
        ("Vermilion Gold", 1.0),
        ("Auric Gold", 10.0),
        ("Eternal Gold", 40.0),
        ("Crimson Iron", 1.0),
        ("Sanguine Iron", 10.0),
        ("Sovereign Iron", 40.0),
        ("Bloodvial of Eldra", 30.0),
        ("Bloodvial of Rithva", 45.0),
        ("Bloodvial of Sevira", 35.0),
        ("Bloodvial of Komaki", 30.0),
        ("Raw Bloodstone", 15.0),
        ("Void Flux", 15.0),
    ] {
        prices.insert(name.to_string(), c);
    }
    SolverPrices::from_map(25.0, 250.0, prices)
}

/// Deterministic monotonic synthetic valuator for fast, bank-independent fuzz testing.
struct DeterministicTestValuator;

impl LeafValuator for DeterministicTestValuator {
    fn eval_state(&self, st: &CraftState, meta: &ItemMeta) -> (f64, f64) {
        let mut x = [0.0f64; MAX_SLOT_FEATURES];
        let len = build_feature_vec_into(st, meta, FeaturizeMode::Projected, &mut x);
        let mut score = 0.0f64;
        for (i, &v) in x.iter().enumerate().take(len.min(28)) {
            if v.is_finite() && v > 0.0 {
                let w = match i {
                    0..=2 => 0.015,
                    5 | 6 | 14..=17 => 0.25,
                    25..=27 => 2.5,
                    _ => 0.03,
                };
                score += v * w;
            }
        }
        let q50 = (score * 0.25).clamp(0.05, 120.0);
        let q30 = (q50 * 0.80).max(0.02);
        (q30, q50)
    }

    fn uses_flags_in_eval(&self) -> bool {
        true
    }
}

fn assert_legal_actions_invariants(
    label: &str,
    st: &CraftState,
    meta: &ItemMeta,
    pr: &SolverPrices,
    pools: &ModPools,
    actions: &[Action],
) {
    let cat = slot_category(meta.slot_id);
    let mut fracturable_explicit = 0usize;
    for i in 0..(st.len as usize) {
        let m = st.mods[i];
        if (mod_flags(m) & (FLG_FRAC | FLG_DESEC | FLG_VEILED | FLG_FM_VEILED)) == 0 {
            fracturable_explicit += 1;
        }
    }

    for act in actions {
        let act_lbl = action_label_with_pools(st, act, meta, pr, Some(pools));
        let lbl_low = act_lbl.to_ascii_lowercase();

        assert!(
            !lbl_low.contains("recombinat"),
            "[{label}] illegal Recombinator move emitted: {act_lbl}"
        );
        assert!(
            !lbl_low.contains("homogenis"),
            "[{label}] illegal Omen of Homogenising move emitted: {act_lbl}"
        );

        if st.is_rare() {
            assert_ne!(
                act.kind, ACT_G_ESSENCE,
                "[{label}] Greater Essence MUST NOT be legal on Rare items ({act_lbl})"
            );
        }

        if matches!(cat, CAT_ARMOUR | CAT_JEWEL) {
            assert_ne!(
                act.kind, ACT_LORD_DESEC,
                "[{label}] Abyssal Lord Omen MUST NOT be legal on Armour/Focus/Shield/Jewel ({act_lbl})"
            );
        }

        if matches!(
            meta.slot_id,
            SLOT_QUIVER | SLOT_JEWEL | SLOT_CROSSBOW | SLOT_QUARTERSTAFF | SLOT_SPEAR
        ) {
            assert_ne!(
                act.kind, ACT_ELDRA,
                "[{label}] Bloodvial MUST NOT be legal on Quiver/Jewel/Crossbow/Quarterstaff/Spear ({act_lbl})"
            );
        }

        if fracturable_explicit < 4 {
            assert_ne!(
                act.kind, ACT_FRACTURE,
                "[{label}] Fracturing Orb MUST NOT be legal with only {fracturable_explicit} fracturable non-desecrated mods ({act_lbl})"
            );
        }

        if meta.ilvl >= 65 {
            assert!(
                !matches!(
                    act.kind,
                    ACT_HIDE_1 | ACT_HIDE_S_1 | ACT_GNAWED_RIB_P | ACT_GNAWED_RIB_S
                ),
                "[{label}] Base Forgemark / Gnawed Bone (max ilvl 64) MUST NOT be legal on ilvl {} ({act_lbl})",
                meta.ilvl
            );
        }

        if meta.corrupted || st.is_unique() {
            assert_eq!(
                act.kind, 0, // ACT_STOP
                "[{label}] Corrupted/Unique items may ONLY emit ACT_STOP, got {act_lbl}"
            );
        }
    }
}

struct SlotSample {
    slot_key: &'static str,
    item_class: &'static str,
    base_type: &'static str,
    props: &'static str,
    implicit: Option<&'static str>,
    mods: &'static [&'static str],
}

const ALL_19_SLOTS: &[SlotSample] = &[
    SlotSample {
        slot_key: "Helmet (INT)",
        item_class: "Helmets",
        base_type: "Kamasan Tiara",
        props: "Energy Shield: 310 (augmented)\nSockets: S S",
        implicit: None,
        mods: &[
            "+68 to maximum Energy Shield",
            "95% increased Energy Shield",
            "+2 to Level of all Minion Skills",
            "+38% to Fire Resistance",
        ],
    },
    SlotSample {
        slot_key: "Body Armour (INT)",
        item_class: "Body Armours",
        base_type: "Vile Robe",
        props: "Energy Shield: 820 (augmented)\nSockets: S S S",
        implicit: None,
        mods: &[
            "+92 to maximum Energy Shield",
            "102% increased Energy Shield",
            "+50 to Spirit",
            "+41% to Cold Resistance",
        ],
    },
    SlotSample {
        slot_key: "Gloves (INT)",
        item_class: "Gloves",
        base_type: "Sirenscale Gloves",
        props: "Energy Shield: 210 (augmented)\nSockets: S S",
        implicit: None,
        mods: &[
            "+42 to maximum Energy Shield",
            "88% increased Energy Shield",
            "+36% to Lightning Resistance",
            "16% increased Rarity of Items found",
        ],
    },
    SlotSample {
        slot_key: "Gloves (STR)",
        item_class: "Gloves",
        base_type: "Titan Mitts",
        props: "Armour: 380 (augmented)\nSockets: S S",
        implicit: None,
        mods: &[
            "+92 to maximum Life",
            "85% increased Armour",
            "+2 to Level of all Melee Skills",
            "12% increased Attack Speed",
        ],
    },
    SlotSample {
        slot_key: "Gloves (STR/INT)",
        item_class: "Gloves",
        base_type: "Intricate Gloves",
        props: "Armour: 150 (augmented)\nEnergy Shield: 115 (augmented)\nSockets: S S",
        implicit: None,
        mods: &[
            "+32 to maximum Energy Shield",
            "80% increased Armour and Energy Shield",
            "+38% to Fire Resistance",
        ],
    },
    SlotSample {
        slot_key: "Gloves (DEX/INT)",
        item_class: "Gloves",
        base_type: "Gauze Wraps",
        props: "Evasion Rating: 150 (augmented)\nEnergy Shield: 115 (augmented)\nSockets: S S",
        implicit: None,
        mods: &[
            "+30 to maximum Energy Shield",
            "82% increased Evasion and Energy Shield",
            "+39% to Cold Resistance",
        ],
    },
    SlotSample {
        slot_key: "Boots (INT)",
        item_class: "Boots",
        base_type: "Sekhema Sandals",
        props: "Energy Shield: 235 (augmented)\nSockets: S S",
        implicit: None,
        mods: &[
            "35% increased Movement Speed",
            "+45 to maximum Energy Shield",
            "90% increased Energy Shield",
            "+42% to Fire Resistance",
        ],
    },
    SlotSample {
        slot_key: "Focus",
        item_class: "Foci",
        base_type: "Tasalian Focus",
        props: "Energy Shield: 360 (augmented)\nSockets: S",
        implicit: None,
        mods: &[
            "+64 to maximum Energy Shield",
            "94% increased Energy Shield",
            "+1 to Level of all Spell Skills",
            "20% increased Cast Speed",
        ],
    },
    SlotSample {
        slot_key: "Belt",
        item_class: "Belts",
        base_type: "Heavy Belt",
        props: "Charm Slots: 3",
        implicit: Some("+28 to Strength (implicit)"),
        mods: &[
            "+115 to maximum Life",
            "+40% to Fire Resistance",
            "+21% to Chaos Resistance",
        ],
    },
    SlotSample {
        slot_key: "Ring",
        item_class: "Rings",
        base_type: "Amethyst Ring",
        props: "",
        implicit: Some("+13% to Chaos Resistance (implicit)"),
        mods: &[
            "+88 to maximum Life",
            "+42 to maximum Energy Shield",
            "+41% to Cold Resistance",
            "17% increased Rarity of Items found",
        ],
    },
    SlotSample {
        slot_key: "Amulet",
        item_class: "Amulets",
        base_type: "Solar Amulet",
        props: "",
        implicit: Some("+15 to Spirit (implicit)"),
        mods: &[
            "+46 to Spirit",
            "45% increased maximum Energy Shield",
            "+3 to Level of all Minion Skills",
            "+38% to Lightning Resistance",
        ],
    },
    SlotSample {
        slot_key: "Sceptre",
        item_class: "Sceptres",
        base_type: "Rattling Sceptre",
        props: "Spirit: 165 (augmented)",
        implicit: None,
        mods: &[
            "+4 to Level of all Minion Skills",
            "52% increased Spirit",
            "Allies in your Presence have 18% increased Attack Speed",
            "+28 to Intelligence",
        ],
    },
    SlotSample {
        slot_key: "Wand",
        item_class: "Wands",
        base_type: "Siphoning Wand",
        props: "",
        implicit: None,
        mods: &[
            "+4 to Level of all Lightning Spell Skills",
            "110% increased Spell Damage",
            "26% increased Cast Speed",
            "+34% to Critical Damage Bonus for Spells",
        ],
    },
    SlotSample {
        slot_key: "Two-Hand Sword",
        item_class: "Two Hand Swords",
        base_type: "Holy Longsword",
        props: "Physical Damage: 240-410 (augmented)\nCritical Hit Chance: 5.00%\nAttacks per Second: 1.40\nSockets: S S",
        implicit: None,
        mods: &[
            "155% increased Physical Damage",
            "Adds 35 to 68 Physical Damage",
            "+4 to Level of all Melee Skills",
            "20% increased Attack Speed",
        ],
    },
    SlotSample {
        slot_key: "Crossbow",
        item_class: "Crossbows",
        base_type: "Bombard Crossbow",
        props: "Physical Damage: 180-340 (augmented)\nCritical Hit Chance: 5.00%\nAttacks per Second: 1.65\nSockets: S S",
        implicit: None,
        mods: &[
            "140% increased Physical Damage",
            "Adds 28 to 55 Physical Damage",
            "+5 to Level of all Projectile Skills",
            "18% increased Attack Speed",
        ],
    },
    SlotSample {
        slot_key: "Bow",
        item_class: "Bows",
        base_type: "Dualstring Bow",
        props: "Physical Damage: 150-290 (augmented)\nCritical Hit Chance: 5.00%\nAttacks per Second: 1.45\nSockets: S S",
        implicit: None,
        mods: &[
            "145% increased Physical Damage",
            "Adds 24 to 48 Physical Damage",
            "+4 to Level of all Projectile Skills",
            "16% increased Attack Speed",
        ],
    },
    SlotSample {
        slot_key: "Quarterstaff",
        item_class: "Quarterstaves",
        base_type: "Gothic Quarterstaff",
        props: "Physical Damage: 210-370 (augmented)\nCritical Hit Chance: 11.50%\nAttacks per Second: 1.50\nSockets: S S",
        implicit: None,
        mods: &[
            "150% increased Physical Damage",
            "Adds 30 to 60 Physical Damage",
            "+4 to Level of all Melee Skills",
            "18% increased Attack Speed",
        ],
    },
    SlotSample {
        slot_key: "Quiver",
        item_class: "Quivers",
        base_type: "Visceral Quiver",
        props: "",
        implicit: Some("25% increased Critical Hit Chance for Attacks (implicit)"),
        mods: &[
            "Adds 18 to 32 Physical Damage to Attacks",
            "42% increased Damage with Bow Skills",
            "+2 to Level of all Projectile Skills",
            "12% increased Attack Speed",
        ],
    },
    SlotSample {
        slot_key: "Sapphire Jewel",
        item_class: "Jewels",
        base_type: "Sapphire Jewel",
        props: "",
        implicit: None,
        mods: &[
            "15% increased maximum Energy Shield",
            "14% increased Spell Damage",
            "6% increased Cast Speed",
        ],
    },
];

fn build_item_text(
    sample: &SlotSample,
    rarity: &str,
    ilvl: u8,
    extra_mod: Option<&str>,
    footer: Option<&str>,
) -> String {
    let mut s = format!("Item Class: {}\nRarity: {rarity}\n", sample.item_class);
    if rarity == "Rare" {
        s.push_str("Fuzz Relic\n");
    }
    s.push_str(sample.base_type);
    s.push('\n');
    if !sample.props.is_empty() {
        s.push_str("--------\n");
        s.push_str(sample.props);
        s.push('\n');
    }
    s.push_str("--------\n");
    s.push_str(&format!("Item Level: {ilvl}\n"));
    if let Some(imp) = sample.implicit {
        s.push_str("--------\n");
        s.push_str(imp);
        s.push('\n');
    }
    if rarity != "Normal" {
        s.push_str("--------\n");
        let count = if rarity == "Magic" {
            sample.mods.len().min(2)
        } else {
            sample.mods.len()
        };
        for m in &sample.mods[..count] {
            s.push_str(m);
            s.push('\n');
        }
        if let Some(em) = extra_mod {
            s.push_str(em);
            s.push('\n');
        }
    }
    if let Some(ft) = footer {
        s.push_str("--------\n");
        s.push_str(ft);
        s.push('\n');
    }
    s
}

#[test]
fn fuzz_all_19_slots_and_special_states_invariants_and_determinism() {
    let pdb = load_fuzz_poe2db();
    let pr = default_test_prices();
    let val = DeterministicTestValuator;
    let mut pools_cache: HashMap<(String, u8), ModPools> = HashMap::new();
    let mut actions = Vec::with_capacity(64);
    let mut pbuf = Vec::with_capacity(64);
    let mut pbuf2 = Vec::with_capacity(64);
    let mut trans = Vec::with_capacity(64);

    // 1. Sweep ALL 19 supported slots across Rare i82, i64, Corrupted, Fractured, Desecrated, Magic, Normal
    type FuzzVariant<'a> = (&'a str, &'a str, u8, Option<&'a str>, Option<&'a str>);
    for sample in ALL_19_SLOTS {
        let variants: &[FuzzVariant<'_>] = &[
            ("rare_i82", "Rare", 82, None, None),
            ("rare_i64", "Rare", 64, None, None),
            ("corrupted", "Rare", 82, None, Some("Corrupted")),
            ("magic", "Magic", 82, None, None),
            ("normal", "Normal", 82, None, None),
            (
                "desec_3mod",
                "Rare",
                82,
                Some("+14% to Fire and Chaos Resistances (desecrated)"),
                None,
            ),
        ];

        for &(vname, rarity, ilvl, extra_mod, footer) in variants {
            let txt = build_item_text(sample, rarity, ilvl, extra_mod, footer);
            let parsed = parse_poe2_item(&txt, &pdb)
                .unwrap_or_else(|e| panic!("failed to parse {} ({vname}): {e}", sample.slot_key));
            let (st, meta) = state_from_parsed(&parsed);

            let pools = pools_cache
                .entry((parsed.slot_key.clone(), meta.ilvl))
                .or_insert_with(|| pdb.build_mod_pools(&parsed.slot_key, meta.ilvl).0);

            actions.clear();
            legal_actions_with_pools(&st, &meta, &pr, Some(pools), &mut actions);
            let tag = format!("{}::{vname}", sample.slot_key);
            assert_legal_actions_invariants(&tag, &st, &meta, &pr, pools, &actions);

            // Verify every legal action's transitions have finite, normalized probabilities in (0, 1]
            for act in actions.iter().take(16) {
                transitions(&st, act, &meta, pools, &mut pbuf, &mut pbuf2, &mut trans);
                if !trans.is_empty() {
                    let sum: f64 = trans.iter().map(|(p, _)| *p).sum();
                    assert!(
                        sum.is_finite() && sum > 0.0 && (sum - 1.0).abs() < 0.02,
                        "[{tag}] action kind={} has invalid transition prob sum={sum}",
                        act.kind
                    );
                    for &(p, _) in &trans {
                        assert!(
                            p.is_finite() && (0.0..=1.0001).contains(&p),
                            "[{tag}] action kind={} has bad branch prob={p}",
                            act.kind
                        );
                    }
                }
            }

            // Depth-2 Expectimax solve + bit-exact determinism check on rare_i82 & rare_i64
            if matches!(vname, "rare_i82" | "rare_i64" | "corrupted") {
                let out1 = run_expectimax_with_valuator(st, meta, &pr, pools, &val, 2);
                let out2 = run_expectimax_with_valuator(st, meta, &pr, pools, &val, 2);
                assert!(
                    out1.current_value_d.is_finite() && out1.current_value_d >= 0.0,
                    "[{tag}] non-finite current_value_d={}",
                    out1.current_value_d
                );
                assert_eq!(
                    out1.current_value_d.to_bits(),
                    out2.current_value_d.to_bits(),
                    "[{tag}] current_value_d must be bit-exact deterministic"
                );
                assert_eq!(
                    out1.ranked_lines.len(),
                    out2.ranked_lines.len(),
                    "[{tag}] ranked move count must be deterministic"
                );
                for (r1, r2) in out1.ranked_lines.iter().zip(out2.ranked_lines.iter()) {
                    assert!(
                        r1.ev_d.is_finite() && r1.cost_d.is_finite() && r1.gain_d.is_finite(),
                        "[{tag}] non-finite ranked move: {:?}",
                        r1.action
                    );
                    assert_eq!(r1.action, r2.action, "[{tag}] move order drift");
                    assert_eq!(
                        r1.ev_d.to_bits(),
                        r2.ev_d.to_bits(),
                        "[{tag}] move EV must be bit-exact deterministic"
                    );
                }
            }
        }
    }

    // 2. Special PoE2 1.0 items: Lament Amulet (2P/3S), Breach Ring (40%->60%), Fractured 3S Body Armour
    let lament_txt = "\
Item Class: Amulets
Rarity: Rare
Lament Test
Lament Amulet
--------
Item Level: 82
--------
-1 Prefix Modifier allowed (implicit)
--------
+45 to Spirit
42% increased maximum Energy Shield
+3 to Level of all Minion Skills
+38% to Fire Resistance";
    let parsed_lam = parse_poe2_item(lament_txt, &pdb).expect("parse Lament Amulet");
    let (st_lam, meta_lam) = state_from_parsed(&parsed_lam);
    assert_eq!(meta_lam.max_ps(), (2, 3));
    assert_eq!(st_lam.open_ps_for(&meta_lam), (0, 1));
    let pools_am = pdb.build_mod_pools("Amulet", 82).0;
    actions.clear();
    legal_actions_with_pools(&st_lam, &meta_lam, &pr, Some(&pools_am), &mut actions);
    assert_legal_actions_invariants("LamentAmulet", &st_lam, &meta_lam, &pr, &pools_am, &actions);

    let breach_txt = "\
Item Class: Rings
Rarity: Rare
Breach Test
Breach Ring
--------
Quality: +40% (augmented)
--------
Item Level: 82
--------
Maximum Quality is 40% (implicit)
--------
+95 to maximum Life
Adds 18 to 32 Fire Damage to Attacks
+40% to Fire Resistance
+21% to Chaos Resistance
10% increased Attack Speed";
    let parsed_br = parse_poe2_item(breach_txt, &pdb).expect("parse Breach Ring");
    let (st_br, meta_br) = state_from_parsed(&parsed_br);
    assert!(meta_br.is_breach_ring);
    let pools_rg = pdb.build_mod_pools("Ring", 82).0;
    actions.clear();
    legal_actions_with_pools(&st_br, &meta_br, &pr, Some(&pools_rg), &mut actions);
    assert_legal_actions_invariants("BreachRing", &st_br, &meta_br, &pr, &pools_rg, &actions);

    // 3. Full `CraftSolverEngine::solve_item` sanity across Fractured + 3S + Desecrated
    let mut engine = CraftSolverEngine::load_optional(None, None);
    let frac_body = "\
Item Class: Body Armours
Rarity: Rare
Fractured Robe
Vile Robe
--------
Quality: +20% (augmented)
Energy Shield: 920 (augmented)
Sockets: S S S
--------
Item Level: 82
--------
+95 to maximum Energy Shield (fractured)
102% increased Energy Shield
+45 to Spirit
+40% to Fire Resistance
+14% to Cold and Chaos Resistances (desecrated)
--------
Fractured Item";
    let rep1 = engine.solve_item(frac_body, 2, false).expect("solve frac_body 1");
    let rep2 = engine.solve_item(frac_body, 2, false).expect("solve frac_body 2");
    assert!(rep1.current_value_d.is_finite());
    assert_eq!(rep1.ranked_lines.len(), rep2.ranked_lines.len());
    for (a, b) in rep1.ranked_lines.iter().zip(rep2.ranked_lines.iter()) {
        assert!(a.ev_d.is_finite() && a.cost_d.is_finite() && a.gain_d.is_finite());
        assert_eq!(a.ev_d.to_bits(), b.ev_d.to_bits());
    }
}

#[test]
fn wave_g2_fix1_fix2_fix3_fix4_fix9_core_regressions() {
    let pdb = load_fuzz_poe2db();
    let pr = default_test_prices();
    let pools_boots = pdb.build_mod_pools("Boots (INT)", 82).0;
    let mut pbuf = Vec::new();
    let mut pbuf2 = Vec::new();
    let mut out = Vec::new();

    // Fix 1: `astrid_socketed` preserved across Forgemark Reveal, 2x Forgemark, and `abstract_state`
    let st_astrid = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_DEAD_P, 4, 20, 0, 0),
        pack_mod(0, FAM_GOOD_MANA, 5, 18, 25, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ])
    .with_astrid_socketed();
    let meta_boots = ItemMeta {
        slot_id: SLOT_BOOTS,
        ilvl: 82,
        sockets: 2,
        base_es: 68,
        ..ItemMeta::default()
    };

    // 1a. abstract_state preserves astrid_socketed
    let abs = abstract_state(&st_astrid);
    assert!(
        abs.astrid_socketed,
        "abstract_state MUST preserve astrid_socketed"
    );

    // 1b. 2x Forgemark (ForgemarkStacked2) preserves astrid_socketed on every outcome
    let mut legal_boots = Vec::new();
    legal_actions_with_pools(&st_astrid, &meta_boots, &pr, Some(&pools_boots), &mut legal_boots);
    let act_2x = legal_boots
        .iter()
        .copied()
        .find(|a| a.kind == ACT_HIDE_2X_P)
        .unwrap_or(Action {
            kind: ACT_HIDE_2X_P,
            grade_perfect: false,
            target_idx: (1 << 3) | 2,
            cost_d: 0.8,
        });
    transitions(
        &st_astrid,
        &act_2x,
        &meta_boots,
        &pools_boots,
        &mut pbuf,
        &mut pbuf2,
        &mut out,
    );
    assert!(!out.is_empty(), "2x Forgemark should produce transitions");
    assert!(
        out.iter().all(|(_, ns)| ns.astrid_socketed),
        "ForgemarkStacked2 MUST preserve astrid_socketed on every outcome"
    );

    // 1c. Single Forgemark Reveal preserves astrid_socketed on every outcome
    let st_veiled_astrid = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_HIDE35_VEIL, 0, 65, 0, FLG_FM_VEILED),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ])
    .with_astrid_socketed();
    let act_rev = Action {
        kind: ACT_UNVEIL_FM,
        grade_perfect: false,
        target_idx: -1,
        cost_d: 0.0,
    };
    transitions(
        &st_veiled_astrid,
        &act_rev,
        &meta_boots,
        &pools_boots,
        &mut pbuf,
        &mut pbuf2,
        &mut out,
    );
    assert!(!out.is_empty(), "RevealForgemarks should produce transitions");
    assert!(
        out.iter().all(|(_, ns)| ns.astrid_socketed),
        "apply_forgemark_reveal MUST preserve astrid_socketed on every outcome"
    );

    // Fix 2a: Pure Minion Crit Ring preserves newly rolled Minion Attack & Cast Speed (v <= 4)
    // while still zeroing player Attack Speed (v > 4).
    let root_crit_tok = pack_mod(1, FAM_CRIT_CHANCE, 1, 76, 8, 0);
    let mut meta_mring = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        ..ItemMeta::default()
    };
    meta_mring.root_mod_minion_scores[0] = (root_crit_tok, 80.0);
    let st_min_as = CraftState::from_slice(&[
        root_crit_tok,
        pack_mod(1, FAM_ATK_SPEED, 1, 72, 3, 0), // 15% Minion Attack & Cast Speed (0.2x = 3)
    ]);
    let st_ply_as = CraftState::from_slice(&[
        root_crit_tok,
        pack_mod(1, FAM_ATK_SPEED, 1, 72, 10, 0), // 10% player Attack Speed
    ]);
    let f_min = build_feature_vec(&st_min_as, &meta_mring);
    let f_ply = build_feature_vec(&st_ply_as, &meta_mring);
    assert_eq!(f_min[8], 3.0, "Minion AS (v <= 4) must NOT be zeroed");
    assert_eq!(f_ply[8], 0.0, "Player AS (v > 4) on pure Minion Crit Ring must be zeroed");

    // Fix 3d: Breach Ring + `Essence of the Breach` applies 1.60 / 1.40 (+14.3%) uplift to GBDT features
    let meta_breach = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        is_breach_ring: true,
        actual_quality: 40,
        quality: 40,
        ..ItemMeta::default()
    };
    let st_br_plain = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 70, 100, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 72, 42, 0),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 21, 0),
    ]);
    let st_br_ess = st_br_plain.with_added(pack_mod(0, FAM_CRAFTED_CHASE, 1, 72, 20, FLG_CRAFTED));
    let fv_plain = build_feature_vec(&st_br_plain, &meta_breach);
    let fv_ess = build_feature_vec(&st_br_ess, &meta_breach);
    let expected_ratio = 1.60 / 1.40;
    assert!(
        (fv_ess[3] / fv_plain[3] - expected_ratio).abs() < 1e-6,
        "Breach Ring Life feature must uplift by 1.60/1.40: plain={} ess={}",
        fv_plain[3],
        fv_ess[3]
    );
    assert!(
        (fv_ess[9] / fv_plain[9] - expected_ratio).abs() < 1e-6,
        "Breach Ring Ele Res feature must uplift by 1.60/1.40"
    );
    assert!(
        (fv_ess[10] / fv_plain[10] - expected_ratio).abs() < 1e-6,
        "Breach Ring Chaos Res feature must uplift by 1.60/1.40"
    );

    // Fix 4: `ACT_SOCKET_ASTRID` on a Q20 2S unsocketed weapon properly projects 2 -> 1 Iron Rune
    // (incurring the lost Iron Rune DPS penalty), while a Q20 weapon already filled with non-Iron
    // runes (`filled_rune_sockets == sockets`, `weapon_rune_phys_inc == 0`) clamps at 0 (no -18% bug!).
    let meta_wep_empty_q20 = ItemMeta {
        slot_id: SLOT_SWORD,
        ilvl: 82,
        sockets: 2,
        filled_rune_sockets: 0,
        actual_quality: 20,
        quality: 20,
        base_aps: 1.4,
        base_phys_avg_dmg: 200.0,
        weapon_rune_phys_inc: 0,
        ..ItemMeta::default()
    };
    let st_wep_plain = CraftState::from_slice(&[pack_mod(0, FAM_PHYS_PCT, 1, 75, 100, 0)]);
    let st_wep_astrid = st_wep_plain.with_astrid_socketed();
    let (_, pdps_empty_plain, _) = projected_defences(&st_wep_plain, &meta_wep_empty_q20, false);
    let (_, pdps_empty_astrid, _) = projected_defences(&st_wep_astrid, &meta_wep_empty_q20, false);
    assert!(
        pdps_empty_astrid < pdps_empty_plain,
        "Unsocketed Q20 2S weapon with Astrid socketed MUST incur lost Iron Rune DPS penalty ({pdps_empty_astrid} < {pdps_empty_plain})"
    );

    let meta_wep_non_iron_filled = ItemMeta {
        filled_rune_sockets: 2,
        ..meta_wep_empty_q20
    };
    let (_, pdps_plain, _) = projected_defences(&st_wep_plain, &meta_wep_non_iron_filled, false);
    let (_, pdps_astrid, _) = projected_defences(&st_wep_astrid, &meta_wep_non_iron_filled, false);
    assert_eq!(
        pdps_astrid, pdps_plain,
        "Q20 weapon with all sockets filled by non-Iron runes must clamp rune phys inc at 0 (no -18% bug!)"
    );
    // And on a Q0 phys weapon with 1 socket, Astrid drops projected rune phys from 18% -> 0% (never -18%)
    let meta_wep_1s_q0 = ItemMeta {
        sockets: 1,
        filled_rune_sockets: 0,
        actual_quality: 0,
        quality: 0,
        ..meta_wep_empty_q20
    };
    let (_, pdps_1s_before, _) = projected_defences(&st_wep_plain, &meta_wep_1s_q0, false);
    let (_, pdps_1s_after, _) = projected_defences(&st_wep_astrid, &meta_wep_1s_q0, false);
    assert!(pdps_1s_after < pdps_1s_before && pdps_1s_after == pdps_plain);

    // Fix 9: `eval_terminal_net_with_valuator` deducts 1 fewer Iron Rune when `astrid_socketed == true`
    struct ConstVal(f64);
    impl LeafValuator for ConstVal {
        fn eval_state(&self, _st: &CraftState, _meta: &ItemMeta) -> (f64, f64) {
            (self.0, self.0)
        }
    }
    let meta_2s_empty = ItemMeta {
        slot_id: SLOT_BODY,
        ilvl: 82,
        sockets: 2,
        actual_sockets: 2,
        actual_quality: 20,
        quality: 20,
        base_es: 180,
        actual_rune_es_inc: 0,
        ..ItemMeta::default()
    };
    let mut pr_expensive_rune = pr.clone();
    pr_expensive_rune
        .prices_chaos
        .insert("greater iron rune".to_string(), 50.0); // 2.0d per rune at 25c/d
    let st_no_a = CraftState::from_slice(&[pack_mod(0, FAM_FLAT_ES, 1, 75, 90, 0)]);
    let st_yes_a = st_no_a.with_astrid_socketed();
    let (_, net_no_a) =
        eval_terminal_net_with_valuator(&st_no_a, &meta_2s_empty, &ConstVal(20.0), &pr_expensive_rune);
    let (_, net_yes_a) = eval_terminal_net_with_valuator(
        &st_yes_a,
        &meta_2s_empty,
        &ConstVal(20.0),
        &pr_expensive_rune,
    );
    assert!(
        (net_yes_a - net_no_a - 2.0).abs() < 0.02,
        "astrid_socketed must save 1 Iron Rune (2.0d) in eval_terminal_net_with_valuator: no={net_no_a}, yes={net_yes_a}"
    );
}
