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

    let (pools, _) = pdb.build_mod_pools(&parsed.slot_key, meta.ilvl);
    let lm = crate::compute_legal_moves(&parsed, &root, &meta, &prices, &pools);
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

#[test]
fn p0_4_focus_and_shield_eldra_bloodmark_parse_vs_sim_parity_and_buckler_filter() {
    let mut extra = HashMap::new();
    for (slot_key, text) in [
        ("Focus", "Hits against you have 85% reduced Critical Damage Bonus"),
        ("Focus", "25% increased Cooldown Recovery Rate"),
        ("Focus", "+1 to maximum number of Summoned Totems"),
        ("Tower Shield", "+4% to maximum Block chance"),
        ("Tower Shield", "Hits against you have 90% reduced Critical Damage Bonus"),
        ("Buckler", "28% increased Cooldown Recovery Rate"),
        ("Buckler", "+1 to maximum number of Summoned Totems"),
    ] {
        let pm = ParsedMod {
            side: "suffix".into(),
            text: text.into(),
            tier: 1,
            ilvl: 65,
            fractured: true,
            ..Default::default()
        };
        let tok = parsed_mod_to_token(&pm, slot_key, &mut extra);
        assert_eq!(
            tok.fam, FAM_ELDRA_S,
            "Eldra mod `{text}` on `{slot_key}` must parse to FAM_ELDRA_S"
        );
    }

    // Focus Desecrated Prefix "+1 to maximum number of Summoned Totems which cast Spells" must NOT spoof Eldra_S
    let desec_totem = ParsedMod {
        side: "prefix".into(),
        text: "+1 to maximum number of Summoned Totems which cast Spells".into(),
        tier: 1,
        ilvl: 65,
        desecrated: true,
        ..Default::default()
    };
    let tok_desec = parsed_mod_to_token(&desec_totem, "Focus", &mut extra);
    assert_ne!(
        tok_desec.fam, FAM_ELDRA_S,
        "Desecrated Spell Totem prefix must NOT spoof Bloodvial of Eldra FAM_ELDRA_S"
    );

    // Buckler filters out Komaki (`conquerors_karui_mod`) and keeps only Eldra (`conquerors_ezomyte_mod`)
    let json = r#"{
        "Buckler": {
            "bloodmark": [
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "Impale", "tags": ["conquerors_karui_mod"], "str": "(25—40)% Surpassing chance to extract an additional Impale"},
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "AdditionalTotems", "tags": ["conquerors_ezomyte_mod"], "str": "+1 to maximum number of Summoned Totems"},
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "CooldownRecovery", "tags": ["conquerors_ezomyte_mod"], "str": "(20—30)% increased Cooldown Recovery Rate"},
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "MaximumBlockChance", "tags": ["conquerors_ezomyte_mod"], "str": "+(2—4)% to maximum Block chance"},
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "EnemyCriticalMultiplier", "tags": ["conquerors_ezomyte_mod"], "str": "Hits against you have (75—100)% reduced Critical Damage Bonus"},
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "Freeze", "tags": ["conquerors_karui_mod"], "str": "Freeze you inflict can be Consumed +1 times before being removed"}
            ]
        }
    }"#;
    let db = crate::poe2db::Poe2Db::load_from_str(json).expect("load buckler db");
    let caps = db.build_slot_capabilities("Buckler");
    assert_eq!(caps.bloodmark_count, 4, "Buckler must retain only the 4 conquerors_ezomyte_mod Eldra entries");
    assert!(
        caps.bloodmark_outcomes.iter().all(|&(_, t)| mod_fam(t) == FAM_ELDRA_S),
        "All 4 Buckler Eldra entries must map to FAM_ELDRA_S (parse-vs-sim parity)"
    );
}

