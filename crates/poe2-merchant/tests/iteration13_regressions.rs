//! Iteration 13 Empirical Red Critic regression suite:
//! - **Fix 13A**: Prune strictly dominated `Annul + Aug` resets on cheap unfractured `NormalBase`
//!   Magic items whenever `annul_aug_cost_div >= base_div + transmute_cost_div`, while preserving
//!   `Annul + Aug` on expensive multi-div `NormalBase` items and on Fractured Magic items.
//! - **Fix 13B**: Enforce PoE2 1.0 no-Scouring-Orb floor on bricked unfractured `Rarity: Magic`
//!   `Transmute` misses: `(state_v0 - annul_div).max(state_v0 * 0.35)`.
//! - **Fix 13C**: True unpaid-mod ceiling discounting (`unpaid_discount` + `p25` density cap) on
//!   bare `<= 3`-mod Rares matched purely against finished `5-6`-mod comps in `comp.rs` /
//!   `comp_policy.rs` (Iteration 14 ablated `Item Flag: Fractured` and `sync_default_base_prior`
//!   after CV showed they regressed GBDT generalization).
//! - **Fix 13D**: Sort `BaseCraftEvaluation::top_outcomes` by EV contribution (`prob * value_div`)
//!   descending before truncating to 4 entries so EV-driving hits always surface first.

use poe2_craft_solver::{Poe2Db, SolverPrices, parse_poe2_item};
use poe2_merchant::base_scanner::select_top_outcomes_by_ev;
use poe2_merchant::craft_advisor::eval::{
    PolicyContinuations, collect_unique_outcome_texts, score_candidates_with_policy_and_cycles,
};
use poe2_merchant::craft_advisor::moves::{
    CandidateMove, CandidateOutcome, generate_candidate_moves,
};
use poe2_merchant::craft_advisor::outcome_pricing::{
    is_dominated_normal_base_annul_aug, normal_base_magic_miss_cap,
};
use poe2_merchant::craft_advisor::OutcomeDetail;
use poe2_merchant::local_model::{
    CompBracketConfig, CompPrototype, CompQueryContext, SlotFactorModel,
};
use poe2_merchant::v3_pricer::{V3PriceSource, V3PriceVerdict};

fn make_live_like_prices() -> SolverPrices {
    let mut prices = SolverPrices::test_fixture();
    prices.cpd = 25.0;
    prices.ex_per_div = 250.0;
    prices.prices_chaos.insert("Orb of Annulment".into(), 0.444 * 25.0);
    prices.prices_chaos.insert("Perfect Orb of Augmentation".into(), 0.210 * 25.0);
    prices.prices_chaos.insert("Perfect Orb of Transmutation".into(), 0.041 * 25.0);
    prices.prices_chaos.insert("Greater Orb of Augmentation".into(), 0.001 * 25.0);
    prices.prices_chaos.insert("Greater Orb of Transmutation".into(), 0.001 * 25.0);
    prices
}

fn minimal_focus_pdb() -> Result<Poe2Db, String> {
    let json = r#"{
        "Focus": {
            "prefix": [
                {"family":"IncreasedEnergyShield","tags":["defences","energy_shield"],"tiers":[
                    {"ilvl":75,"weight":1000,"str":"(100—110)% increased Energy Shield","name":"Unfaltering"}
                ]},
                {"family":"FlatEnergyShield","tags":["defences","energy_shield"],"tiers":[
                    {"ilvl":72,"weight":1000,"str":"+(50—60) to maximum Energy Shield","name":"Resplendent"}
                ]},
                {"family":"Mana","tags":["mana"],"tiers":[
                    {"ilvl":60,"weight":1000,"str":"+(80—100) to maximum Mana","name":"Sapphire"}
                ]}
            ],
            "suffix": [
                {"family":"CastSpeed","tags":["caster","speed"],"tiers":[
                    {"ilvl":70,"weight":1000,"str":"(25—30)% increased Cast Speed","name":"of Fame"}
                ]},
                {"family":"FireResistance","tags":["elemental","fire","resistance"],"tiers":[
                    {"ilvl":65,"weight":1000,"str":"+(35—40)% to Fire Resistance","name":"of the Furnace"}
                ]},
                {"family":"ColdResistance","tags":["elemental","cold","resistance"],"tiers":[
                    {"ilvl":65,"weight":1000,"str":"+(35—40)% to Cold Resistance","name":"of the Ice"}
                ]}
            ]
        }
    }"#;
    Poe2Db::load_from_str(json)
}

