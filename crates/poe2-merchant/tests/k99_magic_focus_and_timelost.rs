//! Regression tests for:
//! 1. `Time-Lost Jewel` slot separation (`Time-Lost Sapphire`, `Time-Lost Ruby`,
//!    `Time-Lost Emerald`, `Time-Lost Diamond`) so radius passive jewels never pollute regular
//!    `Sapphire Jewel` / `Ruby Jewel` / `Emerald Jewel` pools or valuation curves.
//! 2. `k99` Magic `Unassailable Sacred Focus` (`Magic i81`, T1 `92%` ES): verifies the concrete
//!    craft advisor finds a positive-EV progression move (`Perfect Regal` / `Greater Essence` /
//!    `Orb of Alchemy` / `Perfect Augment`) instead of falsely recommending `STOP`.

#![forbid(unsafe_code)]

use poe2_craft_solver::state::{CAT_JEWEL, slot_category, slot_key_to_id, slot_key_to_short};
use poe2_craft_solver::{Poe2Db, SolverPrices, parse_poe2_item, resolve_slot_key};
use poe2_merchant::craft_advisor::eval::{
    BellmanContext, collect_unique_outcome_texts, compute_policy_continuations,
    score_candidates_with_policy_and_cycles,
};
use poe2_merchant::craft_advisor::moves::{MoveGenMode, generate_candidate_moves_with_mode};
use poe2_merchant::live_comps::slot_key_to_trade2_category;
use poe2_merchant::local_model::{LocalFactorModel, ModelOverridesFile};
use poe2_merchant::v3_pricer::{V3PriceSource, V3PriceVerdict};

#[test]
fn timelost_jewels_resolve_to_distinct_slot_keys_not_regular_jewels() -> Result<(), String> {
    let empty_pdb = Poe2Db::load_from_str("{}")?;

    // Exact PoE2 1.0 clipboard format for a Rare Time-Lost Sapphire (`Maelström Scar`).
    let maelstrom_scar = "\
Item Class: Jewels
Rarity: Rare
Maelström Scar
Time-Lost Sapphire
--------
Item Level: 81
--------
Radius: Medium
--------
Small Passive Skills in Radius also grant 4% increased maximum Energy Shield
Notable Passive Skills in Radius also grant 10% increased Spell Damage
Small Passive Skills in Radius also grant +3 to Intelligence
Notable Passive Skills in Radius also grant 12% increased Critical Hit Chance for Spells
";
    let parsed = parse_poe2_item(maelstrom_scar, &empty_pdb)?;
    assert_eq!(
        parsed.slot_key, "Time-Lost Sapphire",
        "Time-Lost Sapphire must NOT collapse into Sapphire Jewel"
    );
    assert_ne!(parsed.slot_key, "Sapphire Jewel");
    assert_eq!(slot_key_to_short(&parsed.slot_key), "jewel");
    assert_eq!(slot_category(slot_key_to_id(&parsed.slot_key)), CAT_JEWEL);

    // Every Time-Lost variant resolves to its own distinct slot key and maps to short slot "jewel".
    for (base_type, expected_slot) in [
        ("Time-Lost Sapphire", "Time-Lost Sapphire"),
        ("Time-Lost Ruby", "Time-Lost Ruby"),
        ("Time-Lost Emerald", "Time-Lost Emerald"),
        ("Time-Lost Diamond", "Time-Lost Diamond"),
        ("Sapphire", "Sapphire Jewel"),
        ("Sapphire Jewel", "Sapphire Jewel"),
        ("Ruby", "Ruby Jewel"),
        ("Ruby Jewel", "Ruby Jewel"),
        ("Emerald", "Emerald Jewel"),
        ("Emerald Jewel", "Emerald Jewel"),
    ] {
        let resolved = resolve_slot_key("Jewels", base_type, 0, 0, 0);
        assert_eq!(resolved, expected_slot, "base_type={base_type}");
        assert_eq!(slot_key_to_short(&resolved), "jewel", "slot={resolved}");
        assert_eq!(
            slot_category(slot_key_to_id(&resolved)),
            CAT_JEWEL,
            "slot={resolved}"
        );
    }

    // Trade2 category mapper still resolves all Time-Lost variants to `"jewel"`.
    for slot in [
        "Time-Lost Sapphire",
        "Time-Lost Ruby",
        "Time-Lost Emerald",
        "Time-Lost Diamond",
    ] {
        assert_eq!(
            slot_key_to_trade2_category(slot),
            Some("jewel"),
            "{slot} Trade2 category must stay 'jewel'"
        );
    }
    Ok(())
}