#[test]
fn p0_6_and_p1_2_p1_6_corrupted_blood_on_hit_alloys_puppet_master_base_classes_and_minion_tag() {
    let mut extra = HashMap::new();

    // P0-6.1: Bloodbound Essence & Essence of the Sanguar must NOT spoof Corrupted Blood Immunity (FAM_DESEC_CB)
    for (sk, text) in [
        ("Bow", "Critical Hits with this weapon inflicts Corrupted Blood onHit equal to 25% of Damage Dealt"),
        ("Wand", "Empowered Spells inflict Corrupted Blood onHit equal to 25% of Damage Dealt"),
    ] {
        let pm = ParsedMod { side: "suffix".into(), text: text.into(), tier: 1, ilvl: 1, crafted: true, ..Default::default() };
        let tok = parsed_mod_to_token(&pm, sk, &mut extra);
        assert_ne!(tok.fam, FAM_DESEC_CB, "`{text}` must NEVER spoof Corrupted Blood Immunity");
    }
    let cb_imm = ParsedMod {
        side: "suffix".into(),
        text: "Corrupted Blood cannot be inflicted on you".into(),
        tier: 1,
        ilvl: 65,
        desecrated: true,
        ..Default::default()
    };
    assert_eq!(parsed_mod_to_token(&cb_imm, "Boots (INT)", &mut extra).fam, FAM_DESEC_CB);

    // P0-6.2: Attack weapon Sovereign Alloy (`FAM_HORROR`, 25%) scales weapon Iron Runes in projected_defences
    let meta_wep = ItemMeta {
        slot_id: SLOT_BOW,
        ilvl: 82,
        sockets: 2,
        actual_quality: 20,
        quality: 20,
        base_aps: 1.4,
        base_phys_avg_dmg: 200.0,
        filled_rune_sockets: 0,
        ..ItemMeta::default()
    };
    let st_plain = CraftState::from_slice(&[pack_mod(0, FAM_PHYS_PCT, 1, 78, 170, 0)]);
    let st_sov = st_plain.with_added(pack_mod(1, FAM_HORROR, 1, 65, 25, FLG_CRAFTED));
    let (dps_plain, _, _) = projected_defences(&st_plain, &meta_wep, false);
    let (dps_sov, _, _) = projected_defences(&st_sov, &meta_wep, false);
    assert!(
        dps_sov > dps_plain,
        "Sovereign Alloy (25% Augment Effect) must increase projected weapon Iron Rune DPS ({dps_sov} > {dps_plain})"
    );

    // P0-6.3: Trap skills, suffix Spirit, multi-line Alloys (extract_number_before), Sceptre Puppet Master / Komaki
    assert_eq!(
        classify_universal_mod(1, "+5 to level of all trap skills", "IncreaseSocketedGemLevel", 1, 5, "Buckler"),
        ("SpellSkills", 5)
    );
    assert_eq!(
        classify_universal_mod(1, "+(10—15) to spirit", "BaseSpirit", 1, 13, "Boots (DEX)"),
        ("Good_Spirit", 13)
    );
    assert_eq!(
        classify_universal_mod(0, "+(327—427) to accuracy rating(5—8)% increased critical hit chance", "CelestialAlloy", 1, 377, "Bow"),
        ("CritChance", 7)
    );
    assert_eq!(
        classify_universal_mod(1, "(15—20)% increased physical damage+(7—10) to all attributes", "TranscendentAlloy", 1, 18, "Bow"),
        ("PhysPct", 18)
    );
    assert_eq!(
        classify_universal_mod(1, "gain (7—11)% of elemental damage as extra cold damage(26—31)% increased cast speed", "TranscendentAlloy", 1, 9, "Focus"),
        ("CastSpeed", 29)
    );
    assert_eq!(
        classify_universal_mod(1, "(20—30)% increased effect of puppet master", "PuppeteerEffect", 1, 25, "Sceptre"),
        ("BowProjDmg", 25)
    );
    assert_eq!(
        classify_universal_mod(1, "+(3—4) maximum stacks of puppet master", "MaximumPuppeteerStacks", 1, 4, "Sceptre"),
        ("BowProjDmg", 40)
    );
    assert_eq!(
        classify_universal_mod(1, "allies in your presence regenerate 3 rage per second if you have gained rage recently", "RageOnHit", 1, 3, "Sceptre"),
        ("BowProjDmg", 36)
    );

    // P1-2: base_items::item_class_for_meta handles Talisman, Claw, Flail
    for (sk, expected_ic) in [
        ("Talisman", "Talismans"),
        ("Claw", "Claws"),
        ("Flail", "Flails"),
    ] {
        let m = ItemMeta {
            slot_id: slot_key_to_id(sk),
            slot_key_idx: slot_key_to_canonical_idx(sk),
            ..ItemMeta::default()
        };
        assert_eq!(crate::base_items::item_class_for_meta(&m), Some(expected_ic));
    }

    // P1-6: poe2db synthesizes CAT_TAG_MINION on Ring/Amulet mods whose text contains "minion"
    let amu_json = r#"{
        "Amulet": {
            "prefix": [],
            "suffix": [
                {
                    "family": "IncreaseSocketedGemLevel",
                    "tags": ["caster", "gem"],
                    "tiers": [
                        {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Minion Skills", "name": "of the Shepherd"},
                        {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Spell Skills", "name": "of the Sorcerer"}
                    ]
                }
            ]
        }
    }"#;
    let amu_db = crate::poe2db::Poe2Db::load_from_str(amu_json).expect("load amu minion tag db");
    let (amu_pools, _) = amu_db.build_mod_pools("Amulet", 82);
    let min_e = amu_pools.s0.iter().find(|e| mod_fam(e.mod_u64) == FAM_MINION).expect("minion suffix entry");
    let spl_e = amu_pools.s0.iter().find(|e| mod_fam(e.mod_u64) == FAM_SPELL_LVL).expect("spell suffix entry");
    assert_ne!(min_e.catalyst_mask & crate::solver::CAT_TAG_MINION, 0, "+3 Minion must get synthesized CAT_TAG_MINION");
    assert_eq!(spl_e.catalyst_mask & crate::solver::CAT_TAG_MINION, 0, "+3 Spell must NOT get CAT_TAG_MINION");
}

#[test]
fn catalyzed_ring_header_quality_inc_pct_scales_empyrean_grip_and_apocalypse_whorl() {
    let ring_db_json = r#"{
      "_meta": {"version": "cat-ring-parser-test"},
      "Ring": {
        "prefix": [
          {"family": "IncreasedMana", "tiers": [
            {"ilvl": 44, "weight": 1000, "weight_known": true, "tags": ["mana"], "str": "+(55—64) to maximum Mana", "name": "Cerulean"}
          ]},
          {"family": "IncreasedAccuracy", "tiers": [
            {"ilvl": 44, "weight": 1000, "weight_known": true, "tags": ["attack"], "str": "+(124—167) to Accuracy Rating", "name": "Consistent"}
          ]},
          {"family": "AddedLightningDamage", "tiers": [
            {"ilvl": 54, "weight": 1000, "weight_known": true, "tags": ["damage","elemental","lightning","attack"], "str": "Adds (1—3) to (48—59) Lightning damage to Attacks", "name": "Discharging"}
          ]}
        ],
        "suffix": [
          {"family": "MinionCriticalStrikeChance", "tiers": [
            {"ilvl": 64, "weight": 500, "weight_known": true, "tags": ["minion","critical"], "str": "Minions have (29—36)% increased Critical Hit Chance", "name": "of Puncturing"}
          ]},
          {"family": "MinionCriticalStrikeMultiplier", "tiers": [
            {"ilvl": 64, "weight": 500, "weight_known": true, "tags": ["minion","critical"], "str": "Minions have (21—25)% increased Critical Damage Bonus", "name": "of Devastation"}
          ]},
          {"family": "LightningResistance", "tiers": [
            {"ilvl": 40, "weight": 1000, "weight_known": true, "tags": ["elemental","lightning","resistance"], "str": "+(26—30)% to Lightning Resistance", "name": "of the Tempest"}
          ]},
          {"family": "Dexterity", "tiers": [
            {"ilvl": 40, "weight": 1000, "weight_known": true, "tags": ["attribute"], "str": "+(21—24) to Dexterity", "name": "of the Panther"}
          ]}
        ],
        "perfect_essence": [
          {"name": "Essence of the Breach", "gen": "prefix", "family": "MaximumQuality", "ilvl": 1, "str": "+20% to Maximum Quality"}
        ],
        "desecrated_prefix": [
          {"family": "AmanamuMinionDamage", "lord": "Amanamu", "ilvl": 65, "weight": 500, "weight_known": false, "str": "Minions deal (15—25)% increased Damage if you've Hit Recently"}
        ],
        "desecrated_suffix": [],
        "bloodmark": []
      }
    }"#;
    let pdb = crate::poe2db::Poe2Db::load_from_str(ring_db_json).expect("load ring db");

    // Live Ctrl+Alt+C paste of Q60% Empyrean Grip (unscaled rolls in text + `— 60% Increased` in headers)
    let empyrean_q60 = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Empyrean Grip\n",
        "Breach Ring\n",
        "--------\n",
        "Quality (Minion Modifiers): +60% (augmented)\n",
        "--------\n",
        "Requires: Level 52\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Implicit Modifier }\n",
        "+20% to Maximum Quality\n",
        "--------\n",
        "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n",
        "+20% to Maximum Quality — Unscalable Value\n",
        "{ Prefix Modifier \"Cerulean\" (Tier: 8) — Mana }\n",
        "+61(55-64) to maximum Mana\n",
        "{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Damage, Minion — 60% Increased }\n",
        "Minions deal 20(15-25)% increased Damage if you've Hit Recently\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical — 60% Increased }\n",
        "Minions have 25(21-25)% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical — 60% Increased }\n",
        "Minions have 34(29-36)% increased Critical Hit Chance\n",
        "{ Suffix Modifier \"of the Tempest\" (Tier: 4) — Elemental, Lightning, Resistance }\n",
        "+28(26-30)% to Lightning Resistance\n",
        "--------\n",
        "Fractured Item\n",
    );
    let parsed_e = parse_poe2_item(empyrean_q60, &pdb).expect("parse Empyrean Grip Q60");
    assert_eq!(parsed_e.quality, 60);
    let m_amanamu = parsed_e.mods.iter().find(|m| m.text.contains("Hit Recently")).unwrap();
    let m_cd = parsed_e.mods.iter().find(|m| m.text.contains("Critical Damage")).unwrap();
    let m_cc = parsed_e.mods.iter().find(|m| m.text.contains("Critical Hit Chance")).unwrap();
    let m_res = parsed_e.mods.iter().find(|m| m.text.contains("Lightning Resistance")).unwrap();
    assert_eq!(m_amanamu.quality_inc_pct, 60);
    assert_eq!(m_cd.quality_inc_pct, 60);
    assert_eq!(m_cc.quality_inc_pct, 60);
    assert_eq!(m_res.quality_inc_pct, 0);

    let (_, meta_e) = state_from_parsed(&parsed_e);
    let cc_val = meta_e
        .root_mod_minion_stats
        .iter()
        .find(|&&(k, _)| k == MINION_KIND_CRIT_CHANCE)
        .map(|&(_, v)| v)
        .unwrap_or(0.0);
    let cd_val = meta_e
        .root_mod_minion_stats
        .iter()
        .find(|&&(k, _)| k == MINION_KIND_CRIT_DAMAGE)
        .map(|&(_, v)| v)
        .unwrap_or(0.0);
    let am_val = meta_e
        .root_mod_minion_stats
        .iter()
        .find(|&&(k, _)| k == MINION_KIND_OTHER)
        .map(|&(_, v)| v)
        .unwrap_or(0.0);
    assert_eq!(cc_val, 54.0, "floor(34 * 1.60) == 54");
    assert_eq!(cd_val, 40.0, "floor(25 * 1.60) == 40");
    assert_eq!(am_val, 32.0, "floor(20 * 1.60) == 32");

    // Live Ctrl+Alt+C paste of Q40% Apocalypse Whorl (`— 40% Increased`)
    let apoc_q40 = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Apocalypse Whorl\n",
        "Prismatic Ring\n",
        "--------\n",
        "Quality (Minion Modifiers): +40% (augmented)\n",
        "--------\n",
        "Item Level: 79\n",
        "--------\n",
        "{ Implicit Modifier — Elemental, Fire, Cold, Lightning, Resistance }\n",
        "+8(7-10)% to all Elemental Resistances\n",
        "--------\n",
        "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n",
        "+20% to Maximum Quality — Unscalable Value\n",
        "{ Prefix Modifier \"Consistent\" (Tier: 4) — Attack }\n",
        "+157(124-167) to Accuracy Rating\n",
        "{ Prefix Modifier \"Discharging\" (Tier: 2) — Damage, Elemental, Lightning, Attack }\n",
        "Adds 2(1-3) to 56(48-59) Lightning damage to Attacks\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical — 40% Increased }\n",
        "Minions have 24(21-25)% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical — 40% Increased }\n",
        "Minions have 33(29-36)% increased Critical Hit Chance\n",
        "{ Desecrated Suffix Modifier \"of the Panther\" (Tier: 4) — Attribute }\n",
        "+21(21-24) to Dexterity\n",
        "--------\n",
        "Fractured Item\n",
    );
    let parsed_a = parse_poe2_item(apoc_q40, &pdb).expect("parse Apocalypse Whorl Q40");
    assert_eq!(parsed_a.quality, 40);
    let (_, meta_a) = state_from_parsed(&parsed_a);
    let a_cc = meta_a
        .root_mod_minion_stats
        .iter()
        .find(|&&(k, _)| k == MINION_KIND_CRIT_CHANCE)
        .map(|&(_, v)| v)
        .unwrap_or(0.0);
    let a_cd = meta_a
        .root_mod_minion_stats
        .iter()
        .find(|&&(k, _)| k == MINION_KIND_CRIT_DAMAGE)
        .map(|&(_, v)| v)
        .unwrap_or(0.0);
    assert_eq!(a_cc, 46.0, "floor(33 * 1.40) == 46");
    assert_eq!(a_cd, 33.0, "floor(24 * 1.40) == 33");
}

