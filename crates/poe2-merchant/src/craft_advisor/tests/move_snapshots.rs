//! Everything the move generator says about a set of items, compared with a stored copy, so that a
//! change to the code that was not meant to change advice shows up as a readable difference.
//!
//! After a change that is meant to, run the test with `UPDATE_SNAPSHOTS=1` and review the diff.

use super::*;
use crate::craft_advisor::moves::{CandidateMove, CandidateOutcome, OutcomeAlgebra};
use crate::poe2price::{Poe2PriceEstimate, Poe2PriceModFactor};
use std::collections::BTreeSet;
use std::fmt::Write as _;

const RECORDED: &str = include_str!("move_snapshots.txt");

/// Every kind of craft. The snapshot is only worth something if each of them is in it.
const MOVE_IDS: &[&str] = &[
    "stop",
    "unveil_required",
    "unveil_echoes",
    "finish_q20_iron",
    "finish_q20_perfect_iron",
    "finish_catalyse",
    "void_flux",
    "essence_breach",
    "essence_breach_cross",
    "essence_horror",
    "essence_horror_cross",
    "essence_perfect_p",
    "essence_perfect_s",
    "essence_cross_p",
    "essence_cross_s",
    "essence_abyss_p",
    "essence_abyss_s",
    "socket_astrid",
    "desecrate_amanamu_open_p",
    "desecrate_kurgal_open_p",
    "desecrate_ulaman_open_p",
    "desecrate_ulaman_open_s",
    "desecrate_open_p",
    "desecrate_open_s",
    "desecrate_open_both",
    "desecrate_echoes_open_p",
    "desecrate_echoes_open_s",
    "desecrate_ancient_open_p",
    "desecrate_ancient_open_s",
    "desecrate_ancient_echoes_open_p",
    "desecrate_ancient_echoes_open_s",
    "desecrate_full_p",
    "desecrate_full_s",
    "desecrate_kurgal_full_p",
    "desecrate_ulaman_full_s",
    "desecrate_ancient_full_p",
    "desecrate_ancient_full_s",
    "desecrate_echoes_full_p",
    "desecrate_echoes_full_s",
    "desecrate_ancient_echoes_full_p",
    "desecrate_ancient_echoes_full_s",
    "omen_of_light_annul",
    "exalt_open_p",
    "exalt_open_s",
    "greater_exaltation_2p",
    "greater_exaltation_2s",
    "greater_exaltation_mixed",
    "greater_exaltation_sin_2p",
    "greater_exaltation_dex_2s",
    "catalysed_greater_exaltation_2p",
    "catalysed_greater_exaltation_mixed",
    "cycle_2frac_p",
    "cycle_2frac_s",
    "forgemark_1x",
    "forgemark_2x",
    "forgemark_2x_p",
    "forgemark_2x_s",
    "forgemark_2x_pre_fracture_p",
    "forgemark_2x_pre_fracture_s",
    "forgemark_base_1x",
    "forgemark_perfect_1x",
    "bloodvial_1x",
    "forgemark_plus_bloodvial",
    "chaos_frac_lone",
    "greater_chaos_frac_lone",
    "perfect_chaos_frac_lone",
    "whittle_greater_chaos",
    "whittle_perfect_chaos",
    "whittle_sinistral_greater_chaos",
    "whittle_sinistral_perfect_chaos",
    "whittle_dextral_greater_chaos",
    "whittle_dextral_perfect_chaos",
    "annul_sinistral",
    "annul_dextral",
    "fracturing_orb",
    "magic_transmute",
    "magic_transmute_greater",
    "magic_augment",
    "magic_augment_greater",
    "magic_annul_augment",
    "magic_annul_augment_greater",
    "magic_greater_essence_opulence",
    "magic_regal",
    "magic_regal_greater",
    "magic_alchemy",
];

/// An item in the game's Ctrl+Alt+C format. Each mod is `(side and tags, tier, text)`.
fn item(class: &str, rarity: &str, base: &str, stats: &str, mods: &[(&str, u8, &str)], end: &str) -> String {
    let name = if rarity == "Normal" || rarity == "Magic" { "" } else { "Snapshot Item\n" };
    let mut text = format!(
        "Item Class: {class}\nRarity: {rarity}\n{name}{base}\n--------\n{stats}Item Level: 82\n--------\n"
    );
    for (kind, tier, line) in mods {
        let _ = writeln!(text, "{{ {kind} Modifier \"Snapshot\" (Tier: {tier}) }}\n{line}");
    }
    text + end
}

