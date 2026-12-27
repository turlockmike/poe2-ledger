//! Replays the shared golden crafting cases through the single-step odds engine.
#![allow(clippy::expect_used, clippy::panic)]

#[path = "../../poe2-craft-solver/tests/golden/mod.rs"]
mod golden;

use std::collections::{BTreeMap, HashSet};

use golden::{Case, Golden};
use poe2_craft_sim::odds::try_compute_odds;
use poe2_craft_sim::{
    AffixSide, CraftMechanic, CurrencyGrade, OddsRequest, Poe2Db, exact_desecrate_hit_prob,
};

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
        ],
    ),
    ("no Gnawed bone", &["well_gnawed_bone_above_ilvl_64_is_illegal"]),
];

fn mechanic(case: &Case) -> Option<CraftMechanic> {
    let currency = case.action.currency.as_str();
    if case.has_omen("Catalysing") {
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

/// A Lord omen has no request of its own: the solver lists the Lord's mods and this crate does the draw.
fn lord_odds(db: &Poe2Db, case: &Case, lord: &str) -> f64 {
    let held: HashSet<String> = case.item.mods.iter().map(|m| m.group.clone()).collect();
    let side = case.omen_side().expect("Lord cases name a side");
    let query = case.query.as_ref().expect("Lord cases have a query");
    let mut groups: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    for m in db.lord_desecrated_pool(&case.pool, side, lord, case.item.item_level, &held) {
        let weight = f64::from(m.weight);
        let entry = groups.entry(m.family.clone()).or_default();
        entry.0 += weight;
        entry.1 += if query.matches(&m.family, m.ilvl, &m.text) { weight } else { 0.0 };
    }
    let (totals, hits): (Vec<f64>, Vec<f64>) = groups.into_values().unzip();
    exact_desecrate_hit_prob(&totals, &hits, 3, 0)
}

#[test]
fn golden_cases_match_the_odds_engine() {
    let golden = Golden::load();
    let mut skipped = Vec::new();
    let mut wrong = Vec::new();
    for case in &golden.cases {
        let db = Poe2Db::load_from_str(&golden.pool_json(&case.pool)).expect("pool loads");
        let Some(mechanic) = mechanic(case) else {
            skipped.push(case.id.as_str());
            continue;
        };
        if let Some(lord) = case.lord() {
            let (got, want) = (lord_odds(&db, case, lord), case.expect.value.expect("Lord cases have odds"));
            if (got - want).abs() > 1e-12 {
                wrong.push(format!("{}: got {got}, want {want}", case.id));
            }
            continue;
        }
        let answer = try_compute_odds(&db, &request(&golden, case, mechanic));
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