#[test]
fn shield_mods_parse_and_preserve_all_tower_and_crest_drivers() {
    let mut extra = HashMap::new();

    // 1. Tower Shield & Crest Shield core defensive / chase mods
    let cases: &[(&str, &str, &str, bool, bool, u8, u16)] = &[
        ("Tower Shield", "prefix", "+263 to Armour", false, false, FAM_FLAT_AR, 263),
        ("Tower Shield", "prefix", "105% increased Armour", false, false, FAM_PCT_AR, 105),
        ("Tower Shield", "prefix", "+190 to maximum Life", false, false, FAM_GOOD_LIFE, 190),
        ("Tower Shield", "prefix", "28% increased Block chance", false, false, FAM_BOW_PROJ_DMG, 28),
        ("Tower Shield", "prefix", "22% increased Block chance", false, true, FAM_BOW_PROJ_DMG, 22), // Essence of Hysteria
        ("Crest Shield", "prefix", "105% increased Armour and Energy Shield", false, false, FAM_PCT_AR_ES, 105),
        ("Tower Shield", "suffix", "8% additional Physical Damage Reduction", false, false, FAM_PHYS_PCT, 8),
        ("Tower Shield", "suffix", "+47% of Armour also applies to Elemental Damage", false, false, FAM_SPELL_DMG, 47),
        ("Tower Shield", "suffix", "+28% of Armour also applies to Chaos Damage", true, false, FAM_SPELL_DMG, 28),
        ("Tower Shield", "suffix", "+3% to Maximum Fire Resistance", false, false, FAM_GOOD_RES_T1, 45),
        ("Tower Shield", "suffix", "+3% to Maximum Cold Resistance", false, false, FAM_GOOD_RES_T1, 45),
        ("Tower Shield", "suffix", "+3% to Maximum Lightning Resistance", false, false, FAM_GOOD_RES_T1, 45),
        ("Tower Shield", "suffix", "+3% to Maximum Chaos Resistance", false, false, FAM_GOOD_RES_T1, 45),
        ("Tower Shield", "suffix", "+2% to all Maximum Elemental Resistances", false, false, FAM_GOOD_RES_T1, 90),
        ("Tower Shield", "suffix", "+1% to all maximum Resistances", true, false, FAM_GOOD_RES_T1, 60),
        ("Crest Shield", "suffix", "+18% to all Elemental Resistances", false, false, FAM_ALL_RES, 54),
        ("Crest Shield", "suffix", "26% increased Energy Shield Recharge Rate", false, false, FAM_ES_RECHARGE, 26),
        ("Tower Shield", "suffix", "+2% to maximum Block chance", true, false, FAM_BOW_PROJ_DMG, 20), // Desecrated != Eldra
    ];
    for &(slot_key, side, text, desec, crafted, exp_fam, exp_val) in cases {
        let pm = ParsedMod {
            side: side.into(),
            text: text.into(),
            tier: if crafted || desec { 0 } else { 1 },
            ilvl: if crafted { 1 } else { 81 },
            desecrated: desec,
            crafted,
            ..Default::default()
        };
        let tok = parsed_mod_to_token(&pm, slot_key, &mut extra);
        assert_eq!(
            tok.fam, exp_fam,
            "Shield mod `{text}` on `{slot_key}` expected fam {exp_fam}, got {}",
            tok.fam
        );
        assert_eq!(
            tok.val, exp_val,
            "Shield mod `{text}` on `{slot_key}` expected val {exp_val}, got {}",
            tok.val
        );
        assert!(
            mod_is_good_for_slot(tok.pack(), SLOT_SHIELD),
            "Shield mod `{text}` must be recognized as good on SLOT_SHIELD"
        );
    }

    // 2. All 4 PoE2 1.0.1 Bloodvial of Eldra Shield Bloodmarks -> FAM_ELDRA_S
    for slot_key in ["Tower Shield", "Crest Shield"] {
        for text in [
            "+1 to maximum number of Summoned Totems",
            "26% increased Cooldown Recovery Rate",
            "+4% to maximum Block chance",
            "Hits against you have 90% reduced Critical Damage Bonus",
        ] {
            let pm = ParsedMod {
                side: "suffix".into(),
                text: text.into(),
                tier: 1,
                ilvl: 65,
                fractured: true,
                ..Default::default()
            };
            let tok = parsed_mod_to_token(&pm, slot_key, &mut extra);
            assert_eq!(
                tok.fam, FAM_ELDRA_S,
                "Eldra Shield Bloodmark `{text}` on `{slot_key}` must parse to FAM_ELDRA_S"
            );
        }
    }

    // 3. Full Ctrl+C parse of Tower Shield & Crest Shield (including hybrid AR+ES flat prefix & Max Res Void Flux guard)
    let pdb = crate::poe2db::Poe2Db::default();
    let tawhoan = concat!(
        "Item Class: Shields\n",
        "Rarity: Rare\n",
        "Bastion Wall\n",
        "Tawhoan Tower Shield\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Block chance: 26%\n",
        "Armour: 1450 (augmented)\n",
        "--------\n",
        "Sockets: S S\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "+255 to Armour\n",
        "104% increased Armour\n",
        "+188 to maximum Life\n",
        "8% additional Physical Damage Reduction\n",
        "+46% of Armour also applies to Elemental Damage\n",
        "+3% to Maximum Fire Resistance\n",
    );
    let parsed_t = parse_poe2_item(tawhoan, &pdb).expect("parse Tawhoan Tower Shield");
    assert_eq!(parsed_t.slot_key, "Tower Shield");
    assert_eq!(parsed_t.sockets, 2);
    let (st_t, meta_t) = state_from_parsed(&parsed_t);
    assert_eq!(meta_t.slot_id, SLOT_SHIELD);
    assert!(meta_t.base_ar > 0 && meta_t.base_es == 0 && meta_t.base_ev == 0);
    assert_eq!(
        meta_t.explicit_ele_mask, 0,
        "+3% to Maximum Fire Resistance must NOT mark Fire Resistance as Void-Flux-eligible"
    );
    let (_, _, proj_ar) = projected_defences(&st_t, &meta_t, false);
    assert!(proj_ar >= 1400, "Tawhoan 2S projected AR should be >= 1400, got {proj_ar}");

    let crest = concat!(
        "Item Class: Shields\n",
        "Rarity: Rare\n",
        "Aegis Ward\n",
        "Blacksteel Crest Shield\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Block chance: 25%\n",
        "Armour: 680 (augmented)\n",
        "Energy Shield: 195 (augmented)\n",
        "--------\n",
        "Sockets: S S\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "+138 to Armour\n",
        "+39 to maximum Energy Shield\n",
        "104% increased Armour and Energy Shield\n",
        "+182 to maximum Life\n",
        "+2% to all Maximum Elemental Resistances\n",
        "+28% of Armour also applies to Chaos Damage\n",
    );
    let parsed_c = parse_poe2_item(crest, &pdb).expect("parse Blacksteel Crest Shield");
    assert_eq!(parsed_c.slot_key, "Crest Shield");
    let (st_c, meta_c) = state_from_parsed(&parsed_c);
    assert!(meta_c.base_ar > 0 && meta_c.base_es > 0 && meta_c.base_ev == 0);
    let (proj_es_c, _, proj_ar_c) = projected_defences(&st_c, &meta_c, false);
    assert!(proj_ar_c >= 700 && proj_es_c >= 200, "Crest Shield projected AR={proj_ar_c}, ES={proj_es_c}");
}

#[test]
fn transcendent_alloy_focus_does_not_double_count_cast_speed() {
    let pdb = crate::poe2db::Poe2Db::empty();
    let txt = concat!(
        "Item Class: Foci\n",
        "Rarity: Rare\n",
        "Honour Spell\n",
        "Sacred Focus\n",
        "--------\n",
        "Energy Shield: 188 (augmented)\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Fractured Prefix Modifier \"Dazzling\" (Tier: 3) — Energy Shield }\n",
        "+67(61-73) to maximum Energy Shield\n",
        "{ Crafted Suffix Modifier \"of the Stars\" (Tier: 1) }\n",
        "Gain 10(7-11)% of Elemental Damage as Extra Cold Damage\n",
        "28(26-31)% increased Cast Speed\n",
    );
    let parsed = parse_poe2_item(txt, &pdb).expect("parse Honour Spell with Transcendent Alloy");
    let (st, meta) = state_from_parsed(&parsed);
    let cast_spd_tok: u16 = (0..(st.len as usize))
        .filter(|&i| crate::state::mod_fam(st.mods[i]) == crate::state::FAM_CAST_SPEED)
        .map(|i| crate::state::mod_val(st.mods[i]))
        .sum();
    let total_cast_spd = (cast_spd_tok as f64) + meta.extra_bonus[7];
    assert!(
        (total_cast_spd - 28.0).abs() < 1e-6,
        "28% Cast Speed on 2-line Transcendent Alloy 'of the Stars' must NOT double-count into extra_bonus[7] (got {})",
        total_cast_spd
    );
}