fn items() -> Vec<(&'static str, String)> {
    const FIRE: (&str, u8, &str) = ("Suffix", 2, "+38(36-40)% to Fire Resistance");
    const COLD: (&str, u8, &str) = ("Suffix", 2, "+38(36-40)% to Cold Resistance");
    const LIFE: (&str, u8, &str) = ("Prefix", 1, "+82(80-89) to maximum Life");
    const MANA: (&str, u8, &str) = ("Prefix", 5, "+55(50-65) to maximum Mana");
    const INT: (&str, u8, &str) = ("Suffix", 3, "+27(25-30) to Intelligence");
    const GLOVES: &str = "Energy Shield: 95\n--------\nSockets: S S\n--------\n";
    let mut out: Vec<(&'static str, String)> = [
        ("brimstone_torc", BRIMSTONE_TORC),
        ("storm_whorl", STORM_WHORL),
        ("phoenix_clutches", PHOENIX_CLUTCHES),
        ("gale_hold", GALE_HOLD),
        ("glyph_hold", GLYPH_HOLD),
        ("rapture_emblem", RAPTURE_EMBLEM_705),
        ("grim_collar", GRIM_COLLAR_15),
        ("horror_heart", HORROR_HEART_31),
        ("ghoul_knuckle", GHOUL_KNUCKLE_712),
        ("amethyst_flux_ring", AMETHYST_FLUX_RING),
    ]
    .map(|(name, text)| (name, text.to_string()))
    .to_vec();
    out.extend([
        ("quiver_one_life", item("Quivers", "Rare", "Broadhead Quiver", "", &[LIFE], "")),
        ("ring_two_resistances", item("Rings", "Rare", "Gold Ring", "", &[MANA, FIRE, COLD], "")),
        ("ring_open_prefixes", item("Rings", "Rare", "Gold Ring", "", &[FIRE, COLD, INT], "")),
        ("ring_one_life_low", item("Rings", "Rare", "Gold Ring", "", &[("Prefix", 7, "+45(40-54) to maximum Life"), FIRE], "")),
        ("ring_already_desecrated", item("Rings", "Rare", "Gold Ring", "", &[LIFE, ("Desecrated Suffix", 1, "4(3-6)% increased Skill Speed")], "")),
        ("amulet_plain", item("Amulets", "Rare", "Solar Amulet", "", &[LIFE, FIRE], "")),
        (
            "gloves_two_fractured_suffixes",
            item(
                "Gloves",
                "Rare",
                "Sirenscale Gloves",
                GLOVES,
                &[MANA, ("Fractured Suffix", 2, FIRE.2), ("Fractured Suffix", 2, COLD.2), ("Suffix", 5, "14(12-16)% reduced Ignite Duration on you")],
                "--------\nFractured Item\n",
            ),
        ),
        ("gloves_tied_lowest_mods", item("Gloves", "Rare", "Sirenscale Gloves", GLOVES, &[("Prefix", 1, "+55(50-60) to maximum Energy Shield"), ("Suffix", 1, FIRE.2), ("Suffix", 1, COLD.2)], "")),
        ("ring_veiled", item("Rings", "Rare", "Gold Ring", "", &[LIFE], "Desecrated Prefix\n")),
        ("ring_forgemarked", item("Rings", "Rare", "Gold Ring", "", &[LIFE], "Forgemarked Prefix\n")),
        ("ring_corrupted", item("Rings", "Rare", "Gold Ring", "", &[LIFE, FIRE], "--------\nCorrupted\n")),
        ("ring_unique", item("Rings", "Unique", "Gold Ring", "", &[], "+25 to maximum Life\n")),
        ("ring_magic", item("Rings", "Magic", "Gold Ring", "", &[LIFE], "")),
        (
            "ring_fractured_lone_mod",
            item(
                "Rings",
                "Rare",
                "Gold Ring",
                "",
                &[("Fractured Prefix", 1, LIFE.2), ("Suffix", 6, "10% increased Light Radius")],
                "--------\nFractured Item\n",
            ),
        ),
        ("gloves_normal", item("Gloves", "Normal", "Sirenscale Gloves", GLOVES, &[], "")),
        (
            "gloves_ilvl60_base_forgemark",
            "Item Class: Gloves\nRarity: Rare\nSnapshot Item\nSirenscale Gloves\n--------\nEnergy Shield: 95\n--------\nItem Level: 60\n--------\n\
             { Prefix Modifier \"Snapshot\" (Tier: 1) }\n+55(50-60) to maximum Energy Shield\n\
             { Suffix Modifier \"Snapshot\" (Tier: 5) }\n14(12-16)% reduced Ignite Duration on you\n"
                .to_string(),
        ),
        (
            "gloves_whittle_erasure",
            item(
                "Gloves",
                "Rare",
                "Sirenscale Gloves",
                GLOVES,
                &[
                    ("Prefix", 1, "+55(50-60) to maximum Energy Shield"),
                    ("Prefix", 5, "+25(20-35) to maximum Mana"),
                    ("Suffix", 2, FIRE.2),
                    ("Suffix", 5, "14(12-16)% reduced Ignite Duration on you"),
                ],
                "",
            ),
        ),
        (
            "gloves_astrid_crafted",
            item(
                "Gloves",
                "Rare",
                "Sirenscale Gloves",
                "Quality: +20% (augmented)\nEnergy Shield: 280 (augmented)\n--------\nSockets: S S\n--------\n",
                &[
                    ("Prefix", 1, "+58(50-60) to maximum Energy Shield"),
                    ("Prefix", 5, "+25(20-35) to maximum Mana"),
                    ("Crafted Suffix", 1, "60% increased effect of Socketed Augment Items"),
                    ("Suffix", 5, "14(12-16)% reduced Ignite Duration on you"),
                ],
                "",
            ),
        ),
    ]);
    out
}