fn sacred_focus_pdb() -> Result<Poe2Db, String> {
    let raw = r#"{
      "Focus": {
        "prefix": [
          {"family":"LocalEnergyShieldPct","tags":["defences"],"tiers":[
            {"ilvl":78,"weight":1000,"str":"(88—100)% increased Energy Shield","name":"Unassailable"},
            {"ilvl":62,"weight":1000,"str":"(74—87)% increased Energy Shield","name":"Indomitable"},
            {"ilvl":30,"weight":1000,"str":"(35—50)% increased Energy Shield","name":"Resilient"}
          ]},
          {"family":"LocalEnergyShieldFlat","tags":["defences"],"tiers":[
            {"ilvl":75,"weight":1000,"str":"+(65—80) to maximum Energy Shield","name":"Resplendent"},
            {"ilvl":55,"weight":1000,"str":"+(45—64) to maximum Energy Shield","name":"Incandescent"},
            {"ilvl":20,"weight":1000,"str":"+(15—25) to maximum Energy Shield","name":"Glimmering"}
          ]},
          {"family":"LocalEnergyShieldHybrid","tags":["defences","mana"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"(38—46)% increased Energy Shield\n+(35—44) to maximum Mana","name":"Seraphim's"},
            {"ilvl":48,"weight":1000,"str":"(25—34)% increased Energy Shield\n+(22—30) to maximum Mana","name":"Cherub's"}
          ]},
          {"family":"SpellDamage","tags":["caster","damage"],"tiers":[
            {"ilvl":74,"weight":1000,"str":"(70—84)% increased Spell Damage","name":"Runic"},
            {"ilvl":50,"weight":1000,"str":"(45—59)% increased Spell Damage","name":"Glyphic"}
          ]},
          {"family":"ManaFlat","tags":["mana"],"tiers":[
            {"ilvl":60,"weight":1000,"str":"+(85—105) to maximum Mana","name":"Zaffre"},
            {"ilvl":15,"weight":1000,"str":"+(20—35) to maximum Mana","name":"Beryl"}
          ]}
        ],
        "suffix": [
          {"family":"SpellSkillLevel","tags":["caster","gem"],"tiers":[
            {"ilvl":75,"weight":500,"str":"+2 to Level of all Spell Skills","name":"of the Archmage"},
            {"ilvl":50,"weight":800,"str":"+1 to Level of all Spell Skills","name":"of the Magus"}
          ]},
          {"family":"CastSpeed","tags":["caster","speed"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"(18—22)% increased Cast Speed","name":"of Finesse"},
            {"ilvl":48,"weight":1000,"str":"(11—15)% increased Cast Speed","name":"of Talent"}
          ]},
          {"family":"SpellCritChance","tags":["caster","critical"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"(80—100)% increased Critical Hit Chance for Spells","name":"of Ruin"},
            {"ilvl":48,"weight":1000,"str":"(45—65)% increased Critical Hit Chance for Spells","name":"of Piercing"}
          ]},
          {"family":"FireResistance","tags":["fire","resistance"],"tiers":[
            {"ilvl":72,"weight":1000,"str":"+(36—40)% to Fire Resistance","name":"of the Volcano"},
            {"ilvl":20,"weight":1000,"str":"+(15—20)% to Fire Resistance","name":"of the Hearth"}
          ]},
          {"family":"LightRadius","tags":[],"tiers":[
            {"ilvl":1,"weight":1000,"str":"10% increased Light Radius","name":"of Radiance"}
          ]}
        ],
        "essence": [
          {"name":"Greater Essence of Sorcery","side":"suffix","mod":"+2 to Level of all Spell Skills","family":"SpellSkillLevel","tags":["caster","gem"]},
          {"name":"Greater Essence of Alacrity","side":"suffix","mod":"(18—22)% increased Cast Speed","family":"CastSpeed","tags":["caster","speed"]}
        ]
      }
    }"#;
    Poe2Db::load_from_str(raw)
}

fn focus_overrides() -> ModelOverridesFile {
    let mut ov = ModelOverridesFile::default();
    let slot_map = ov.mod_mult_overrides.entry("Focus".to_string()).or_default();
    for (pat, mult) in [
        ("Energy Shield: #", 4.5),
        ("#% increased Energy Shield", 4.0),
        ("+# to maximum Energy Shield", 4.5),
        ("+# to Level of all Spell Skills", 8.0),
        ("#% increased Spell Damage", 3.5),
        ("#% increased Cast Speed", 3.2),
        ("#% increased Critical Hit Chance for Spells", 3.0),
    ] {
        slot_map.insert(pat.to_string(), mult);
    }
    ov
}