#[test]
fn plague_veil_merged_hybrid_life_does_not_inflate_projected_es() {
    // Regression for live 2S Vile Robe "Plague Veil" (400 observed ES, 134% ES, Pope's merged
    // hybrid displaying only "+154 to maximum Life", Rotund merged placeholder):
    // Previously `classify_universal_mod` returned `("BaseLocalDefencesAndLife", 154)` and
    // `projected_defences` added `+154% ES`, inflating 554 ES -> 870 ES -> 24.68d!
    let pdb = crate::poe2db::Poe2Db::empty();
    let txt = concat!(
        "Item Class: Body Armours\n",
        "Rarity: Rare\n",
        "Plague Veil\n",
        "Vile Robe\n",
        "--------\n",
        "Energy Shield: 400 (augmented)\n",
        "--------\n",
        "Sockets: S S\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Unassailable\" (Tier: 2) }\n",
        "134% increased Energy Shield\n",
        "{ Prefix Modifier \"Pope's\" (Tier: 1) }\n",
        "+154 to maximum Life\n",
        "{ Suffix Modifier \"of Ardour\" (Tier: 2) }\n",
        "21% increased Energy Shield Recharge Rate\n",
        "{ Prefix Modifier \"Rotund\" (Tier: 7) }\n",
        "(merged modifier — value included above)\n",
    );
    let parsed = parse_poe2_item(txt, &pdb).expect("parse Plague Veil");
    let (st, meta) = state_from_parsed(&parsed);
    let proj_es = crate::state::projected_es(&st, &meta, false);
    assert!(
        (520..=590).contains(&proj_es),
        "Plague Veil (400 ES obs, 0 flat ES, 134% ES + 2S Greater Iron + Q20) must project ~554 ES, NEVER 870 ES (got {proj_es})"
    );
}

#[test]
fn perfect_essence_of_alacrity_mana_cost_efficiency_never_spoofs_eldra() {
    // Regression for live Focus "Woe Emblem": `Perfect Essence of Alacrity` (0.1c) grants
    // `(18-20)% increased Mana Cost Efficiency`, which previously mapped to `FAM_ELDRA_S`
    // and spoofed a 3d-10d `Bloodvial of Eldra` Focus!
    let pdb = crate::poe2db::Poe2Db::empty();
    let txt = concat!(
        "Item Class: Foci\n",
        "Rarity: Rare\n",
        "Woe Emblem\n",
        "Tasalian Focus\n",
        "--------\n",
        "Energy Shield: 329 (augmented)\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Incandescent\" (Tier: 1) }\n",
        "+85 to maximum Energy Shield\n",
        "{ Crafted Suffix Modifier \"of Alacrity\" (Tier: 1) }\n",
        "19% increased Mana Cost Efficiency\n",
    );
    let parsed = parse_poe2_item(txt, &pdb).expect("parse Focus with Alacrity");
    let (st, meta) = state_from_parsed(&parsed);
    for i in 0..(st.len as usize) {
        assert_ne!(
            crate::state::mod_fam(st.mods[i]),
            crate::state::FAM_ELDRA_S,
            "Perfect Essence of Alacrity (19% Mana Cost Efficiency) must NEVER map to FAM_ELDRA_S!"
        );
    }
    assert_eq!(
        meta.extra_bonus[26], 0.0,
        "19% Mana Cost Efficiency must NEVER set Bloodmark extra_bonus[26]!"
    );
}

#[test]
fn poe2_1_0_1_multiline_wrapped_modifiers_under_headers_and_plain_ctrl_c() {
    let pdb = crate::poe2db::Poe2Db::empty();

    // 1. Ctrl+Alt+C with multi-line wrapped Implicit, Desecrated Prefix, Fractured Suffix,
    //    Crafted Suffix (Bloodbound Essence), and a genuine 2-line hybrid Prefix.
    let clip = concat!(
        "Item Class: Sceptres\n",
        "Rarity: Rare\n",
        "Blight Rod\n",
        "Rattling Sceptre\n",
        "--------\n",
        "Spirit: 100\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Implicit Modifier — Minion }\n",
        "Grants Skill: Level 20\n",
        "Skeletal Warriors\n",
        "— Unscalable Value\n",
        "--------\n",
        "{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Damage, Minion }\n",
        "Minions deal 25(15-25)% increased Damage\n",
        "if you've Hit Recently\n",
        "{ Prefix Modifier \"Seraphim's\" (Tier: 1) — Spirit, Mana }\n",
        "35(35-38)% increased Spirit\n",
        "+44(42-45) to maximum Mana\n",
        "{ Fractured Suffix Modifier \"of the Master\" (Tier: 1) — Minion }\n",
        "48(36-50)% Surpassing Chance to gain a Puppet Master stack\n",
        "whenever you use a Command Skill (fractured)\n",
        "{ Suffix Modifier \"of the Warlord\" (Tier: 1) — Minion }\n",
        "Allies in your Presence regenerate 3 Rage per second\n",
        "if you have gained Rage Recently\n",
        "--------\n",
        "Fractured Item\n",
    );
    let parsed = parse_poe2_item(clip, &pdb).expect("parse wrapped multi-line Rattling Sceptre");
    assert_eq!(parsed.slot_key, "Sceptre");
    assert_eq!(
        parsed.implicits,
        vec!["Grants Skill: Level 20 Skeletal Warriors".to_string()],
        "Wrapped implicit must join into 1 entry and drop standalone Unscalable Value"
    );
    assert_eq!(
        parsed.mods.len(),
        4,
        "4 modifiers (wrapped + 2-line hybrid) must produce exactly 4 ParsedMods, got: {:?}",
        parsed.mods
    );
    assert_eq!(
        parsed.mods[0].text,
        "Minions deal 25(15-25)% increased Damage if you've Hit Recently"
    );
    assert!(parsed.mods[0].desecrated);
    assert_eq!(
        parsed.mods[1].text,
        "35(35-38)% increased Spirit + +44(42-45) to maximum Mana",
        "Genuine 2-line hybrid must still join with ` + ` so secondary stat splits cleanly"
    );
    assert_eq!(
        parsed.mods[2].text,
        "48(36-50)% Surpassing Chance to gain a Puppet Master stack whenever you use a Command Skill"
    );
    assert!(parsed.mods[2].fractured);
    assert!(parsed.mods[2].is_good);
    assert_eq!(
        parsed.mods[3].text,
        "Allies in your Presence regenerate 3 Rage per second if you have gained Rage Recently"
    );

    let (st, meta) = state_from_parsed(&parsed);
    assert_eq!(st.len, 4);
    assert_eq!(
        meta.extra_bonus[26], 0.0,
        "Built-in Skeletal Warriors implicit must never spoof Eldra Bloodmark"
    );
    // Verify Puppet Master & Rage/sec both classify as non-dead BowProjDmg suffixes.
    let mut extra = HashMap::new();
    let tok_pm = parsed_mod_to_token(&parsed.mods[2], &parsed.slot_key, &mut extra);
    let tok_rage = parsed_mod_to_token(&parsed.mods[3], &parsed.slot_key, &mut extra);
    assert_eq!(tok_pm.fam, crate::state::FAM_BOW_PROJ_DMG);
    assert_eq!(tok_pm.val, 48);
    assert_eq!(tok_rage.fam, crate::state::FAM_BOW_PROJ_DMG);
    assert_eq!(tok_rage.val, 36);

    // 2. Plain Ctrl+C wrapped lines (including trailing `(fractured)` on continuation line).
    let plain_wrapped = concat!(
        "Item Class: Sceptres\n",
        "Rarity: Rare\n",
        "Blight Rod\n",
        "Rattling Sceptre\n",
        "--------\n",
        "Spirit: 100\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "Grants Skill: Level 20 Skeletal Warriors\n",
        "--------\n",
        "+4 to Level of all Minion Skills\n",
        "45% Surpassing Chance to gain a Puppet Master stack\n",
        "whenever you use a Command Skill (fractured)\n",
        "Allies in your Presence regenerate 3 Rage per second\n",
        "if you have gained Rage Recently\n",
    );
    let parsed_plain = parse_poe2_item(plain_wrapped, &pdb).expect("parse plain wrapped sceptre");
    assert_eq!(
        parsed_plain.mods.len(),
        3,
        "Plain Ctrl+C wrapped mods + built-in Skeletal Warriors must produce exactly 3 explicit mods, got: {:?}",
        parsed_plain.mods
    );
    assert_eq!(parsed_plain.mods[1].side, "suffix");
    assert!(parsed_plain.mods[1].fractured);
    assert_eq!(parsed_plain.mods[2].side, "suffix");
    let tok_plain_pm = parsed_mod_to_token(&parsed_plain.mods[1], "Sceptre", &mut extra);
    assert_eq!(tok_plain_pm.fam, crate::state::FAM_BOW_PROJ_DMG);
    assert_eq!(tok_plain_pm.val, 45);

    // 3. Wrapped conditional Runic Ward suffix must stay joined so it NEVER bypasses the guard!
    let wrapped_alloy = concat!(
        "Item Class: Gloves\n",
        "Rarity: Rare\n",
        "Woe Clasp\n",
        "Vaal Gloves\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Crafted Suffix Modifier \"of Adaptation\" (Tier: 1) }\n",
        "14(10-15)% increased Attack Speed\n",
        "while missing Runic Ward\n",
    );
    let parsed_rw = parse_poe2_item(wrapped_alloy, &pdb).expect("parse wrapped Runic Ward gloves");
    assert_eq!(parsed_rw.mods.len(), 1);
    assert_eq!(
        parsed_rw.mods[0].text,
        "14(10-15)% increased Attack Speed while missing Runic Ward"
    );
    let tok_rw = parsed_mod_to_token(&parsed_rw.mods[0], &parsed_rw.slot_key, &mut extra);
    assert_eq!(
        tok_rw.fam,
        crate::state::FAM_DEAD_S,
        "Wrapped Runic Ward AS must join with space and stay Dead_S, never AttackSpeed!"
    );
}