/// Fix 13A: `Annul + Perf. Aug` (`0.654d`) MUST be pruned on an unfractured `0.15d` `NormalBase`
/// Magic item (buying a fresh `0.15d` white base + `0.041d` `Perf. Transmute` = `0.191d` strictly
/// dominates), while remaining 100% available on a `9.40d` `NormalBase` AND on a Fractured Magic item.
#[test]
fn fix13a_dominated_annul_aug_pruned_on_cheap_normal_base_kept_on_expensive_and_fractured() {
    let prices = make_live_like_prices();
    let pdb = minimal_focus_pdb().expect("valid minimal Focus poe2db");

    let unfrac_magic_txt = "\
Item Class: Foci
Rarity: Magic
Oracular Focus
--------
Energy Shield: 85
--------
Item Level: 81
--------
+85 to maximum Mana";
    let frac_magic_txt = "\
Item Class: Foci
Rarity: Magic
Oracular Focus
--------
Energy Shield: 85
--------
Item Level: 81
--------
105% increased Energy Shield (fractured)
+36% to Fire Resistance
--------
Fractured Item";

    let parsed_unfrac = parse_poe2_item(unfrac_magic_txt, &pdb).expect("parse unfrac magic");
    let parsed_frac = parse_poe2_item(frac_magic_txt, &pdb).expect("parse frac magic");

    assert!(
        is_dominated_normal_base_annul_aug(&parsed_unfrac, Some(0.15), 0.654, 70, &prices),
        "Fix 13A: Annul + Perf. Aug (0.654d) must be dominated on 0.15d unfractured NormalBase"
    );
    assert!(
        !is_dominated_normal_base_annul_aug(&parsed_unfrac, Some(9.40), 0.654, 70, &prices),
        "Fix 13A: Annul + Perf. Aug (0.654d) must remain legal on 9.40d NormalBase"
    );
    assert!(
        !is_dominated_normal_base_annul_aug(&parsed_frac, Some(0.15), 0.654, 70, &prices),
        "Fix 13A: Annul + Perf. Aug must remain legal on a Fractured Magic item regardless of base price"
    );

    let cheap_nb = V3PriceVerdict {
        fair_div: 0.15,
        fast_div: 0.13,
        as_is_ml_div: 0.15,
        source: V3PriceSource::LocalModel,
        liquidity_note: Some("Normal base floor (i81+, n=10/40 listed, poe2way)".into()),
        ..Default::default()
    };
    let (cheap_moves, _) =
        generate_candidate_moves(&parsed_unfrac, unfrac_magic_txt, &pdb, &prices, &cheap_nb);
    assert!(
        !cheap_moves.iter().any(|m| m.move_id.starts_with("magic_annul_augment")),
        "Fix 13A: cheap 0.15d unfractured NormalBase must NOT emit magic_annul_augment*, got {:?}",
        cheap_moves.iter().map(|m| &m.move_id).collect::<Vec<_>>()
    );

    let expensive_nb = V3PriceVerdict {
        fair_div: 9.40,
        fast_div: 8.80,
        as_is_ml_div: 9.40,
        source: V3PriceSource::LocalModel,
        liquidity_note: Some("Normal base floor (i81+ 2S, n=10/40 listed, poe2way)".into()),
        ..Default::default()
    };
    let (exp_moves, _) =
        generate_candidate_moves(&parsed_unfrac, unfrac_magic_txt, &pdb, &prices, &expensive_nb);
    assert!(
        exp_moves.iter().any(|m| m.move_id == "magic_annul_augment"),
        "Fix 13A: expensive 9.40d NormalBase must keep magic_annul_augment"
    );

    let (frac_moves, _) =
        generate_candidate_moves(&parsed_frac, frac_magic_txt, &pdb, &prices, &cheap_nb);
    assert!(
        frac_moves.iter().any(|m| m.move_id == "magic_annul_augment"),
        "Fix 13A: Fractured Magic item must keep magic_annul_augment even at 0.15d"
    );
}