/// What the generator is told besides the item.
struct Setup {
    name: &'static str,
    fair_div: f64,
    projected_ml_div: Option<f64>,
    mod_factors: bool,
    overrides: bool,
    prices: bool,
    pool: bool,
}

const BASE: Setup = Setup {
    name: "base",
    fair_div: 15.0,
    projected_ml_div: None,
    mod_factors: false,
    overrides: false,
    prices: true,
    pool: true,
};

const SETUPS: &[Setup] = &[
    BASE,
    Setup { name: "learned", projected_ml_div: Some(30.0), mod_factors: true, overrides: true, ..BASE },
    Setup { name: "cheap", fair_div: 1.0, projected_ml_div: Some(0.9), ..BASE },
    Setup { name: "no prices", prices: false, ..BASE },
    Setup { name: "no pool", pool: false, ..BASE },
];

fn moves_for(text: &str, setup: &Setup, prices: &SolverPrices) -> (Vec<CandidateMove>, Vec<String>) {
    let pdb = if setup.pool { test_poe2db() } else { Poe2Db::empty() };
    let parsed = parse_poe2_item(text, &pdb).expect("item parses");
    let mut pricing =
        make_verdict(setup.fair_div, setup.fair_div * 0.9, setup.projected_ml_div, None, V3PriceSource::MlPrior);
    if setup.mod_factors {
        let factors = [1.1, 0.8, 1.6, 1.0, 2.4, 1.2];
        let mod_factors = parsed
            .mods
            .iter()
            .zip(factors)
            .map(|(m, factor)| Poe2PriceModFactor { factor, text: m.text.clone() })
            .collect();
        pricing.ml_estimate = Some(Poe2PriceEstimate { mod_factors, ..Default::default() });
    }
    let mut overrides = ModelOverridesFile::default();
    if setup.overrides {
        for slot in ["Ring", "Amulet", "Focus", "Gloves (INT)", "Quiver"] {
            let mults = overrides.mod_mult_overrides.entry(slot.into()).or_default();
            mults.insert("+# to maximum Energy Shield".into(), 6.0);
            mults.insert("+# to maximum Life".into(), 3.0);
            mults.insert("Damage Penetrates #% Elemental Resistances".into(), 3.0);
            mults.insert("#% increased Critical Damage Bonus".into(), 3.0);
        }
    }
    let empty = SolverPrices::empty(prices.cpd, prices.ex_per_div);
    let prices = if setup.prices { prices } else { &empty };
    generate_candidate_moves_with_model(&parsed, text, &pdb, prices, &pricing, &LocalFactorModel::default(), &overrides)
}

/// The lines of `text` that `root` does not have, and the other way round.
fn text_diff(root: &str, text: &str) -> String {
    let only_in = |a: &str, b: &str, sign: char| -> String {
        let mut other: Vec<&str> = b.lines().map(str::trim).collect();
        let mut out = String::new();
        for line in a.lines().map(str::trim) {
            if let Some(i) = other.iter().position(|o| *o == line) {
                other.remove(i);
            } else {
                let _ = write!(out, " {sign}[{line}]");
            }
        }
        out
    };
    only_in(root, text, '-') + &only_in(text, root, '+')
}