#[test]
fn poe2_1_0_1_bracketed_markup_stripping_and_classification() {
    assert_eq!(
        strip_poe2_markup("[CorruptedBlood|Corrupted Blood] cannot be inflicted on you"),
        "Corrupted Blood cannot be inflicted on you"
    );
    assert_eq!(
        strip_poe2_markup(
            "Allies in your [Presence] regenerate 3 [Rage] per second if you have gained [Rage] [Recently]"
        ),
        "Allies in your Presence regenerate 3 Rage per second if you have gained Rage Recently"
    );
    assert_eq!(
        strip_poe2_markup("unclosed [bracket stays intact and empty [] stays"),
        "unclosed [bracket stays intact and empty [] stays"
    );

    let pdb = crate::poe2db::Poe2Db::empty();
    let markup_wand = concat!(
        "Item Class: Wands\n",
        "Rarity: Rare\n",
        "Crimson Spire\n",
        "Siphoning Wand\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "Grants Skill: Level 18 [HeartOfIce|Heart of Ice]\n",
        "--------\n",
        "{ Prefix Modifier \"Runic\" (Tier: 1) — Damage, Caster }\n",
        "+5 to Level of all [Spell|Spell Skills]\n",
        "{ Crafted Suffix Modifier \"of the Sanguar\" (Tier: 1) — Damage }\n",
        "[Empowered|Empowered Spells] inflict [CorruptedBlood|Corrupted Blood] onHit\n",
        "equal to 28(20-30)% of Damage Dealt\n",
    );
    let parsed = parse_poe2_item(markup_wand, &pdb).expect("parse markup Wand");
    assert_eq!(
        parsed.mods.len(),
        2,
        "Built-in Heart of Ice with markup must NOT consume an affix slot, got: {:?}",
        parsed.mods
    );
    assert_eq!(parsed.mods[0].text, "+5 to Level of all Spell Skills");
    assert_eq!(
        parsed.mods[1].text,
        "Empowered Spells inflict Corrupted Blood onHit equal to 28(20-30)% of Damage Dealt"
    );

    let mut extra = HashMap::new();
    let tok_lvl = parsed_mod_to_token(&parsed.mods[0], &parsed.slot_key, &mut extra);
    let tok_sang = parsed_mod_to_token(&parsed.mods[1], &parsed.slot_key, &mut extra);
    assert_eq!(tok_lvl.fam, crate::state::FAM_SPELL_LVL);
    assert_eq!(tok_lvl.val, 5);
    assert_eq!(tok_sang.fam, crate::state::FAM_SPELL_DMG);
    assert_eq!(tok_sang.val, 28);
    assert_ne!(tok_sang.fam, crate::state::FAM_DESEC_CB);

    // Direct classify_universal_mod & short_mod_text on raw Trade2 markup strings
    let (fam_bb, val_bb) = classify_universal_mod(
        1,
        "[CriticalHit|Critical Hits] with this weapon inflict [CorruptedBlood|Corrupted Blood] onHit equal to 24(21-27)% of Damage Dealt",
        "CorruptedBloodFromAmbush",
        1,
        24,
        "Trap",
    );
    assert_eq!(fam_bb, "BowProjDmg");
    assert_eq!(val_bb, 24);
    assert!(!short_mod_text("+42 to maximum [EnergyShield|Energy Shield]").contains('['));
}

#[test]
fn poe2_1_0_1_granted_skills_traps_and_enriched_amulets() {
    let pdb = crate::poe2db::Poe2Db::empty();

    // 1. Item Class: Traps with built-in Grants Skill: Level 18 Shrapnel Trap + Bloodbound Essence
    let trap_clip = concat!(
        "Item Class: Traps\n",
        "Rarity: Rare\n",
        "Viper Snare\n",
        "Arsonist's Trap\n",
        "--------\n",
        "Physical Damage: 59-98\n",
        "Critical Hit Chance: 10.00%\n",
        "Attacks per Second: 1.65\n",
        "--------\n",
        "Requires: Level 72, 95 Dex, 95 Int\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "Grants Skill: Level 18 Shrapnel Trap\n",
        "--------\n",
        "{ Prefix Modifier \"Incanter's\" (Tier: 1) — Damage }\n",
        "68(60-74)% increased Trap Damage\n",
        "{ Prefix Modifier \"Trapper's\" (Tier: 1) — Gem }\n",
        "+4 to Level of all Trap Skills\n",
        "{ Crafted Suffix Modifier \"of Bloodbound\" (Tier: 1) }\n",
        "Critical Hits with this weapon inflicts Corrupted Blood onHit\n",
        "equal to 26(21-27)% of Damage Dealt\n",
        "{ Suffix Modifier \"of Nimbleness\" (Tier: 1) }\n",
        "22(19-24)% increased Trap Throwing Speed\n",
    );
    let parsed_trap = parse_poe2_item(trap_clip, &pdb).expect("parse 1.0.1 Arsonist's Trap");
    assert_eq!(parsed_trap.item_class, "Traps");
    assert_eq!(parsed_trap.slot_key, "Trap");
    assert_eq!(parsed_trap.base_type, "Arsonist's Trap");
    assert_eq!(
        parsed_trap.mods.len(),
        4,
        "Built-in Shrapnel Trap must NOT consume a Prefix/Suffix slot, got: {:?}",
        parsed_trap.mods
    );
    let (st_trap, meta_trap) = state_from_parsed(&parsed_trap);
    assert_eq!(meta_trap.slot_id, crate::state::SLOT_WAND);
    assert_eq!(st_trap.len, 4);
    for i in 0..(st_trap.len as usize) {
        let fam = crate::state::mod_fam(st_trap.mods[i]);
        assert!(
            fam != crate::state::FAM_DEAD_P && fam != crate::state::FAM_DEAD_S,
            "All 4 Trap mods must classify to non-dead semantic families, got fam={fam} on mod {}",
            parsed_trap.mods[i].text
        );
    }

    // 2. Built-in Sceptre Malice + Shield Raise Shield implicit must never consume slots or spoof Eldra
    let malice_plain = concat!(
        "Item Class: Sceptres\n",
        "Rarity: Rare\n",
        "Dread Sceptre\n",
        "Omen Sceptre\n",
        "--------\n",
        "Spirit: 100\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "Grants Skill: Level 18 Malice\n",
        "--------\n",
        "+4 to Level of all Minion Skills\n",
    );
    let parsed_malice = parse_poe2_item(malice_plain, &pdb).expect("parse Omen Sceptre");
    assert_eq!(parsed_malice.mods.len(), 1);
    assert!(parsed_malice.mods[0].text.contains("Minion Skills"));

    let shield_raise = concat!(
        "Item Class: Shields\n",
        "Rarity: Rare\n",
        "Iron Wall\n",
        "Tawhoan Tower Shield\n",
        "--------\n",
        "Armour: 620\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Implicit Modifier }\n",
        "Grants Skill: Raise Shield\n",
        "--------\n",
        "{ Prefix Modifier \"Carapaced\" (Tier: 1) }\n",
        "+240 to Armour\n",
    );
    let parsed_shield = parse_poe2_item(shield_raise, &pdb).expect("parse Shield with Raise Shield");
    assert_eq!(parsed_shield.mods.len(), 1);
    let (_, meta_shield) = state_from_parsed(&parsed_shield);
    assert_eq!(
        meta_shield.extra_bonus[26], 0.0,
        "Built-in Grants Skill: Raise Shield implicit must NEVER spoof Eldra Bloodmark extra_bonus[26]"
    );

    // 3. Enriched Crimson Amulet & Enriched Bloodstone Amulet (even with missing Item Class header)
    for (base, imp) in [
        ("Enriched Crimson Amulet", "2.4(1.5-3.0)% of Life Regenerated per second"),
        ("Enriched Bloodstone Amulet", "6(5-7)% increased maximum Life"),
    ] {
        let clip = format!(
            "Item Class: Amulets\n\
             Rarity: Rare\n\
             Soul Torc\n\
             {base}\n\
             --------\n\
             Requires: Level 65\n\
             --------\n\
             Item Level: 82\n\
             --------\n\
             {{ Implicit Modifier — Life }}\n\
             {imp}\n\
             --------\n\
             {{ Prefix Modifier \"Empress'\" (Tier: 1) }}\n\
             +48(47-50) to Spirit\n\
             {{ Suffix Modifier \"of the Overseer\" (Tier: 1) — Minion }}\n\
             +3 to Level of all Minion Skills\n"
        );
        let parsed = parse_poe2_item(&clip, &pdb).expect("parse Enriched Amulet");
        assert_eq!(parsed.base_type, base);
        assert_eq!(parsed.slot_key, "Amulet");
        assert_eq!(parsed.implicits, vec![imp.to_string()]);
        assert_eq!(parsed.mods.len(), 2);
        let (_, meta) = state_from_parsed(&parsed);
        assert_eq!(meta.slot_id, crate::state::SLOT_AMULET);
    }
}