/// Fix 13B: PoE2 1.0 has no Orb of Scouring — a bricked `29% ES` Magic miss on a `0.1243d`
/// `Ancestral Tiara i82 0S` (`annul_div = 0.44d`) caps strictly `< 0.5 * base_price_div` (`<= 0.05d`),
/// while a `9.40d` multi-div base allows honest Annul recovery up to `8.96d`.
#[test]
fn fix13b_no_scouring_orb_magic_miss_cap_on_cheap_and_expensive_bases() {
    let cheap_base = 0.1243_f64;
    let annul_div = 0.44_f64;
    let cheap_cap = normal_base_magic_miss_cap(cheap_base, annul_div);
    assert!(
        cheap_cap < cheap_base * 0.5 && cheap_cap <= 0.05,
        "Fix 13B: cheap 0.1243d base Magic miss cap must be < 0.5 * base (<= 0.05d), got {cheap_cap:.4}d"
    );
    let expensive_cap = normal_base_magic_miss_cap(9.40, annul_div);
    assert!(
        (expensive_cap - 8.96).abs() < 1e-4,
        "Fix 13B: expensive 9.40d base must allow Annul recovery up to 8.96d, got {expensive_cap:.4}d"
    );

    let bricked_magic = "\
Item Class: Helmets
Rarity: Magic
Ancestral Tiara
--------
Energy Shield: 120
--------
Item Level: 82
--------
29% increased Energy Shield";

    let transmute_mv = CandidateMove {
        move_id: "magic_transmute".into(),
        short_name: "Perf. Transmute".into(),
        action_label: "Perfect Orb of Transmutation".into(),
        badge: "MAGIC".into(),
        cost_div: 0.041,
        outcomes: vec![CandidateOutcome {
            label: "Miss 29% increased Energy Shield".into(),
            prob: 1.0,
            is_hit: false,
            synthesized_text: Some(bricked_magic.into()),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        }],
        ..Default::default()
    };
    let stop_mv = CandidateMove {
        move_id: "stop".into(),
        short_name: "Sell As-Is".into(),
        action_label: "STOP".into(),
        badge: "STOP".into(),
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome {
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
    let cands = vec![stop_mv, transmute_mv];
    let col = collect_unique_outcome_texts(&cands, 8);
    let batch_prices = vec![Some(0.30)]; // Raw ML overprices bricked 29% ES Magic at 0.30d

    let cheap_pricing = V3PriceVerdict {
        fair_div: cheap_base,
        fast_div: cheap_base * 0.9,
        as_is_ml_div: 0.1243,
        source: V3PriceSource::LocalModel,
        liquidity_note: Some("Normal base floor (i82+, n=10/40 listed, poe2way)".into()),
        ..Default::default()
    };
    let policy_cont = PolicyContinuations {
        annul_div: Some(annul_div),
        ..Default::default()
    };
    let (ranked, _) = score_candidates_with_policy_and_cycles(
        &cands,
        &cheap_pricing,
        0.05,
        &col,
        &batch_prices,
        &policy_cont,
        true,
    );
    let tm = ranked
        .iter()
        .find(|m| m.move_id == "magic_transmute")
        .expect("transmute ranked");
    assert!(
        tm.outcomes[0].value_div <= 0.05 && tm.outcomes[0].value_div < cheap_base * 0.5,
        "Fix 13B: bricked Magic miss on 0.1243d base must cap <= 0.05d (NOT 0.1243d!), got {:.4}d",
        tm.outcomes[0].value_div
    );
}

/// Fix 13C: Bare 2-mod Rare matched purely against finished 6-mod comps must receive real
/// unpaid-mod discounting (strictly below the p50 median of finished 6-mod comps, <= p25).
#[test]
fn fix13c_bare_two_mod_rare_unpaid_discount_and_p25_ceiling_cap() {
    let epd = 250.0_f64;
    let mut slot = SlotFactorModel::default();
    slot.comp_base_types = vec!["Arcane Raiment".into()];
    slot.comp_feature_vocab = vec![
        "Energy Shield: #".into(),
        "Rune Sockets: #".into(),
        "+#% to Fire Resistance".into(),
        "+#% to Cold Resistance".into(),
        "+#% to Chaos Resistance".into(),
        "+# to maximum Life".into(),
        "__affix_count__".into(),
    ];

    // 48 finished 6-mod 3S Arcane Raiments spanning 0.08d .. 2.00d (so k_max = 12 like prod slots).
    let prices_div = [0.08, 0.10, 0.12, 0.14, 0.25, 0.45, 0.55, 0.70, 0.90, 1.20, 1.60, 2.00];
    for rep in 0..4 {
        for (i, &p_div) in prices_div.iter().enumerate() {
            slot.comp_prototypes.push(CompPrototype {
                base_type_id: 0,
                ln_clear_ex: (p_div * epd).ln() as f32,
                model_ln_ex: (0.50 * epd).ln() as f32,
                total_score: 3.5,
                sample_weight: 1.0,
                observed_epoch_s: 1_800_000_000 - ((rep * 12 + i) as u64) * 60,
                val_feats: vec![
                    (0, 1.8),
                    (1, 1.7),
                    (2, 0.08),
                    (3, 0.08),
                    (4, 0.15),
                    (5, 0.06),
                    (6, 6.0),
                ],
            });
        }
    }
    // Add enough prototypes (>= 30) so `density_clamp` is active identically to production slots.
    for j in 0..20 {
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: (0.02 * epd).ln() as f32,
            model_ln_ex: (0.02 * epd).ln() as f32,
            total_score: 0.5,
            sample_weight: 1.0,
            observed_epoch_s: 1_800_000_000 - 2000 - (j as u64) * 60,
            val_feats: vec![(0, 0.3), (6, 6.0)],
        });
    }

    let q_feats_2mod: Vec<(&str, f64)> = vec![("Energy Shield: #", 1.8), ("Rune Sockets: #", 1.7)];
    let q_ctx_2mod = CompQueryContext {
        is_non_rare: false,
        is_exc_sockets: Some(true),
        explicit_affix_count: Some(2),
    };
    let q_model_ln = (0.60 * epd).ln();
    let (ln_comp, summary) = slot
        .predict_comp_bracket_with_context(
            "Arcane Raiment",
            q_model_ln,
            &q_feats_2mod,
            epd,
            (CompBracketConfig::default(), None),
            q_ctx_2mod,
        )
        .expect("comp bracket returned");
    let bracket_div = ln_comp.exp() / epd;
    assert_eq!(summary.n_floor, 0);
    assert_eq!(summary.n_unpaid_mod_ceiling, summary.n_ceiling);
    assert!(
        bracket_div <= 0.15,
        "Fix 13C: bare 2-mod Rare matched purely against 6-mod comps (0.08..2.00d, p25=0.14d) must discount <= 0.15d (NOT 0.50d median!), got {bracket_div:.4}d ({summary:?})"
    );

    // Iter 14 refinement: Normal/Magic craft bases (`is_non_rare: true`) must NOT be crushed to
    // the bare-Rare p25 floor when matched against 6-mod Rare comps in the same Exceptional tier.
    let q_ctx_normal = CompQueryContext {
        is_non_rare: true,
        is_exc_sockets: Some(true),
        explicit_affix_count: Some(0),
    };
    let (ln_comp_norm, _) = slot
        .predict_comp_bracket_with_context(
            "Arcane Raiment",
            q_model_ln,
            &q_feats_2mod,
            epd,
            (CompBracketConfig::default(), None),
            q_ctx_normal,
        )
        .expect("normal base comp bracket returned");
    let norm_div = ln_comp_norm.exp() / epd;
    assert!(
        norm_div > bracket_div * 1.5,
        "Iter 14: Normal Exceptional craft base ({norm_div:.4}d) must stay above bare-Rare p25 cap ({bracket_div:.4}d)"
    );
}