/// Realistic Focus market oracle:
/// - Magic i81 Unassailable Sacred Focus (1-2 mods) clears at ~0.15d.
/// - Rare Sacred Focus scales strongly with high ES (T1 %ES + flat/hybrid ES) and caster suffixes
///   (`+2 Spell Skills`, Cast Speed, Spell Crit, Spell Damage).
fn sacred_focus_oracle(texts: &[&str]) -> Vec<Option<f64>> {
    texts
        .iter()
        .map(|txt| {
            let low = txt.to_ascii_lowercase();
            let has_pct_es = low.contains("% increased energy shield");
            let has_flat_es = low.contains("to maximum energy shield");
            let has_spell_lvl2 = low.contains("+2 to level of all spell skills");
            let has_spell_lvl1 = low.contains("+1 to level of all spell skills");
            let has_spell_dmg = low.contains("increased spell damage");
            let has_cast = low.contains("increased cast speed");
            let has_crit = low.contains("critical hit chance for spells");
            if low.contains("rarity: magic") {
                let bonus = if has_pct_es && (has_spell_lvl2 || has_cast || has_crit) {
                    0.35
                } else if has_pct_es {
                    0.15
                } else {
                    0.02
                };
                return Some(bonus);
            }
            let mut val = 0.08_f64;
            if has_pct_es {
                val *= 3.0;
            }
            if has_flat_es {
                val *= 3.5;
            }
            if has_spell_lvl2 {
                val *= 5.5;
            } else if has_spell_lvl1 {
                val *= 2.2;
            }
            if has_spell_dmg {
                val *= 2.0;
            }
            if has_cast {
                val *= 2.0;
            }
            if has_crit {
                val *= 1.8;
            }
            Some(val.min(25.0))
        })
        .collect()
}

#[test]
fn k99_magic_unassailable_sacred_focus_finds_positive_ev_craft_move_not_stop() -> Result<(), String> {
    let pdb = sacred_focus_pdb()?;
    let mut prices = SolverPrices::test_fixture();
    prices.insert("Greater Essence of Sorcery", 0.35);
    prices.insert("Greater Essence of Alacrity", 0.12);
    prices.insert("Perfect Regal Orb", 0.10);
    prices.insert("Greater Regal Orb", 0.02);
    prices.insert("Perfect Orb of Augmentation", 0.08);
    prices.insert("Greater Orb of Augmentation", 0.01);
    prices.insert("Orb of Alchemy", 0.005);

    let model = LocalFactorModel::default();
    let ov = focus_overrides();
    let verdict = V3PriceVerdict {
        fair_div: 0.15,
        fast_div: 0.13,
        as_is_ml_div: 0.15,
        source: V3PriceSource::LocalModel,
        ..V3PriceVerdict::default()
    };

    // Magic i81 Unassailable Sacred Focus (T1 92% ES) — 1-mod Magic base.
    let magic_1mod = "\
Item Class: Foci
Rarity: Magic
Unassailable Sacred Focus
--------
Energy Shield: 205 (augmented)
--------
Item Level: 81
--------
92% increased Energy Shield
";
    let parsed_1 = parse_poe2_item(magic_1mod, &pdb)?;
    assert_eq!(parsed_1.slot_key, "Focus");
    assert_eq!(parsed_1.rarity, "Magic");
    assert_eq!(parsed_1.ilvl, 81);
    assert_eq!(parsed_1.mods.len(), 1);

    let (candidates, _) = generate_candidate_moves_with_mode(
        &parsed_1,
        magic_1mod,
        &pdb,
        &prices,
        &verdict,
        &model,
        &ov,
        MoveGenMode::Full,
    );
    assert!(
        !candidates.is_empty(),
        "Magic Unassailable Sacred Focus must emit legal craft moves"
    );

    let collected = collect_unique_outcome_texts(&candidates, 128);
    let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
    let priced = sacred_focus_oracle(&refs);
    let bctx = BellmanContext {
        root_item_text: magic_1mod,
        pdb: &pdb,
        prices: &prices,
        local_model: &model,
        overrides: &ov,
        depth: 3,
    };
    let policy = compute_policy_continuations(
        &candidates,
        &verdict,
        0.05,
        &collected,
        &priced,
        &bctx,
        sacred_focus_oracle,
    );
    let (scored, _) = score_candidates_with_policy_and_cycles(
        &candidates,
        &verdict,
        0.05,
        &collected,
        &priced,
        &policy,
        true,
    );

    let best = scored
        .first()
        .ok_or_else(|| "expected at least one scored craft move".to_string())?;
    assert!(
        best.net_div > 0.0,
        "k99: Magic i81 Unassailable Sacred Focus (T1 92% ES) must yield positive-EV craft move, not STOP; got top={} net={:.4}d",
        best.short_name,
        best.net_div
    );
    let has_rare_upgrade_positive = scored.iter().any(|m| {
        m.net_div > 0.0
            && (m.move_id.contains("regal")
                || m.move_id.contains("essence")
                || m.move_id.contains("alchemy"))
    });
    assert!(
        has_rare_upgrade_positive,
        "k99: expected positive-EV Perfect Regal / Greater Essence / Orb of Alchemy move on Magic Sacred Focus; got: {:?}",
        scored
            .iter()
            .take(6)
            .map(|m| (&m.move_id, &m.short_name, m.net_div))
            .collect::<Vec<_>>()
    );
    Ok(())
}