#[test]
fn poe2_1_0_1_greentusk_and_verisium_multiline_unique_and_rare_resilience() {
    let pdb = crate::poe2db::Poe2Db::empty();

    // 1. Ctrl+Alt+C Greentusk Unique with Verisium upgrade, wrapped multi-line clauses, and flavour text
    let greentusk_adv = concat!(
        "Item Class: One Hand Swords\n",
        "Rarity: Unique\n",
        "Greentusk\n",
        "Sabre\n",
        "--------\n",
        "Physical Damage: 42-78 (augmented)\n",
        "Critical Hit Chance: 6.50%\n",
        "Attacks per Second: 1.50\n",
        "--------\n",
        "Requires: Level 65, 110 Str, 110 Dex\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Unique Modifier — Attack }\n",
        "120(100-140)% increased Physical Damage\n",
        "{ Unique Modifier — Companion }\n",
        "[Parry|Parried] Enemies take 30% increased Damage\n",
        "from your Companions and Minions\n",
        "{ Verisium Modifier — Attack }\n",
        "Gain 15(10-20)% of Physical Damage as Extra Chaos Damage\n",
        "while wielding two Swords\n",
        "--------\n",
        "\"The boar does not yield to the spear,\n",
        "nor the hunter to the dark.\"\n",
    );
    let parsed_gt = parse_poe2_item(greentusk_adv, &pdb).expect("parse Ctrl+Alt+C Greentusk");
    assert_eq!(parsed_gt.rarity, "Unique");
    assert_eq!(parsed_gt.name, "Greentusk");
    assert_eq!(parsed_gt.lock_reason.as_deref(), Some("UNIQUE"));
    assert!(
        !parsed_gt.corrupted,
        "Uncorrupted Unique Greentusk must NOT falsely set corrupted=true"
    );
    assert_eq!(
        parsed_gt.mods.len(),
        3,
        "Greentusk must parse 3 joined Unique/Verisium mods and NEVER parse flavour text, got: {:?}",
        parsed_gt.mods
    );
    assert_eq!(
        parsed_gt.mods[1].text,
        "Parried Enemies take 30% increased Damage from your Companions and Minions"
    );
    assert_eq!(
        parsed_gt.mods[2].text,
        "Gain 15(10-20)% of Physical Damage as Extra Chaos Damage while wielding two Swords"
    );
    assert!(parsed_gt.mods[2].crafted);
    assert!(
        !parsed_gt.warnings.iter().any(|w| w.contains("max 6 supported")),
        "Flavour text must never trigger >6 mods warning: {:?}",
        parsed_gt.warnings
    );

    // 2. Plain Ctrl+C Greentusk Unique with wrapped mod + multi-line flavour text after `--------`
    let greentusk_plain = concat!(
        "Item Class: One Hand Swords\n",
        "Rarity: Unique\n",
        "Greentusk\n",
        "Sabre\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "120% increased Physical Damage\n",
        "Parried Enemies take 30% increased Damage\n",
        "from your Companions and Minions\n",
        "--------\n",
        "\"The boar does not yield to the spear,\n",
        "nor the hunter to the dark.\"\n",
    );
    let parsed_gt_plain = parse_poe2_item(greentusk_plain, &pdb).expect("parse plain Greentusk");
    assert_eq!(parsed_gt_plain.lock_reason.as_deref(), Some("UNIQUE"));
    assert_eq!(
        parsed_gt_plain.mods.len(),
        2,
        "Plain Ctrl+C Unique must join wrapped lines and drop post-separator flavour text, got: {:?}",
        parsed_gt_plain.mods
    );
    assert_eq!(
        parsed_gt_plain.mods[1].text,
        "Parried Enemies take 30% increased Damage from your Companions and Minions"
    );

    // 3. Rare item with `{ Verisium Crafted Prefix Modifier ... }` header
    let verisium_rare = concat!(
        "Item Class: Wands\n",
        "Rarity: Rare\n",
        "Aether Branch\n",
        "Attuned Wand\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Verisium Crafted Prefix Modifier \"Celestial\" (Tier: 1) — Mana, Gem }\n",
        "+165(142-188) to maximum Mana\n",
        "+1 to Level of all Spell Skills\n",
    );
    let parsed_ver = parse_poe2_item(verisium_rare, &pdb).expect("parse Verisium Rare Wand");
    assert_eq!(parsed_ver.mods.len(), 1);
    assert!(parsed_ver.mods[0].crafted);
    assert_eq!(parsed_ver.mods[0].side, "prefix");
    let mut extra = HashMap::new();
    let tok_ver = parsed_mod_to_token(&parsed_ver.mods[0], &parsed_ver.slot_key, &mut extra);
    assert_eq!(tok_ver.fam, crate::state::FAM_SPELL_LVL);
    assert_eq!(tok_ver.val, 1);
}

#[test]
fn brimstone_torc_q34_and_storm_whorl_q60_ctrl_alt_c_scaling() {
    let pdb = Poe2Db::empty();

    // 1. Live Ctrl+Alt+C paste of Q34% Brimstone Torc (`— 34% Increased` on `+3 Minion Skills`)
    let brimstone_q34 = concat!(
        "Item Class: Amulets\r\nRarity: Rare\r\nBrimstone Torc\r\nBloodstone Amulet\r\n--------\r\n",
        "Quality (Minion Modifiers): +34% (augmented)\r\n--------\r\nRequires: Level 60\r\n--------\r\n",
        "Item Level: 79\r\n--------\r\n{ Implicit Modifier — Life }\n+35(30-40) to maximum Life\r\n--------\r\n",
        "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n+20% to Maximum Quality — Unscalable Value\r\n",
        "{ Prefix Modifier \"Marchioness'\" (Tier: 2) }\n+45(43-46) to Spirit\r\n",
        "{ Prefix Modifier \"Consistent\" (Tier: 4) — Attack }\n+167(124-167) to Accuracy Rating\r\n",
        "{ Suffix Modifier \"of Stitching\" (Tier: 3) — Life }\n18(16-18)% of Damage taken Recouped as Life\r\n",
        "{ Suffix Modifier \"of the Overseer\" (Tier: 1) — Minion, Gem — 34% Increased }\n+3 to Level of all Minion Skills\r\n",
        "{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 1) — Speed }\n4(3-6)% increased Skill Speed\r\n--------\r\nFractured Item",
    );
    let parsed_bt = parse_poe2_item(brimstone_q34, &pdb).expect("parse Q34 Brimstone Torc");
    assert_eq!(parsed_bt.quality, 34);
    let m_min = parsed_bt
        .mods
        .iter()
        .find(|m| m.text.contains("Minion Skills"))
        .expect("minion skill mod");
    assert_eq!(m_min.quality_inc_pct, 34);
    let (st_bt, meta_bt) = state_from_parsed(&parsed_bt);
    assert_eq!(meta_bt.actual_quality, 34);
    let min_tok_val = (0..(st_bt.len as usize))
        .find_map(|i| {
            let m = st_bt.mods[i];
            (crate::state::mod_fam(m) == crate::state::FAM_MINION)
                .then_some(crate::state::mod_val(m))
        })
        .expect("FAM_MINION token");
    assert_eq!(
        min_tok_val, 4,
        "Q34% Brimstone Torc Ctrl+Alt+C `+3` with `— 34% Increased` MUST scale to +4 (`floor(3 * 1.34)`)"
    );

    // 2. Live Ctrl+Alt+C paste of Q60% Storm Whorl (`— 60% Increased` on 35% CC / 20% CD / 17% Amanamu)
    let storm_q60 = concat!(
        "Item Class: Rings\r\nRarity: Rare\r\nStorm Whorl\r\nBreach Ring\r\n--------\r\n",
        "Quality (Minion Modifiers): +60% (augmented)\r\n--------\r\nRequires: Level 59\r\n--------\r\n",
        "Item Level: 81\r\n--------\r\n{ Implicit Modifier }\n+20% to Maximum Quality\r\n--------\r\n",
        "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n+20% to Maximum Quality — Unscalable Value\r\n",
        "{ Prefix Modifier \"Chalybeous\" (Tier: 4) — Mana }\n+116(105-124) to maximum Mana\r\n",
        "{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Damage, Minion — 60% Increased }\nMinions deal 17(15-25)% increased Damage if you've Hit Recently\r\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical — 60% Increased }\nMinions have 35(29-36)% increased Critical Hit Chance\r\n",
        "{ Suffix Modifier \"of Elimination\" (Tier: 1) — Damage, Minion, Critical — 60% Increased }\nMinions have 20(16-20)% increased Critical Damage Bonus\r\n",
        "{ Suffix Modifier \"of the Phantom\" (Tier: 1) — Attribute }\n+33(31-33) to Dexterity\r\n--------\r\nFractured Item",
    );
    let parsed_sw = parse_poe2_item(storm_q60, &pdb).expect("parse Q60 Storm Whorl");
    assert_eq!(parsed_sw.quality, 60);
    let (_st_sw, meta_sw) = state_from_parsed(&parsed_sw);
    assert_eq!(meta_sw.actual_quality, 60);
    let cc = meta_sw
        .root_mod_minion_stats
        .iter()
        .find_map(|&(k, v)| (k == crate::state::MINION_KIND_CRIT_CHANCE).then_some(v))
        .unwrap_or(0.0);
    let cd = meta_sw
        .root_mod_minion_stats
        .iter()
        .find_map(|&(k, v)| (k == crate::state::MINION_KIND_CRIT_DAMAGE).then_some(v))
        .unwrap_or(0.0);
    assert_eq!(cc, 56.0, "Q60 Storm Whorl 35% CC must scale to floor(35*1.6)=56%");
    assert_eq!(cd, 32.0, "Q60 Storm Whorl 20% CD must scale to floor(20*1.6)=32%");
}

