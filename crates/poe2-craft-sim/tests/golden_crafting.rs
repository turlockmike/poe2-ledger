//! Replays the shared golden crafting cases through the single-step odds engine.
#![allow(clippy::expect_used, clippy::panic)]

#[path = "../../poe2-craft-solver/tests/golden/mod.rs"]
mod golden;

use std::collections::HashSet;

use golden::{Case, Golden};
use poe2_craft_sim::odds::try_compute_odds;
use poe2_craft_sim::{AffixSide, CraftMechanic, CurrencyGrade, OddsRequest, Poe2Db};

/// Cases [`OddsRequest`] has no way to ask, and why.
const CANNOT_EXPRESS: &[(&str, &[&str])] = &[
    (
        "no catalyst quality",
        &["catalyst_20_fire_suffix", "catalyst_10_life_prefix", "catalyst_40_breach_ring_lightning"],
    ),
    (
        "no Orb of Annulment",
        &[
            "annul_skips_fractured_mods",
            "annul_dextral_only_suffixes",
            "annul_omen_of_light_only_desecrated",
            "annul_corrupted_is_illegal",
        ],
    ),
    (
        "no Chaos Orb",
        &[
            "chaos_dextral_erasure_all_res",
            "chaos_can_return_the_removed_family",
            "whittling_removes_the_lowest_level_mod",
            "whittling_splits_ties",
            "whittling_dextral_erasure_looks_at_suffixes_only",
            "whittling_skips_fractured_mods",
            "two_groups_come_back_when_the_mod_is_removed",
        ],
    ),
    (
        "no Orb of Alchemy, Catalyst or Divine Orb",
        &["alchemy_corrupted_is_illegal", "catalyst_corrupted_is_illegal", "divine_corrupted_is_illegal"],
    ),
    (
        "no Lord omen; the craft advisor replays these",
        &[
            "well_lord_with_exactly_3_mods_is_certain",
            "well_lord_with_1_mod_is_certain",
            "well_lord_held_group_leaves_3_of_4",
            "well_held_attribute_blocks_a_two_group_mod",
            "well_flask_regeneration_is_not_life_regeneration",
        ],
    ),
    ("no Gnawed bone", &["well_gnawed_bone_above_ilvl_64_is_illegal"]),
];

fn mechanic(case: &Case) -> Option<CraftMechanic> {
    let currency = case.action.currency.as_str();
    if case.has_omen("Catalysing") || case.lord().is_some() {
        return None;
    }
    if currency.ends_with("Exalted Orb") {
        let grade = match currency.split_once(' ').expect("two words").0 {
            "Greater" => CurrencyGrade::Greater,
            "Perfect" => CurrencyGrade::Perfect,
            _ => CurrencyGrade::Normal,
        };
        assert_eq!(grade.min_ilvl(), case.action.min_modifier_level);
        return Some(CraftMechanic::Exalt { grade, greater_exalt_omen: case.has_omen("Greater Exaltation") });
    }
    let ancient_bone = currency.starts_with("Ancient");
    (ancient_bone || currency.starts_with("Preserved")).then(|| CraftMechanic::Desecrate {
        ancient_bone,
        echoes: u8::from(case.has_omen("Echoes")),
        choices: 3,
    })
}

fn request(golden: &Golden, case: &Case, mechanic: CraftMechanic) -> OddsRequest {
    let side = match case.omen_side() {
        Some("prefix") => AffixSide::Prefix,
        Some(_) => AffixSide::Suffix,
        None => AffixSide::Both,
    };
    let mut req = OddsRequest::exalt(case.pool.clone(), case.item.item_level, side, Vec::new());
    req.mechanic = mechanic;
    req.blocked_groups = case.item.mods.iter().map(|m| m.group.clone()).collect();
    req.open_prefixes = Some(3 - case.held("prefix") as u8);
    req.open_suffixes = Some(3 - case.held("suffix") as u8);
    let Some(query) = &case.query else { return req };
    // Families and texts are alternatives in a request, but both must hold in a query.
    if query.text_contains.is_empty() {
        req.target_families = query.groups.clone();
    } else {
        req.target_text_contains = vec![query.text_contains.clone()];
    }
    if query.min_ilvl > 0 {
        // A request counts tiers from the best one down, so turn the level into that count.
        let rows = [golden.rows(&case.pool, "prefix"), golden.rows(&case.pool, "suffix")].concat();
        let counts: HashSet<usize> = query
            .groups
            .iter()
            .map(|g| rows.iter().filter(|(group, ilvl, ..)| group == g && *ilvl >= query.min_ilvl).count())
            .collect();
        assert_eq!(counts.len(), 1, "{}: one tier limit cannot cover these groups", case.id);
        req.max_tier = counts.into_iter().next().map(|n| n as u8);
    }
    req
}