fn describe_outcome(out: &mut String, root: &str, o: &CandidateOutcome) {
    let hit = if o.is_hit { "hit " } else { "miss" };
    let _ = write!(out, "    {hit} {:.6} {}", o.prob, o.label);
    if o.extra_cost_div != 0.0 {
        let _ = write!(out, " | extra {:.4}", o.extra_cost_div);
    }
    if let Some(v) = o.fixed_value_div {
        let _ = write!(out, " | fixed {v:.4}");
    }
    match &o.algebra {
        None => {}
        Some(OutcomeAlgebra::RemoveModFactor { removed_factor }) => {
            let _ = write!(out, " | removes x{removed_factor:.4}");
        }
        Some(OutcomeAlgebra::RelativeToAnchor { anchor_outcome_idx, anchor_removed_factor, this_removed_factor }) => {
            let _ = write!(
                out,
                " | like outcome {anchor_outcome_idx}, x{anchor_removed_factor:.4} / x{this_removed_factor:.4}"
            );
        }
    }
    let _ = match &o.synthesized_text {
        None => writeln!(out, " | item unchanged"),
        Some(text) => writeln!(out, " |{}", text_diff(root, text)),
    };
}

fn describe(root: &str, moves: &[CandidateMove], warnings: &[String]) -> String {
    let mut out = String::new();
    for m in moves {
        let risk = if m.is_zero_risk { "zero risk" } else { "risky" };
        let _ = writeln!(
            out,
            "  {} | {} | {} | {} | {} | {} | {:.4}d | {risk}",
            m.move_id, m.badge, m.short_name, m.action_label, m.target_slot, m.target_mod, m.cost_div
        );
        for o in &m.outcomes {
            describe_outcome(&mut out, root, o);
        }
        for step in &m.plan_steps {
            let _ = writeln!(out, "    step {step}");
        }
        for o in &m.top_mod_odds {
            let lord = if o.is_lord { " (lord)" } else { "" };
            let _ = writeln!(out, "    odds {:.6} {}{lord} worth {:.4}", o.prob, o.mod_text, o.est_value_div);
        }
    }
    for w in warnings {
        let _ = writeln!(out, "  warning {w}");
    }
    out
}

/// Which moves an item loses, and what is said, when one price is missing.
fn describe_missing_prices(text: &str) -> String {
    let full = SolverPrices::test_fixture();
    let ids = |moves: &[CandidateMove]| moves.iter().map(|m| m.move_id.clone()).collect::<Vec<_>>();
    let all = ids(&moves_for(text, &BASE, &full).0);
    let not_in = |a: &[String], b: &[String]| -> String {
        a.iter().filter(|id| !b.contains(id)).cloned().collect::<Vec<_>>().join(" ")
    };
    let names: BTreeSet<&String> = full.prices_chaos.keys().collect();
    let mut out = String::new();
    for name in names {
        let mut prices = full.clone();
        prices.prices_chaos.remove(name);
        let (left, warnings) = moves_for(text, &BASE, &prices);
        let left = ids(&left);
        if left != all || !warnings.is_empty() {
            let (lost, gained) = (not_in(&all, &left), not_in(&left, &all));
            let _ = writeln!(out, "  without {name}: -[{lost}] +[{gained}] {}", warnings.join(" | "));
        }
    }
    out
}

#[test]
fn moves_match_the_snapshot() {
    let prices = SolverPrices::test_fixture();
    let mut text = String::new();
    let mut seen = BTreeSet::new();
    for (name, item) in items() {
        for setup in SETUPS {
            let (moves, warnings) = moves_for(&item, setup, &prices);
            seen.extend(moves.iter().map(|m| m.move_id.clone()));
            let _ = write!(text, "== {name}, {}\n{}", setup.name, describe(&item, &moves, &warnings));
        }
        let _ = write!(text, "== {name}, one price missing\n{}", describe_missing_prices(&item));
    }

    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/craft_advisor/tests/move_snapshots.txt");
        std::fs::write(path, &text).expect("write the snapshot");
        return;
    }
    let recorded = RECORDED.replace("\r\n", "\n");
    for (i, (got, want)) in text.lines().zip(recorded.lines()).enumerate() {
        assert_eq!(got, want, "line {} of move_snapshots.txt", i + 1);
    }
    assert_eq!(text.lines().count(), recorded.lines().count(), "lines in move_snapshots.txt");
    for id in MOVE_IDS {
        assert!(seen.contains(*id), "no snapshot item makes the move {id}");
    }
}