#[test]
fn regression_uncorrupted_unique_not_corrupted_and_zero_ps_slots() {
    let pdb = Poe2Db::empty();
    let pr = SolverPrices::test_fixture();

    let molten_tenet = concat!(
        "Item Class: Belts\n",
        "Rarity: Unique\n",
        "Molten Tenet\n",
        "Plate Belt\n",
        "--------\n",
        "Requires: Level 24\n",
        "--------\n",
        "Item Level: 80\n",
        "--------\n",
        "{ Implicit Modifier — Armour }\n",
        "+175(140-180) to Armour\n",
        "{ Implicit Modifier — Charm }\n",
        "Has 2(1-2) Charm Slots\n",
        "--------\n",
        "{ Unique Modifier — Damage, Physical, Elemental, Fire }\n",
        "Gain 10% of Physical Damage as Extra Fire Damage\n",
        "{ Unique Modifier — Attribute }\n",
        "+20(10-20) to Strength\n",
        "{ Unique Modifier — Elemental, Fire, Resistance }\n",
        "+47(25-50)% to Fire Resistance\n",
        "{ Unique Modifier — Elemental, Fire }\n",
        "+48(25-50)% of Armour also applies to Fire Damage\n",
        "{ Unique Modifier — Elemental, Fire }\n",
        "Enemies in your Presence Gain 10% of their Physical Damage as Extra Fire Damage\n",
        "{ Unique Modifier — Life, Elemental, Fire }\n",
        "10% of Fire Damage prevented Recouped as Life\n",
    );
    let parsed = parse_poe2_item(molten_tenet, &pdb).expect("parse Molten Tenet");
    assert!(!parsed.corrupted, "Uncorrupted Unique MUST have corrupted=false");
    assert_eq!(parsed.lock_reason.as_deref(), Some("UNIQUE"));
    assert_eq!(parsed.mods.len(), 6, "Unique mods preserved for inspection");
    assert!(parsed.prefixes().is_empty(), "Unique mods must not count as Rare prefixes");
    assert!(parsed.suffixes().is_empty(), "Unique mods must not count as Rare suffixes");
    assert_eq!(parsed.max_prefix_suffix_caps(), (0, 0));

    let (st, meta) = state_from_parsed(&parsed);
    assert!(!meta.corrupted, "ItemMeta.corrupted must remain false on uncorrupted Unique");
    assert!(meta.is_unique_item);
    assert!(st.is_unique());
    assert_eq!(st.count_ps(), (0, 0));
    assert_eq!(st.max_ps_for(&meta), (0, 0));

    let (pools, _) = pdb.build_mod_pools(&parsed.slot_key, meta.ilvl);
    let report = crate::compute_legal_moves(&parsed, &st, &meta, &pr, &pools);
    assert!(!report.corrupted);
    assert_eq!((report.prefixes, report.suffixes), (0, 0));
    assert_eq!((report.max_prefixes, report.max_suffixes), (0, 0));
    assert_eq!(report.finishing_cost.total_div, 0.0);
    assert_eq!(report.legal_moves.len(), 1);
    assert_eq!(report.legal_moves[0].kind, "STOP");
    assert!(
        report.legal_moves[0].name.contains("Unique"),
        "Uncorrupted Unique STOP label should mention Unique, got: {}",
        report.legal_moves[0].name
    );

    // Corrupted Unique MUST still set corrupted=true
    let corrupted_unique = format!("{molten_tenet}--------\nCorrupted\n");
    let parsed_c = parse_poe2_item(&corrupted_unique, &pdb).expect("parse Corrupted Unique");
    assert!(parsed_c.corrupted);
    let (_st_c, meta_c) = state_from_parsed(&parsed_c);
    assert!(meta_c.corrupted);
}

#[test]
fn regression_magic_cap_1p1s_jewel_socket_gloves_labels_and_normal_exceptional_mace() {
    let pdb = Poe2Db::empty();
    let pr = SolverPrices::test_fixture();

    // 1. Magic Helmet (`07_Helmet_INT.txt`): 1P/1S cap in both legal_moves and build_visual_plan
    let magic_helm = concat!(
        "Item Class: Helmets\n",
        "Rarity: Magic\n",
        "Ancestral Tiara of the Lightning\n",
        "--------\n",
        "Energy Shield: 109\n",
        "--------\n",
        "Item Level: 80\n",
        "--------\n",
        "{ Suffix Modifier \"of the Lightning\" (Tier: 2) — Elemental, Lightning, Resistance }\n",
        "+39(36-40)% to Lightning Resistance\n",
    );
    let parsed_mh = parse_poe2_item(magic_helm, &pdb).expect("parse Magic Helmet");
    assert_eq!(parsed_mh.max_prefix_suffix_caps(), (1, 1));
    let (st_mh, meta_mh) = state_from_parsed(&parsed_mh);
    assert_eq!(st_mh.max_ps_for(&meta_mh), (1, 1));
    let (pools_mh, _) = pdb.build_mod_pools(&parsed_mh.slot_key, meta_mh.ilvl);
    let rep_mh = crate::compute_legal_moves(&parsed_mh, &st_mh, &meta_mh, &pr, &pools_mh);
    assert_eq!((rep_mh.prefixes, rep_mh.max_prefixes), (0, 1));
    assert_eq!((rep_mh.suffixes, rep_mh.max_suffixes), (1, 1));
    let (vslots_mh, _) = build_visual_plan(&parsed_mh, &meta_mh, &[], pr.effective_cpd(), 2.0);
    assert_eq!(vslots_mh.prefixes.len(), 1);
    assert_eq!(vslots_mh.suffixes.len(), 1);

    // 2. Normal Exceptional Q23% 0S Mace (`03_One_Hand_Mace.txt`): strips "Exceptional ", 0 finishing cost
    let normal_mace = concat!(
        "Item Class: One Hand Maces\n",
        "Rarity: Normal\n",
        "Exceptional Crown Mace\n",
        "--------\n",
        "Quality: +23% (augmented)\n",
        "Physical Damage: 50-103 (augmented)\n",
        "Attacks per Second: 1.35\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Implicit Modifier }\n",
        "23(20-25)% Surpassing chance for Empowered Slams to cause an Aftershock\n",
    );
    let parsed_nm = parse_poe2_item(normal_mace, &pdb).expect("parse Exceptional Crown Mace");
    assert_eq!(parsed_nm.base_type, "Crown Mace");
    let (st_nm, meta_nm) = state_from_parsed(&parsed_nm);
    let fc_nm = crate::state::compute_finishing_cost_for_state(&st_nm, &meta_nm, &pr);
    assert_eq!(
        fc_nm.total_div, 0.0,
        "Normal Q23% 0S base must have 0.0 finishing cost, got {:?}",
        fc_nm
    );

    // 3. Rare STR Gloves with Jewel Socket rune (`08_Gloves_STR.txt`):
    //    - 0 finishing cost (Q20% + Jewel socket destroys Augment sockets)
    //    - `+31 Str` (never `+31 Int`) and `42% Hybrid AR/Life` (never `Hybrid ES/Life`)
    let gloves_str = concat!(
        "Item Class: Gloves\n",
        "Rarity: Rare\n",
        "Vengeance Touch\n",
        "Ornate Mitts\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Armour: 591 (augmented)\n",
        "--------\n",
        "Sockets: S J \n",
        "--------\n",
        "Item Level: 79\n",
        "--------\n",
        "Destroys all Augment Sockets on the item to create a Jewel Socket (rune)\n",
        "--------\n",
        "{ Prefix Modifier \"Crocodile's\" (Tier: 1) — Life, Armour }\n",
        "42(39-42)% increased Armour\n",
        "+44(42-49) to maximum Life\n",
        "{ Prefix Modifier \"Encased\" (Tier: 1) — Armour }\n",
        "+176(160-190) to Armour\n",
        "{ Prefix Modifier \"Shocking\" (Tier: 3) — Damage, Elemental, Lightning, Attack }\n",
        "Adds 2(1-2) to 42(41-47) Lightning damage to Attacks\n",
        "{ Suffix Modifier \"of Exile\" (Tier: 2) — Chaos, Resistance }\n",
        "+23(20-23)% to Chaos Resistance\n",
        "{ Suffix Modifier \"of the Titan\" (Tier: 1) — Attribute }\n",
        "+31(31-33) to Strength\n",
        "{ Suffix Modifier \"of Archaeology\" (Tier: 1) }\n",
        "16(15-18)% increased Rarity of Items found\n",
    );
    let parsed_gl = parse_poe2_item(gloves_str, &pdb).expect("parse Vengeance Touch");
    assert!(parsed_gl.has_jewel_socket_rune);
    let (st_gl, meta_gl) = state_from_parsed(&parsed_gl);
    assert!(meta_gl.has_jewel_socket_rune);
    assert_eq!(meta_gl.sockets, 0, "Jewel socket rune leaves 0 usable Iron Rune sockets");
    let fc_gl = crate::state::compute_finishing_cost_for_state(&st_gl, &meta_gl, &pr);
    assert_eq!(
        fc_gl.total_div, 0.0,
        "Q20% Gloves with Jewel Socket rune must have 0.0 finishing cost, got {:?}",
        fc_gl
    );

    let descs: Vec<String> = (0..(st_gl.len as usize))
        .map(|i| crate::solver::describe_mod_token_for_meta(st_gl.mods[i], &meta_gl))
        .collect();
    assert!(
        descs.iter().any(|d| d == "+31 Str"),
        "Strength mod must describe as `+31 Str` (never `+31 Int`), got: {descs:?}"
    );
    assert!(
        !descs.iter().any(|d| d.contains("Int")),
        "STR Gloves must NEVER label Strength as Int: {descs:?}"
    );
    assert!(
        descs.iter().any(|d| d == "42% Hybrid AR/Life"),
        "Armour+Life hybrid mod must describe as `42% Hybrid AR/Life` (never `Hybrid ES/Life`), got: {descs:?}"
    );
    assert!(
        !descs.iter().any(|d| d.contains("Hybrid ES/")),
        "STR Gloves must NEVER label Hybrid AR/Life as Hybrid ES/Life: {descs:?}"
    );
}

