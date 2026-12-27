//! Replays the shared golden crafting cases through the pools and draws the advisor's moves use.

use super::golden::{self, Case, Golden};
use super::moves::whittling_targets;
use super::pool_eval::{
    Desecrated, ScoredPoolMod, best_drawn, best_offered, build_scored_pool, replacement_odds,
};
use crate::local_model::{LocalFactorModel, ModelOverridesFile};
use poe2_craft_solver::{ParsedItem, Poe2Db, parse_poe2_item};

/// Cases no advisor move can ask, and why. Whether an action is legal is replayed in `poe2-craft-solver`.
const CANNOT_EXPRESS: &[(&str, &[&str])] = &[
    (
        "no Omen of Catalysing Exaltation",
        &["catalyst_20_fire_suffix", "catalyst_10_life_prefix", "catalyst_40_breach_ring_lightning"],
    ),
    (
        "no Omen of Greater Exaltation; the craft simulator replays these",
        &["exalt_dextral_greater_exaltation_all_res", "group_amulet_second_exalt_draw_respects_the_group"],
    ),
    ("no Omen of Abyssal Echoes; the craft simulator replays this", &["well_ilvl_64_echoes_rerolls_once"]),
    (
        "no Orb of Annulment; the solver replays these",
        &["annul_skips_fractured_mods", "annul_dextral_only_suffixes", "annul_omen_of_light_only_desecrated"],
    ),
    (
        "Omen of Whittling is never paired with an Erasure omen; the solver replays this",
        &["whittling_dextral_erasure_looks_at_suffixes_only"],
    ),
];

fn cannot_express(case: &Case) -> bool {
    CANNOT_EXPRESS.iter().any(|(_, ids)| ids.contains(&case.id.as_str()))
}

/// The chance that the queried mods are removed, added or offered.
fn chance(case: &Case, parsed: &ParsedItem, db: &Poe2Db) -> f64 {
    let (model, overrides) = (LocalFactorModel::default(), ModelOverridesFile::default());
    let query = case.query.as_ref().expect("case has a query");
    let hit = |m: &ScoredPoolMod| query.matches(&m.family, m.ilvl, &m.text);
    let min_ilvl = case.action.min_modifier_level;

    if case.action.currency.ends_with("Chaos Orb") {
        // The advisor only removes with Whittling, but its replacement odds take any list of removals.
        let targets = if case.has_omen("Whittling") {
            whittling_targets(parsed)
        } else {
            let side = case.omen_side();
            let open = |(_, m): &(usize, &poe2_craft_solver::ParsedMod)| !m.fractured && side.is_none_or(|s| s == m.side);
            parsed.mods.iter().enumerate().filter(open).map(|(i, _)| i).collect()
        };
        if case.event.as_deref() == Some("removes") {
            let hits = targets.iter().filter(|&&i| query.groups.contains(&parsed.mods[i].family)).count();
            return hits as f64 / targets.len() as f64;
        }
        let removals: Vec<(usize, f64)> = targets.into_iter().map(|i| (i, 1.0)).collect();
        let (odds, _) = replacement_odds(parsed, &removals, min_ilvl, db, &model, &overrides, 1.0);
        return odds.iter().filter(|(m, _)| hit(m)).map(|(_, p)| p).sum();
    }

    let side = case.omen_side().unwrap_or("suffix");
    let desecrated = match (case.event.as_deref(), case.lord()) {
        (Some("adds"), _) => Desecrated::None,
        (_, Some(lord)) => Desecrated::Lord(lord),
        (_, None) => Desecrated::AnyLord,
    };
    let mut pool = build_scored_pool(parsed, side, min_ilvl, desecrated, None, db, &model, &overrides, 1.0);
    // Make the queried mods the best ones, so the chance to take one is the chance that it shows up.
    for m in &mut pool {
        m.est_value_div = if hit(m) { 2.0 } else { 1.0 };
    }
    let (odds, _) = match desecrated {
        Desecrated::None => best_drawn(pool, 1),
        Desecrated::AnyLord => best_offered(pool, false),
        Desecrated::Lord(_) => best_offered(pool, true),
    };
    odds.iter().filter(|(m, _)| hit(m)).map(|(_, p)| p).sum()
}