/// Fix 13D: `select_top_outcomes_by_ev` MUST rank a `1.6%` hit at `8.76d` (`EV = 0.1402d`) first,
/// ahead of `4` trash misses (`24.6%` at `0.0008d`, `EV = 0.0002d`), before truncating to 4 items.
#[test]
fn fix13d_top_outcomes_ranks_ev_driving_hit_ahead_of_trash_misses() {
    let outcomes = vec![
        OutcomeDetail {
            label: "Miss 1".into(),
            prob: 0.246,
            value_div: 0.0008,
            is_hit: false,
            synthesized_text: None,
            continuation_confidence: None,
        },
        OutcomeDetail {
            label: "Miss 2".into(),
            prob: 0.246,
            value_div: 0.0008,
            is_hit: false,
            synthesized_text: None,
            continuation_confidence: None,
        },
        OutcomeDetail {
            label: "Miss 3".into(),
            prob: 0.246,
            value_div: 0.0008,
            is_hit: false,
            synthesized_text: None,
            continuation_confidence: None,
        },
        OutcomeDetail {
            label: "Miss 4".into(),
            prob: 0.246,
            value_div: 0.0008,
            is_hit: false,
            synthesized_text: None,
            continuation_confidence: None,
        },
        OutcomeDetail {
            label: "Hit +2 Minion Skills -> Regal".into(),
            prob: 0.016,
            value_div: 8.76,
            is_hit: true,
            synthesized_text: None,
            continuation_confidence: None,
        },
    ];

    let top = select_top_outcomes_by_ev(&outcomes, 4);
    assert_eq!(top.len(), 4);
    assert!(
        top[0].is_hit && (top[0].value_div - 8.76).abs() < 1e-4 && (top[0].prob_pct - 1.6).abs() < 1e-4,
        "Fix 13D: 1.6% hit at 8.76d (EV=0.14d) MUST rank first in top_outcomes, got {top:?}"
    );
}