#[test]
fn k44_over_quality_armour_and_weapon_preserved_without_clipping() {
    let pdb = Poe2Db::empty();
    let pr = SolverPrices::test_fixture();

    // 1. 26% Quality Armour (Vaal Armourer's Infuser / Exceptional over-quality)
    let q26_robe = concat!(
        "Item Class: Body Armours\n",
        "Rarity: Rare\n",
        "Vaal Vestment\n",
        "Vile Robe\n",
        "--------\n",
        "Quality: +26% (augmented)\n",
        "Energy Shield: 820 (augmented)\n",
        "--------\n",
        "Sockets: S S\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Resplendent\" (Tier: 1) }\n",
        "+110 to maximum Energy Shield\n",
        "{ Prefix Modifier \"Unfaltering\" (Tier: 1) }\n",
        "105% increased Energy Shield\n",
    );
    let p_robe = parse_poe2_item(q26_robe, &pdb).expect("parse Q26 robe");
    assert_eq!(p_robe.quality, 26, "Q26% Armour must not clip to 20%");
    let (st_robe, meta_robe) = state_from_parsed(&p_robe);
    assert_eq!(meta_robe.actual_quality, 26);
    assert_eq!(meta_robe.quality, 26);
    let fc_robe = crate::state::compute_finishing_cost_for_state(&st_robe, &meta_robe, &pr);
    assert_eq!(
        fc_robe.missing_quality, 0,
        "Q26% Armour must require 0 Armourer's Scraps"
    );
    assert_eq!(fc_robe.quality_cost_div, 0.0);

    // 2. 26% Quality Martial Weapon (Vaal Blacksmith's Infuser / Exceptional over-quality)
    let q26_sword = concat!(
        "Item Class: Two Hand Swords\n",
        "Rarity: Rare\n",
        "Vaal Greatsword\n",
        "Broad Greatsword\n",
        "--------\n",
        "Quality: +26% (augmented)\n",
        "Physical Damage: 350-580 (augmented)\n",
        "Attacks per Second: 1.45 (augmented)\n",
        "--------\n",
        "Sockets: S S\n",
        "--------\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Merciless\" (Tier: 1) }\n",
        "165% increased Physical Damage\n",
        "{ Prefix Modifier \"Flaring\" (Tier: 1) }\n",
        "Adds 38 to 65 Physical Damage\n",
    );
    let p_sw = parse_poe2_item(q26_sword, &pdb).expect("parse Q26 sword");
    assert_eq!(p_sw.quality, 26, "Q26% Martial Weapon must not clip to 20%");
    let (st_sw, meta_sw) = state_from_parsed(&p_sw);
    assert_eq!(meta_sw.actual_quality, 26);
    assert_eq!(meta_sw.quality, 26);
    let fc_sw = crate::state::compute_finishing_cost_for_state(&st_sw, &meta_sw, &pr);
    assert_eq!(
        fc_sw.missing_quality, 0,
        "Q26% Martial Weapon must require 0 Blacksmith's Whetstones"
    );
    assert_eq!(fc_sw.quality_cost_div, 0.0);
}

#[test]
fn implicit_modifier_cap_parsing_handles_all_signed_deltas_and_clipboard_formats() {
    let pdb = Poe2Db::default();

    type CapCase = (&'static str, (u8, u8), (u8, u8));
    let cases: &[CapCase] = &[
        // Ctrl+Alt+C `{ Implicit Modifier }` block: -1 Prefix
        (
            "Item Class: Amulets\nRarity: Rare\nGale Noose\nLament Amulet\n--------\nItem Level: 81\n--------\n{ Implicit Modifier }\n-1 Prefix Modifier allowed\n--------\n{ Prefix Modifier \"Blazing\" (Tier: 4) }\n+54(52-61) to maximum Energy Shield\n{ Prefix Modifier \"Buttressed\" (Tier: 4) }\n30(27-32)% increased Armour\n{ Suffix Modifier \"of the Panther\" (Tier: 4) }\n+24(21-24) to Dexterity\n{ Suffix Modifier \"of the Savant\" (Tier: 2) }\n+30(28-30) to Intelligence\n{ Suffix Modifier \"of Magma\" (Tier: 2) }\n+40(36-40)% to Fire Resistance\n",
            (2, 3),
            (0, 0),
        ),
        // Plain Ctrl+C `(implicit)`: -1 Prefix
        (
            "Item Class: Amulets\nRarity: Rare\nGale Noose\nLament Amulet\n--------\nItem Level: 81\n--------\n-1 Prefix Modifier allowed (implicit)\n--------\n+54 to maximum Energy Shield\n",
            (2, 3),
            (1, 3),
        ),
        // -2 Prefix Modifiers allowed (plural)
        (
            "Item Class: Amulets\nRarity: Rare\nStrict Noose\nGold Amulet\n--------\nItem Level: 81\n--------\n{ Implicit Modifier }\n-2 Prefix Modifiers allowed\n--------\n{ Prefix Modifier \"Blazing\" (Tier: 4) }\n+54(52-61) to maximum Energy Shield\n",
            (1, 3),
            (0, 3),
        ),
        // +1 Prefix Modifier allowed (raises 3 -> 4)
        (
            "Item Class: Amulets\nRarity: Rare\nDeep Noose\nGold Amulet\n--------\nItem Level: 81\n--------\n+1 Prefix Modifier allowed (implicit)\n--------\n+54 to maximum Energy Shield\n",
            (4, 3),
            (3, 3),
        ),
        // -1 Suffix Modifier allowed
        (
            "Item Class: Amulets\nRarity: Rare\nShort Suffix\nGold Amulet\n--------\nItem Level: 81\n--------\n{ Implicit Modifier }\n-1 Suffix Modifier allowed\n--------\n{ Suffix Modifier \"of Magma\" (Tier: 2) }\n+40(36-40)% to Fire Resistance\n{ Suffix Modifier \"of the Savant\" (Tier: 2) }\n+30(28-30) to Intelligence\n",
            (3, 2),
            (3, 0),
        ),
        // -2 Suffix Modifiers allowed (plural, plain Ctrl+C)
        (
            "Item Class: Amulets\nRarity: Rare\nTight Suffix\nGold Amulet\n--------\nItem Level: 81\n--------\n-2 Suffix Modifiers allowed (implicit)\n--------\n",
            (3, 1),
            (3, 1),
        ),
        // +1 Suffix Modifier allowed (Ctrl+Alt+C with range annotation)
        (
            "Item Class: Amulets\nRarity: Rare\nWide Suffix\nGold Amulet\n--------\nItem Level: 81\n--------\n{ Implicit Modifier }\n+1(1-1) Suffix Modifier allowed\n--------\n",
            (3, 4),
            (3, 4),
        ),
    ];

    for (idx, &(txt, exp_max, exp_open)) in cases.iter().enumerate() {
        let parsed = parse_poe2_item(txt, &pdb).expect("parse implicit cap test case");
        assert_eq!(
            parsed.max_prefix_suffix_caps(),
            exp_max,
            "case #{idx}: max_prefix_suffix_caps mismatch"
        );
        let (st, meta) = state_from_parsed(&parsed);
        assert_eq!(meta.max_ps(), exp_max, "case #{idx}: meta.max_ps mismatch");
        assert_eq!(
            st.open_ps_for(&meta),
            exp_open,
            "case #{idx}: st.open_ps_for mismatch"
        );
    }
}