#[test]
fn golden_cases_match_the_advisor() {
    let mut wrong = Vec::new();
    let mut skipped = Vec::new();
    for golden in &Golden::load_all() {
        for case in &golden.cases {
            let Some(want) = case.expect.value else { continue };
            if cannot_express(case) {
                skipped.push(case.id.clone());
                continue;
            }
            let db = Poe2Db::load_from_str(&golden.pool_json(&case.pool)).expect("pool loads");
            let parsed = parse_poe2_item(&golden.item_text(case), &db).expect("item parses");
            if case.omen_side().is_none() && case.action.currency.ends_with("Exalted Orb") {
                assert_eq!(case.held("prefix"), 3, "{}: only the suffix side is open", case.id);
            }
            let got = chance(case, &parsed, &db);
            if (got - want).abs() > 1e-12 {
                wrong.push(format!("{}: got {got}, want {want}", case.id));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let listed: usize = CANNOT_EXPRESS.iter().map(|(_, ids)| ids.len()).sum();
    assert_eq!(skipped.len(), listed, "every listed case exists: {skipped:?}");
}

/// A held group blocks its mods on the other side too, and removing the mod brings them back.
#[test]
fn a_held_group_blocks_both_sides() {
    let db = Poe2Db::load_from_str(
        r#"{"Belt": {
            "prefix": [{"family": "Thorns", "tiers": [{"ilvl": 1, "weight": 500, "str": "(1—3) to (4—6) Physical Thorns damage"}]},
                       {"family": "IncreasedLife", "tiers": [{"ilvl": 1, "weight": 500, "str": "+(10—19) to maximum Life"}]}],
            "suffix": [{"family": "Thorns", "tiers": [{"ilvl": 1, "weight": 500, "str": "(10—20)% increased Thorns damage"}]},
                       {"family": "Strength", "tiers": [{"ilvl": 1, "weight": 500, "str": "+(5—8) to Strength"}]}]
        }}"#,
    )
    .expect("pool loads");
    let text = "Item Class: Belts\nRarity: Rare\nGolden Case\nHeavy Belt\n--------\nItem Level: 82\n--------\n\
                { Prefix Modifier \"Golden\" (Tier: 1) }\n2(1-3) to 5(4-6) Physical Thorns damage\n";
    let parsed = parse_poe2_item(text, &db).expect("item parses");
    let (model, overrides) = (LocalFactorModel::default(), ModelOverridesFile::default());
    let families = |replacing| {
        let pool = build_scored_pool(&parsed, "suffix", 0, Desecrated::None, replacing, &db, &model, &overrides, 1.0);
        pool.into_iter().map(|m| m.family).collect::<Vec<_>>()
    };
    assert_eq!(families(None), ["Strength"]);
    assert_eq!(families(Some(0)), ["Strength", "Thorns"]);
}

/// The simulator's tests ask the same question and want the same number.
#[test]
fn a_plain_bone_offers_a_desecrated_only_mod_as_often_as_estimated() {
    let (json, want) = golden::FOUR_DESECRATED_ONLY;
    let db = Poe2Db::load_from_str(json).expect("pool loads");
    let text = "Item Class: Belts\nRarity: Rare\nGolden Case\nHeavy Belt\n--------\nItem Level: 65\n";
    let parsed = parse_poe2_item(text, &db).expect("item parses");
    let (model, overrides) = (LocalFactorModel::default(), ModelOverridesFile::default());
    let mut pool = build_scored_pool(&parsed, "suffix", 0, Desecrated::AnyLord, None, &db, &model, &overrides, 1.0);
    for m in &mut pool {
        m.est_value_div = if m.family == "D1" { 2.0 } else { 1.0 };
    }
    let (odds, _) = best_offered(pool, false);
    let got: f64 = odds.iter().filter(|(m, _)| m.family == "D1").map(|(_, p)| p).sum();
    assert!((got - want).abs() < 1e-12, "got {got}, want {want}");
}

/// The Desecrated-only share of a plain bone at item level 65+ is the shared estimate, and says so.
#[test]
fn a_plain_bone_uses_the_shared_estimates() {
    let goldens = Golden::load_all();
    let db = Poe2Db::load_from_str(&goldens[0].pool_json("Ring")).expect("pool loads");
    let parsed = parse_poe2_item(
        "Item Class: Rings\nRarity: Rare\nGolden Case\nGold Ring\n--------\nItem Level: 82\n",
        &db,
    )
    .expect("item parses");
    let (model, overrides) = (LocalFactorModel::default(), ModelOverridesFile::default());
    let mut pool = build_scored_pool(&parsed, "prefix", 0, Desecrated::AnyLord, None, &db, &model, &overrides, 1.0);
    for m in &mut pool {
        m.est_value_div = if m.is_desecrated { 2.0 } else { 1.0 };
    }
    let (odds, draw) = best_offered(pool, false);
    let any: f64 = odds.iter().filter(|(m, _)| m.is_desecrated).map(|(_, p)| p).sum();
    assert!((any - 1.0).abs() < 1e-12, "one is always offered, got {any}");
    let names: Vec<&str> = draw.estimates().iter().map(|e| e.name).collect();
    assert_eq!(names, ["Well of Souls split", "equal Desecrated weights"]);
}

/// Whittling only chooses the removed mod: the new one can land on any side with room.
#[test]
fn a_replacement_can_land_on_either_open_side() {
    let goldens = Golden::load_all();
    let golden = &goldens[0];
    let db = Poe2Db::load_from_str(&golden.pool_json("Ring")).expect("pool loads");
    let text = "Item Class: Rings\nRarity: Rare\nGolden Case\nGold Ring\n--------\nItem Level: 82\n--------\n\
                { Suffix Modifier \"Golden\" (Tier: 1) }\n+42(41-45)% to Fire Resistance\n";
    let parsed = parse_poe2_item(text, &db).expect("item parses");
    let (model, overrides) = (LocalFactorModel::default(), ModelOverridesFile::default());
    let (odds, estimates) = replacement_odds(&parsed, &[(0, 1.0)], 0, &db, &model, &overrides, 1.0);
    let weight = |side| {
        golden.rows("Ring", side).iter().filter(|(_, ilvl, ..)| *ilvl <= 82).map(|(_, _, w, _)| w).sum::<f64>()
    };
    let (prefix, suffix) = (weight("prefix"), weight("suffix"));
    let prefixes = golden.rows("Ring", "prefix");
    let got: f64 =
        odds.iter().filter(|(m, _)| prefixes.iter().any(|(g, ..)| *g == m.family)).map(|(_, p)| p).sum();
    assert!((got - prefix / (prefix + suffix)).abs() < 1e-12, "got {got}");
    assert_eq!(estimates.iter().map(|e| e.name).collect::<Vec<_>>(), ["side by weight"]);
}