#[test]
fn golden_cases_match_the_odds_engine() {
    let goldens = Golden::load_all();
    let mut skipped = Vec::new();
    let mut wrong = Vec::new();
    for (golden, case) in goldens.iter().flat_map(|g| g.cases.iter().map(move |c| (g, c))) {
        let db = Poe2Db::load_from_str(&golden.pool_json(&case.pool)).expect("pool loads");
        let Some(mechanic) = mechanic(case) else {
            skipped.push(case.id.as_str());
            continue;
        };
        let answer = try_compute_odds(&db, &request(golden, case, mechanic));
        if case.expect.legal == Some(false) {
            if let Ok(rep) = answer
                && rep.total_weight > 0.0
            {
                wrong.push(format!("{}: allowed, with a pool of weight {}", case.id, rep.total_weight));
            }
            continue;
        }
        let rep = answer.unwrap_or_else(|e| panic!("{}: {e}", case.id));
        let query = case.query.as_ref().expect("odds cases have a query");
        for m in &rep.matched_mods {
            assert!(query.matches(&m.family, m.ilvl, &m.text), "{}: the request also counts {m:?}", case.id);
        }
        let want = case.expect.value.expect("odds cases have a value");
        if (rep.hit_prob - want).abs() > 1e-12 {
            wrong.push(format!("{}: got {}, want {want}", case.id, rep.hit_prob));
        }
    }
    assert!(wrong.is_empty(), "disagreements:\n{}", wrong.join("\n"));
    let mut listed: Vec<&str> = CANNOT_EXPRESS.iter().flat_map(|(_, ids)| ids.iter().copied()).collect();
    listed.sort_unstable();
    skipped.sort_unstable();
    assert_eq!(skipped, listed);
}

/// The advisor's tests ask the same question and want the same number.
#[test]
fn a_plain_bone_offers_a_desecrated_only_mod_as_often_as_estimated() {
    let (json, want) = golden::FOUR_DESECRATED_ONLY;
    let db = Poe2Db::load_from_str(json).expect("pool loads");
    let mut req = OddsRequest::exalt("Belt", 65, AffixSide::Suffix, vec!["D1".into()]);
    req.mechanic = CraftMechanic::Desecrate { ancient_bone: false, echoes: 0, choices: 3 };
    let got = try_compute_odds(&db, &req).expect("valid request").hit_prob;
    assert!((got - want).abs() < 1e-12, "got {got}, want {want}");
}

/// What a Forgemark becomes is not in the game data, so its odds say what they assume.
#[test]
fn forgemark_odds_name_their_estimate() {
    let db = Poe2Db::load_from_str(golden::FOUR_DESECRATED_ONLY.0).expect("pool loads");
    let mut req = OddsRequest::exalt("Belt", 82, AffixSide::Suffix, vec!["O1".into()]);
    req.mechanic = CraftMechanic::Forgemark { grade: CurrencyGrade::Greater };
    let odds = try_compute_odds(&db, &req).expect("valid request");
    assert!((odds.hit_prob - 0.25).abs() < 1e-12, "{}", odds.hit_prob);
    assert!(odds.estimates.iter().any(|e| e.contains("one random mod")), "{:?}", odds.estimates);
}

/// A bone at item level 65+ depends on numbers the game data does not have, and the report says which.
#[test]
fn a_plain_bone_averages_its_sides_and_names_its_estimates() {
    let db = Poe2Db::load_from_str(&Golden::load_all()[0].pool_json("Ring")).expect("pool loads");
    let odds = |side, ilvl, mechanic: CraftMechanic| {
        let mut req = OddsRequest::exalt("Ring", ilvl, side, vec!["IncreasedLife".into(), "FireResistance".into()]);
        req.mechanic = mechanic;
        try_compute_odds(&db, &req).expect("valid request")
    };
    let bone = |echoes| CraftMechanic::Desecrate { ancient_bone: false, echoes, choices: 3 };
    let [prefix, suffix, both] =
        [AffixSide::Prefix, AffixSide::Suffix, AffixSide::Both].map(|side| odds(side, 82, bone(1)));
    assert!((both.hit_prob - (prefix.hit_prob + suffix.hit_prob) / 2.0).abs() < 1e-12);
    let has = |estimates: &[String], text: &str| estimates.iter().any(|e| e.starts_with("Estimate (") && e.contains(text));
    for text in ["8% of the time", "equally likely", "50/50"] {
        assert!(has(&both.estimates, text), "{text}: {:?}", both.estimates);
    }
    assert_eq!(prefix.estimates.len(), 2, "{:?}", prefix.estimates);

    // Nothing is guessed on one side without Desecrated-only mods.
    assert!(odds(AffixSide::Prefix, 64, bone(0)).estimates.is_empty());
    let exalt = |side| odds(side, 82, CraftMechanic::Exalt { grade: CurrencyGrade::Normal, greater_exalt_omen: false });
    assert!(exalt(AffixSide::Prefix).estimates.is_empty());
    assert!(has(&exalt(AffixSide::Both).estimates, "by weight"));
}

/// The second mod of an Omen of Greater Exaltation cannot share a group with the first, even on the other side.
#[test]
fn a_second_exalt_draw_respects_groups_on_both_sides() {
    let tier = |str: &str| format!(r#""tiers": [{{"ilvl": 1, "weight": 100, "str": "{str}"}}]"#);
    let db = Poe2Db::load_from_str(&format!(
        r#"{{"Belt": {{
            "prefix": [{{"family": "Thorns", {}}}],
            "suffix": [{{"family": "Thorns", {}}}, {{"family": "Strength", {}}}]
        }}}}"#,
        tier("Thorns damage"),
        tier("increased Thorns damage"),
        tier("to Strength")
    ))
    .expect("pool loads");
    let mut req = OddsRequest::exalt("Belt", 82, AffixSide::Both, vec!["Strength".into()]);
    req.mechanic = CraftMechanic::Exalt { grade: CurrencyGrade::Normal, greater_exalt_omen: true };
    let rep = try_compute_odds(&db, &req).expect("valid request");
    assert!((rep.hit_prob - 1.0).abs() < 1e-12, "only Strength is left after either Thorns mod: {}", rep.hit_prob);
}