/// Fix 15A: A `1–2`-mod Magic item (`eff_q_affix >= 1`) matched purely against finished `5–6`-mod
/// Rares (`n_non_rare_comps == 0`, `n_unpaid_mod_ceiling > 0`) MUST receive the exact same
/// `unpaid_discount` (`0.28 * missing`) + `p25` density cap as a bare `1–3`-mod Rare (`<= 1.5d`,
/// NOT `3.15d`!), while a `0-mod Normal` base (`eff_q_affix == 0`) AND a `Magic` item with real
/// `Magic` comps (`n_non_rare_comps > 0`) remain 100% exempt.
#[test]
fn fix15a_magic_zero_non_rare_comps_discounted_while_normal_and_magic_comped_exempt() {
    let epd = 250.0_f64;
    let mut slot = SlotFactorModel::default();
    slot.comp_base_types = vec!["Ornate Gauntlets".into()];
    slot.comp_feature_vocab = vec![
        "Armour: #".into(),
        "Rune Sockets: #".into(),
        "+# to Strength".into(),
        "+# to maximum Life".into(),
        "+#% to Fire Resistance".into(),
        "+#% to Cold Resistance".into(),
        "+#% to Chaos Resistance".into(),
        "#% increased Attack Speed".into(),
        "Item Rarity: Magic".into(),
        "__affix_count__".into(),
    ];

    // 12 finished 6-mod 2S Ornate Gauntlets spanning 2.0d .. 62.0d (matching the Iter 14 live
    // probe `Ceil 2.00d-62.00d (12) -> 3.15d`), plus 36 older/non-matching prototypes so
    // `n_eligible >= 30` activates `density_clamp` identically to production slots.
    let rare_prices_div = [2.0, 2.0, 2.1, 2.2, 2.5, 2.8, 3.1, 3.4, 3.8, 4.5, 6.0, 62.0];
    for (i, &p_div) in rare_prices_div.iter().enumerate() {
        let ln_p = (p_div * epd).ln() as f32;
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: ln_p,
            model_ln_ex: ln_p,
            total_score: 2.3,
            sample_weight: 1.0,
            observed_epoch_s: 1_800_000_000 - (i as u64) * 60,
            val_feats: vec![
                (0, 0.9),
                (1, 1.0),
                (2, 0.15),
                (3, 0.15),
                (4, 0.06),
                (5, 0.06),
                (6, 0.06),
                (7, 0.06),
                (9, 6.0),
            ],
        });
    }
    for j in 0..36 {
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: (0.05 * epd).ln() as f32,
            model_ln_ex: (0.05 * epd).ln() as f32,
            total_score: 0.4,
            sample_weight: 1.0,
            observed_epoch_s: 1_800_000_000 - 10_000 - (j as u64) * 60,
            val_feats: vec![(0, 0.2), (9, 6.0)],
        });
    }

    let q_feats_magic_2mod: Vec<(&str, f64)> = vec![
        ("Armour: #", 0.9),
        ("Rune Sockets: #", 1.0),
        ("+# to Strength", 0.15),
        ("+# to maximum Life", 0.15),
    ];
    let q_model_ln = (2.10 * epd).ln();

    // 1) 2-mod Magic 2S Glove (`eff_q_affix = 2`, `n_non_rare_comps = 0`) against 12 6-mod Rares.
    let q_ctx_magic_2mod = CompQueryContext {
        is_non_rare: true,
        is_exc_sockets: Some(true),
        explicit_affix_count: Some(2),
    };
    let (ln_magic, sum_magic) = slot
        .predict_comp_bracket_with_context(
            "Ornate Gauntlets",
            q_model_ln,
            &q_feats_magic_2mod,
            epd,
            (CompBracketConfig::default(), None),
            q_ctx_magic_2mod,
        )
        .expect("2-mod Magic bracket returned");
    let magic_div = ln_magic.exp() / epd;
    assert_eq!(sum_magic.n_non_rare_comps, 0);
    assert_eq!(sum_magic.n_floor, 0);
    assert_eq!(sum_magic.n_unpaid_mod_ceiling, sum_magic.n_ceiling);
    assert!(
        magic_div <= 1.50,
        "Fix 15A: 2-mod Magic 2S Glove vs 12 6-mod Rares (2.0..62.0d, n_non_rare_comps=0) must apply unpaid_discount + p25 cap (<= 1.50d, NOT ~3.15d!), got {magic_div:.4}d ({sum_magic:?})"
    );

    // 2) Control A: 0-mod Normal 2S base (`eff_q_affix = 0`) stays 100% exempt (no bare-unpaid crush).
    let q_ctx_normal_0mod = CompQueryContext {
        is_non_rare: true,
        is_exc_sockets: Some(true),
        explicit_affix_count: Some(0),
    };
    let (ln_norm, sum_norm) = slot
        .predict_comp_bracket_with_context(
            "Ornate Gauntlets",
            (2.80 * epd).ln(),
            &[("Armour: #", 0.9), ("Rune Sockets: #", 1.0)],
            epd,
            (CompBracketConfig::default(), None),
            q_ctx_normal_0mod,
        )
        .expect("0-mod Normal bracket returned");
    let norm_div = ln_norm.exp() / epd;
    assert!(
        norm_div > magic_div * 1.4,
        "Fix 15A control A: 0-mod Normal 2S base ({norm_div:.4}d, {sum_norm:?}) must stay exempt above discounted 2-mod Magic ({magic_div:.4}d)"
    );

    // 3) Control B: Magic item WITH real Magic comps (`n_non_rare_comps > 0`) stays 100% exempt.
    let mut slot_with_magic = slot.clone();
    for m in 0..4 {
        slot_with_magic.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: (3.20 * epd).ln() as f32,
            model_ln_ex: (3.20 * epd).ln() as f32,
            total_score: 2.0,
            sample_weight: 1.0,
            observed_epoch_s: 1_800_000_000 - (m as u64) * 30,
            val_feats: vec![
                (0, 0.9),
                (1, 1.0),
                (2, 0.15),
                (3, 0.15),
                (8, 0.0), // Item Rarity: Magic structural marker
                (9, 2.0),
            ],
        });
    }
    let (ln_magic_comped, sum_magic_comped) = slot_with_magic
        .predict_comp_bracket_with_context(
            "Ornate Gauntlets",
            q_model_ln,
            &q_feats_magic_2mod,
            epd,
            (CompBracketConfig::default(), None),
            q_ctx_magic_2mod,
        )
        .expect("Magic-comped bracket returned");
    let magic_comped_div = ln_magic_comped.exp() / epd;
    assert!(
        sum_magic_comped.n_non_rare_comps > 0,
        "Fix 15A control B: real Magic comps must appear in top_k, got {sum_magic_comped:?}"
    );
    assert!(
        magic_comped_div > magic_div * 1.5,
        "Fix 15A control B: Magic item with real Magic comps ({magic_comped_div:.4}d, n_non_rare={}) must remain exempt above discounted zero-Magic-comp bracket ({magic_div:.4}d)",
        sum_magic_comped.n_non_rare_comps
    );
}
