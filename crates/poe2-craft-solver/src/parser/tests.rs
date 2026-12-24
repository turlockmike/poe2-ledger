//! Unit tests for item parsing, state conversion, and visual target highlighting.

use super::*;

#[test]
fn forgemark_target_highlights_t5_crafted_chaos_over_t3_fire_res() {
    let clip = "\
Item Class: Boots
Rarity: Rare
Dusk Spark
Sekhema Sandals
--------
Energy Shield: 209 (augmented)
--------
Requires: Level 80, 108 Int
--------
Sockets: S
--------
Item Level: 80
--------
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
95(92-100)% increased Energy Shield
{ Prefix Modifier \"Virile\" (Tier: 2) — Life }
+127(120-139) to maximum Life
{ Desecrated Prefix Modifier \"Shining\" (Tier: 7) — Energy Shield }
+15(10-17) to maximum Energy Shield
{ Suffix Modifier \"of the Volcano\" (Tier: 3) — Elemental, Fire, Resistance }
+31(31-35)% to Fire Resistance
{ Suffix Modifier \"of the Lightning\" (Tier: 2) — Elemental, Lightning, Resistance }
+40(36-40)% to Lightning Resistance
{ Crafted Suffix Modifier \"of Banishment\" (Tier: 5) — Chaos, Resistance }
+9(8-11)% to Chaos Resistance
";
    let parsed = parse_poe2_item(clip, &crate::poe2db::Poe2Db::empty()).expect("parse Dusk Spark");
    let (_root, meta) = state_from_parsed(&parsed);
    let raw_lines = vec![RawRankedLine {
        action: "Bloodvial of Eldra".into(),
        kind: "ELDRA".into(),
        cost_d: 0.3,
        ev_d: 1.0,
        floor_ev_d: Some(0.5),
        gain_d: 0.7,
        exp_total_spend_d: Some(0.3),
        std_d: Some(0.2),
        outcomes: Vec::new(),
        target_mods: Vec::new(),
        unveil_picks: Vec::new(),
        unveil_pick_hint: None,
    }];
    let (_slots, ranked) = build_visual_plan(&parsed, &meta, &raw_lines, 23.0, 2.0);
    assert_eq!(ranked.len(), 1);
    assert!(
        ranked[0].target_mod_text.contains("Chaos") && ranked[0].target_mod_text.contains("T5"),
        "Bloodvial target highlight must pick T5 Crafted +9% Chaos Res (matching orbs::emit_forgemarks), got: {}",
        ranked[0].target_mod_text
    );
}

#[test]
fn conditional_alloy_and_defensive_crit_essence_never_inflate_offensive_features() {
    // Adaptive Alloy (Gloves) — conditional Runic Ward Attack Speed must NOT map to unconditional AttackSpeed
    let (fam_as, _) = classify_universal_mod(
        1,
        "(10—15)% increased attack speed while missing runic ward",
        "IncreasedAttackSpeed",
        1,
        13,
        "Gloves (STR/INT)",
    );
    assert_eq!(fam_as, "Dead_S", "Adaptive Alloy Runic Ward AS must not map to AttackSpeed");

    // Adaptive Alloy (Weapon/Prefix) — conditional Runic Ward Extra Fire must NOT map to SpellDmg
    let (fam_ef, _) = classify_universal_mod(
        0,
        "gain (21—26)% of damage as extra fire damage while you are missing runic ward",
        "FireDamage",
        1,
        24,
        "Wand",
    );
    assert_eq!(fam_ef, "Dead_P", "Adaptive Alloy Runic Ward extra fire must not map to SpellDmg");

    // Perfect Essence of Seeking (Armour) — defensive reduced crit dmg taken must NOT map to offensive CritMulti
    let (fam_cm, _) = classify_universal_mod(
        1,
        "hits against you have (40—50)% reduced critical damage bonus",
        "ReducedExtraDamageFromCriticals",
        1,
        45,
        "Body Armour (INT)",
    );
    assert_eq!(fam_cm, "Dead_S", "Essence of Seeking defensive crit reduction must not map to CritMulti");

    // Genuine unconditional mods MUST still classify normally
    assert_eq!(
        classify_universal_mod(1, "13% increased attack speed", "IncreasedAttackSpeed", 1, 13, "Gloves (STR/INT)").0,
        "AttackSpeed"
    );
    assert_eq!(
        classify_universal_mod(0, "gain 15% of damage as extra cold damage", "ExtraCold", 1, 15, "Wand").0,
        "SpellDmg"
    );
    assert_eq!(
        classify_universal_mod(1, "+35% to critical damage bonus", "CriticalStrikeMultiplier", 1, 35, "Gloves (STR/INT)").0,
        "CritMulti"
    );
}

#[test]
fn hybrid_skill_level_mod_extracts_skill_clause_not_preceding_stat_value() {
    // Celestial Alloy on Wand: `+(142—188) to maximum Mana+1 to Level of all Spell Skills`
    // Passing midpoint `165` from the Mana clause MUST extract `+1` Spell Skills, NEVER `+165`!
    let (fam, val) = classify_universal_mod(
        0,
        "+(142—188) to maximum mana+1 to level of all spell skills",
        "IncreasedMana",
        1,
        165,
        "Wand",
    );
    assert_eq!(fam, "SpellSkills");
    assert_eq!(val, 1, "hybrid Mana + +1 Spell Skills must extract 1, not Mana midpoint 165");

    // Multi-line hybrid with range `(1—2)`
    let (fam2, val2) = classify_universal_mod(
        0,
        "+(80—100) to maximum life + +(1—2) to level of all minion skills",
        "MinionSkills",
        1,
        90,
        "Sceptre",
    );
    assert_eq!(fam2, "MinionSkills");
    assert!(val2 <= 2, "hybrid Life + +(1-2) Minion Skills must extract <= 2, got {val2}");

    // Pure +5 Spell Skills mod still extracts 5
    let (fam3, val3) = classify_universal_mod(
        0,
        "+5 to level of all spell skills",
        "SpellSkills",
        1,
        5,
        "Wand",
    );
    assert_eq!(fam3, "SpellSkills");
    assert_eq!(val3, 5);
}

#[test]
fn normal_item_implicit_block_never_parsed_as_explicit_prefix() {
    let clip = concat!(
        "Item Class: Two Hand Swords\n",
        "Rarity: Normal\n",
        "Greatsword\n",
        "--------\n",
        "Physical Damage: 58-107\n",
        "Critical Hit Chance: 5.00%\n",
        "Attacks per Second: 1.25\n",
        "--------\n",
        "Requires: Level 72, 163 Str\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Implicit Modifier — Attack }\n",
        "25% increased Melee Strike Range with this weapon\n",
    );
    let parsed = parse_poe2_item(clip, &crate::poe2db::Poe2Db::empty())
        .expect("parse Normal Greatsword");
    assert!(
        parsed.mods.is_empty(),
        "Normal item implicit must NEVER be parsed as an explicit P/S mod, got: {:?}",
        parsed.mods
    );
    assert_eq!(
        parsed.implicits.len(),
        1,
        "Normal Greatsword must preserve its 1 implicit, got: {:?}",
        parsed.implicits
    );
    assert!(parsed.implicits[0].contains("Melee Strike Range"));

    // Also verify plain-fallback non-explicit block guard on a Rare item with an
    // `{ Implicit Modifier }` block and plain explicit mod after `--------`.
    let rare_mixed = concat!(
        "Item Class: Two Hand Swords\n",
        "Rarity: Rare\n",
        "Doom Edge\n",
        "Greatsword\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Implicit Modifier — Attack }\n",
        "25% increased Melee Strike Range with this weapon\n",
        "--------\n",
        "+42% to Fire Resistance\n",
    );
    let parsed_rare = parse_poe2_item(rare_mixed, &crate::poe2db::Poe2Db::empty())
        .expect("parse mixed Rare Greatsword");
    assert_eq!(parsed_rare.implicits.len(), 1);
    assert_eq!(
        parsed_rare.mods.len(),
        1,
        "Only the post-separator explicit Fire Resistance should be parsed, got: {:?}",
        parsed_rare.mods
    );
    assert!(parsed_rare.mods[0].text.contains("Fire Resistance"));
}

#[test]
fn behemoth_grip_3_fractured_suffixes_blocks_horror_and_suppresses_bogus_warning() {
    let behemoth_grip = concat!(
        "Item Class: Gloves\n",
        "Rarity: Rare\n",
        "Behemoth Grip\n",
        "Vaal Gloves\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Energy Shield: 245 (augmented)\n",
        "--------\n",
        "Sockets: S S\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Incandescent\" (Tier: 1) }\n",
        "+48 to maximum Energy Shield\n",
        "{ Prefix Modifier \"Unassailable\" (Tier: 1) }\n",
        "95% increased Energy Shield\n",
        "{ Fractured Suffix Modifier \"of the Walrus\" (Tier: 2) }\n",
        "+33% to Cold Resistance\n",
        "{ Fractured Suffix Modifier \"of the Tempest\" (Tier: 2) }\n",
        "+34% to Lightning Resistance\n",
        "{ Fractured Suffix Modifier \"of the Genius\" (Tier: 2) }\n",
        "+25 to Intelligence\n",
        "--------\n",
        "Fractured Item\n",
    );

    let pdb = crate::poe2db::Poe2Db::empty();
    let parsed = parse_poe2_item(behemoth_grip, &pdb).expect("parse Behemoth Grip");
    assert_eq!(parsed.slot_key, "Gloves (INT)");
    let frac_suffixes = parsed
        .mods
        .iter()
        .filter(|m| m.side == "suffix" && m.fractured)
        .count();
    assert_eq!(frac_suffixes, 3, "all 3 suffixes must parse as fractured");

    let (root, meta) = state_from_parsed(&parsed);
    let prices = SolverPrices::test_fixture()
        .with_price("Essence of Horror", 6.0)
        .with_price("Omen of Dextral Crystallisation", 10.0)
        .with_price("Omen of Sinistral Crystallisation", 6.0);
    let warnings = build_item_warnings(&parsed.slot_key, &root, &meta, 0, 0, &prices, 0);
    assert!(
        !warnings
            .iter()
            .any(|w| w.contains("needs NO Dextral Crystallisation")),
        "3/3 fractured suffixes MUST NOT emit bogus 'needs NO Dextral Crystallisation' warning, got: {warnings:?}"
    );
    assert!(
        warnings.iter().any(|w| w
            == "3/3 Suffixes Fractured — Essence of Horror / Suffix Essences are impossible!"),
        "3/3 fractured suffixes MUST emit explicit fractured-suffix warning, got: {warnings:?}"
    );

    let mut engine = crate::CraftSolverEngine::from_parts(None, pdb.clone(), prices);
    let lm = engine
        .list_legal_moves(behemoth_grip)
        .expect("list_legal_moves on Behemoth Grip");
    assert!(
        !lm.legal_moves
            .iter()
            .any(|m| m.name.to_ascii_lowercase().contains("essence of horror")),
        "Essence of Horror must NOT appear in legal_moves when 3/3 suffixes are fractured: {:?}",
        lm.legal_moves
            .iter()
            .map(|m| m.name.as_str())
            .collect::<Vec<_>>()
    );
    assert!(
        lm.illegal_reasons
            .iter()
            .any(|b| b.category.contains("Essence of Horror")),
        "legal_moves.illegal_reasons should explain why Suffix Essences / Essence of Horror are blocked: {:?}",
        lm.illegal_reasons
    );

    // Symmetric check: 3/3 fractured prefixes emits the prefix fractured warning.
    let frac_prefixes = concat!(
        "Item Class: Gloves\n",
        "Rarity: Rare\n",
        "Stone Hold\n",
        "Vaal Gloves\n",
        "--------\n",
        "Sockets: S S\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Fractured Prefix Modifier \"Incandescent\" (Tier: 1) }\n",
        "+48 to maximum Energy Shield\n",
        "{ Fractured Prefix Modifier \"Unassailable\" (Tier: 1) }\n",
        "95% increased Energy Shield\n",
        "{ Fractured Prefix Modifier \"Seraphim's\" (Tier: 1) }\n",
        "42% increased Energy Shield\n",
        "+30 to Stun Threshold\n",
        "{ Suffix Modifier \"of the Walrus\" (Tier: 2) }\n",
        "+33% to Cold Resistance\n",
        "--------\n",
        "Fractured Item\n",
    );
    let parsed_p = parse_poe2_item(frac_prefixes, &pdb).expect("parse 3x fractured prefix gloves");
    let (root_p, meta_p) = state_from_parsed(&parsed_p);
    let warns_p = build_item_warnings(
        &parsed_p.slot_key,
        &root_p,
        &meta_p,
        0,
        0,
        &SolverPrices::test_fixture(),
        0,
    );
    assert!(
        warns_p
            .iter()
            .any(|w| w == "3/3 Prefixes Fractured — Prefix Essences are impossible!"),
        "3/3 fractured prefixes must emit explicit fractured-prefix warning, got: {warns_p:?}"
    );
}
