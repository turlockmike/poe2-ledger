//! Comprehensive unit & integration test suite for `poe2-craft-sim`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use poe2_craft_solver::{Draw, DrawMod, with_rerolls};
use poe2_craft_sim::{
    AffixSide, CraftMechanic, CurrencyGrade, FunnelRecipe, FunnelReport, FunnelStep, MarkovChain,
    MarkovError, MarkovSolution, MarkovTransition, OddsReport, OddsRequest, Poe2Db,
    SensitivityTarget, SimRng, SolverPrices, SweetspotReport, SweetspotRequest, analyze_sweetspot,
    compute_odds, compute_odds_with_prices, confidence_tries,
    invert_matrix, sensitivity_sweep, simulate_funnel, simulate_funnel_default,
    solve_linear_system, two_draw_hit_prob,
};

fn approx_eq(a: f64, b: f64, tol: f64) {
    assert!(
        (a - b).abs() <= tol,
        "expected {a} to be within {tol} of {b} (diff = {})",
        (a - b).abs()
    );
}

fn synthetic_db() -> Poe2Db {
    // Carefully constructed synthetic slot matching `poe2db_1_0.json` schema:
    // Prefixes:
    //   - MovementVelocity: T1 ilvl 82 w=1000, T2 ilvl 65 w=1000, T3 ilvl 30 w=1000
    //   - TargetLowUnlock:  T1 ilvl 65 w=1000, T2 ilvl 30 w=1000
    //   - JunkEarly:        T1 ilvl 40 w=2000, T2 ilvl 10 w=2000
    //   - DilutionTrap75:   T1 ilvl 75 w=6000
    //   - DilutionTrap82:   T1 ilvl 82 w=4000
    //   - ZeroWeightMod:    T1 ilvl 1  w=0
    // Suffixes:
    //   - FireResistance:   T1 ilvl 75 w=1000, T2 ilvl 50 w=1000, T3 ilvl 20 w=1000
    //   - ColdResistance:   T1 ilvl 75 w=1000, T2 ilvl 50 w=1000
    //   - JunkSuffix:       T1 ilvl 10 w=2000
    let json = r#"{
      "Boots (INT)": {
        "prefix": [
          {
            "family": "MovementVelocity",
            "tags": ["speed"],
            "tiers": [
              {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"},
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "30% increased Movement Speed", "name": "Cheetah's"},
              {"ilvl": 30, "weight": 1000, "weight_known": true, "str": "20% increased Movement Speed", "name": "Gazelle's"}
            ]
          },
          {
            "family": "TargetLowUnlock",
            "tags": ["defence"],
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "+(60-80) to maximum Energy Shield", "name": "Dazzling"},
              {"ilvl": 30, "weight": 1000, "weight_known": true, "str": "+(20-35) to maximum Energy Shield", "name": "Glimmering"}
            ]
          },
          {
            "family": "JunkEarly",
            "tags": ["life"],
            "tiers": [
              {"ilvl": 40, "weight": 2000, "weight_known": true, "str": "+(40-59) to maximum Life", "name": "Stalwart"},
              {"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+(10-19) to maximum Life", "name": "Hale"}
            ]
          },
          {
            "family": "DilutionTrap75",
            "tags": ["mana"],
            "tiers": [
              {"ilvl": 75, "weight": 6000, "weight_known": true, "str": "+(80-100) to maximum Mana", "name": "Beryl"}
            ]
          },
          {
            "family": "DilutionTrap82",
            "tags": ["thorns"],
            "tiers": [
              {"ilvl": 82, "weight": 4000, "weight_known": true, "str": "Reflects 50 Physical Damage", "name": "Spiked"}
            ]
          },
          {
            "family": "ZeroWeightMod",
            "tags": [],
            "tiers": [
              {"ilvl": 1, "weight": 0, "weight_known": true, "str": "0 weight placeholder", "name": "Zero"}
            ]
          }
        ],
        "suffix": [
          {
            "family": "FireResistance",
            "tags": ["fire", "resistance"],
            "tiers": [
              {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(41-45)% to Fire Resistance", "name": "of the Magma"},
              {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(31-35)% to Fire Resistance", "name": "of the Furnace"},
              {"ilvl": 20, "weight": 1000, "weight_known": true, "str": "+(16-20)% to Fire Resistance", "name": "of the Hearth"}
            ]
          },
          {
            "family": "ColdResistance",
            "tags": ["cold", "resistance"],
            "tiers": [
              {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(41-45)% to Cold Resistance", "name": "of the Yeti"},
              {"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(31-35)% to Cold Resistance", "name": "of the Penguin"}
            ]
          },
          {
            "family": "JunkSuffix",
            "tags": ["attribute"],
            "tiers": [
              {"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+(8-12) to Dexterity", "name": "of the Mongoose"}
            ]
          }
        ]
      }
    }"#;
    Poe2Db::load_from_str(json).expect("valid synthetic poe2db json")
}

fn uniform_three_family_db() -> Poe2Db {
    // 3 prefix families: Target (1000), MissA (2000), MissB (2000); total = 5000
    // 2 suffix families: SufTarget (1000), SufMiss (3000); total = 4000
    let json = r#"{
      "Ring": {
        "prefix": [
          {
            "family": "TargetFam",
            "tags": ["attack"],
            "tiers": [{"ilvl": 50, "weight": 1000, "weight_known": true, "str": "Adds 10 to 20 Phys", "name": "Flaring"}]
          },
          {
            "family": "MissA",
            "tags": ["mana"],
            "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+20 Mana", "name": "Beryl"}]
          },
          {
            "family": "MissB",
            "tags": ["life"],
            "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+20 Life", "name": "Hale"}]
          }
        ],
        "suffix": [
          {
            "family": "SufTarget",
            "tags": ["resistance"],
            "tiers": [{"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+40% Fire Res", "name": "of Magma"}]
          },
          {
            "family": "SufMiss",
            "tags": ["attribute"],
            "tiers": [{"ilvl": 10, "weight": 3000, "weight_known": true, "str": "+10 Int", "name": "of Owl"}]
          }
        ]
      }
    }"#;
    Poe2Db::load_from_str(json).expect("valid ring db")
}

#[test]
fn test_exact_single_step_odds_blocking_and_costs() {
    let db = synthetic_db();
    // At ilvl 75, Suffixes are:
    //   FireResistance: T1 (1000) + T2 (1000) + T3 (1000) = 3000
    //   ColdResistance: T1 (1000) + T2 (1000) = 2000
    //   JunkSuffix:     T1 (2000) = 2000
    //   Total = 7000; Target FireResistance T1..=T2 = 2000 -> p = 2/7
    let mut req = OddsRequest::exalt(
        "Boots (INT)",
        75,
        AffixSide::Suffix,
        vec!["FireResistance".to_string()],
    );
    req.max_tier = Some(2);
    req.attempt_cost_div = Some(0.5);

    let rep = compute_odds(&db, &req);
    approx_eq(rep.target_weight, 2000.0, 1e-9);
    approx_eq(rep.total_weight, 7000.0, 1e-9);
    approx_eq(rep.hit_prob, 2.0 / 7.0, 1e-12);
    approx_eq(rep.expected_attempts.unwrap(), 3.5, 1e-12);
    // 1 - (5/7)^3 = 1 - 125/343 = 0.6355685 >= 0.63 -> ci_63 == 3
    assert_eq!(rep.ci_63, Some(3));
    // 1 - (5/7)^5 = 1 - 3125/16807 = 0.81406 >= 0.80, (5/7)^4 = 0.2603 (0.7397 < 0.80) -> ci_80 == 5
    assert_eq!(rep.ci_80, Some(5));
    // 1 - (5/7)^7 = 0.9054 >= 0.90 -> ci_90 == 7
    assert_eq!(rep.ci_90, Some(7));
    approx_eq(rep.expected_cost_div.unwrap(), 1.75, 1e-12);
    approx_eq(rep.ci_80_cost_div.unwrap(), 2.5, 1e-12);
    assert!(rep.block_impact.is_none());

    // Now block JunkSuffix (case-insensitively!): total drops 7000 -> 5000, hit prob jumps 2/7 -> 2/5 = 0.40
    req.blocked_groups = vec!["junksuffix".to_string()];
    let rep_blk = compute_odds(&db, &req);
    approx_eq(rep_blk.total_weight, 5000.0, 1e-9);
    approx_eq(rep_blk.hit_prob, 0.4, 1e-12);
    let bi = rep_blk.block_impact.expect("block impact present");
    approx_eq(bi.weight_removed, 2000.0, 1e-9);
    approx_eq(bi.unblocked_prob, 2.0 / 7.0, 1e-12);
    approx_eq(bi.blocked_prob, 0.4, 1e-12);
    approx_eq(bi.gain_pct, 40.0, 1e-9);

    // PoE2 family retention under Perfect Exalt (min_ilvl = 50):
    // JunkSuffix only has ilvl 10 -> family retention keeps its highest tier (2000)!
    // FireResistance drops T3 (ilvl 20), keeping T1 (75) & T2 (50) = 2000.
    // ColdResistance keeps T1 (75) & T2 (50) = 2000.
    // Total = 6000, target T1-T2 FireResistance = 2000 -> p = 1/3.
    let mut req_perf = OddsRequest::exalt(
        "Boots (INT)",
        75,
        AffixSide::Suffix,
        vec!["FireResistance".to_string()],
    );
    req_perf.max_tier = Some(2);
    req_perf.mechanic = CraftMechanic::Exalt {
        grade: CurrencyGrade::Perfect,
        greater_exalt_omen: false,
    };
    let prices = SolverPrices::test_fixture();
    let rep_perf = compute_odds_with_prices(&db, &req_perf, &prices);
    approx_eq(rep_perf.total_weight, 6000.0, 1e-9);
    approx_eq(rep_perf.hit_prob, 1.0 / 3.0, 1e-12);
    assert!(rep_perf.attempt_cost_div > 0.0);
    assert!(rep_perf.expected_cost_div.unwrap() > 0.0);
}

#[test]
fn test_greater_exalt_two_draw_identity() {
    // 1. Algebraic identity 1 - (1 - p1)(1 - p2)
    for (p1, p2) in [(0.0, 0.25), (0.2, 0.3), (0.5, 0.5), (1.0, 0.1), (0.12, 0.0)] {
        let expected = 1.0 - (1.0 - p1) * (1.0 - p2);
        approx_eq(two_draw_hit_prob(p1, p2), expected, 1e-15);
    }

    // 2. Exact pool-based 2-draw without replacement:
    //    TargetFam = 1000, MissA = 2000, MissB = 2000 (total = 5000).
    //    Draw 1: p1 = 1000 / 5000 = 0.2.
    //    Given miss on draw 1 (either MissA or MissB, both weight 2000):
    //    Remaining weight = 5000 - 2000 = 3000, so p2 = 1000 / 3000 = 1/3.
    //    Exact 2-draw prob = 1 - (1 - 0.2) * (1 - 1/3) = 1 - 0.8 * (2/3) = 7/15.
    let db = uniform_three_family_db();
    let mut req = OddsRequest::exalt(
        "Ring",
        82,
        AffixSide::Prefix,
        vec!["TargetFam".to_string()],
    );
    req.mechanic = CraftMechanic::Exalt {
        grade: CurrencyGrade::Normal,
        greater_exalt_omen: true,
    };
    let rep = compute_odds(&db, &req);
    approx_eq(rep.draw1_prob, 0.2, 1e-12);
    let p2 = rep
        .draw2_conditional_prob
        .expect("draw2 conditional prob present");
    approx_eq(p2, 1.0 / 3.0, 1e-12);
    approx_eq(rep.hit_prob, 7.0 / 15.0, 1e-12);
    approx_eq(
        rep.hit_prob,
        1.0 - (1.0 - rep.draw1_prob) * (1.0 - p2),
        1e-15,
    );

    // 3. Slot saturation test: open_prefixes = 1, open_suffixes = 1, side = Both.
    //    Target is prefix TargetFam (1000). Total pool = 5000 (P) + 4000 (S) = 9000.
    //    Draw 1: p1 = 1000/9000.
    //    If draw 1 hits prefix miss (MissA or MissB, prob 4000/9000): rem_open_p = 0 -> p_hit2 = 0!
    //    If draw 1 hits SufTarget (1000/9000) or SufMiss (3000/9000): rem_open_s = 0, rem_open_p = 1 ->
    //      draw 2 forced onto prefixes -> p_hit2 = 1000 / 5000 = 0.2.
    //    Exact hit prob = 1000/9000 + (4000/9000) * 0.2 = 1800/9000 = 0.2!
    let mut req_sat = OddsRequest::exalt(
        "Ring",
        82,
        AffixSide::Both,
        vec!["TargetFam".to_string()],
    );
    req_sat.open_prefixes = Some(1);
    req_sat.open_suffixes = Some(1);
    req_sat.mechanic = CraftMechanic::Exalt {
        grade: CurrencyGrade::Normal,
        greater_exalt_omen: true,
    };
    let rep_sat = compute_odds(&db, &req_sat);
    approx_eq(rep_sat.draw1_prob, 1.0 / 9.0, 1e-12);
    approx_eq(rep_sat.hit_prob, 0.2, 1e-12);
    let p2_sat = rep_sat.draw2_conditional_prob.unwrap();
    approx_eq(
        rep_sat.hit_prob,
        1.0 - (1.0 - rep_sat.draw1_prob) * (1.0 - p2_sat),
        1e-15,
    );
}

#[test]
fn test_poe2_1_0_mechanics_desecrate_forgemark_essence_bloodvial() {
    // Desecrate 3-choice without family replacement:
    // 4 families: Target (1000), M1 (1000), M2 (1000), M3 (1000).
    // P(miss all 3 draws) = (3/4)*(2/3)*(1/2) = 1/4 -> P(hit) = 3/4 = 0.75.
    // With 1 Abyssal Echoes reroll: 1 - (1/4)^2 = 15/16 = 0.9375.
    let mods: Vec<DrawMod> = ["Target", "M1", "M2", "M3"]
        .map(|f| DrawMod { groups: f.into(), weight: 1000.0, weight_known: true, desecrated_only: false })
        .into();
    let p_des_0 = Draw::well(&mods, false, 3).hit_prob(|i| i == 0);
    let p_des_1 = with_rerolls(p_des_0, 1);
    approx_eq(p_des_0, 0.75, 1e-12);
    approx_eq(p_des_1, 0.9375, 1e-12);

    // Via compute_odds with Desecrate on 3-family Ring prefix (3 choices out of 3 families -> guaranteed 1.0!)
    let db = uniform_three_family_db();
    let mut req_des = OddsRequest::exalt("Ring", 82, AffixSide::Prefix, vec!["TargetFam".to_string()]);
    req_des.mechanic = CraftMechanic::Desecrate {
        ancient_bone: false,
        echoes: 0,
        choices: 3,
    };
    approx_eq(compute_odds(&db, &req_des).hit_prob, 1.0, 1e-12);

    // Forgemark (Greater i35) on full-slot item still evaluates replacement cleanly
    let mut req_fm = OddsRequest::exalt("Ring", 82, AffixSide::Prefix, vec!["TargetFam".to_string()]);
    req_fm.open_prefixes = Some(0);
    req_fm.mechanic = CraftMechanic::Forgemark {
        grade: CurrencyGrade::Greater,
    };
    approx_eq(compute_odds(&db, &req_fm).hit_prob, 0.2, 1e-12);

    // Essence deterministic craft
    let mut req_ess = OddsRequest::exalt(
        "Boots (INT)",
        82,
        AffixSide::Suffix,
        vec!["EssenceOfHorror".to_string()],
    );
    req_ess.mechanic = CraftMechanic::Essence {
        guaranteed_family: "EssenceOfHorror".to_string(),
    };
    approx_eq(compute_odds(&db, &req_ess).hit_prob, 1.0, 1e-12);
    req_ess.blocked_groups = vec!["EssenceOfHorror".to_string()];
    approx_eq(compute_odds(&db, &req_ess).hit_prob, 0.0, 1e-12);

    // Bloodvial (explicit min_item_ilvl gate)
    let mut req_bv = OddsRequest::exalt("Boots (INT)", 70, AffixSide::Suffix, vec!["Bloodmark".to_string()]);
    req_bv.mechanic = CraftMechanic::Bloodvial {
        total_candidates: 8,
        matching_candidates: 2,
        min_item_ilvl: 75,
        sevira: false,
    };
    approx_eq(compute_odds(&db, &req_bv).hit_prob, 0.0, 1e-12);
    req_bv.ilvl = 75;
    approx_eq(compute_odds(&db, &req_bv).hit_prob, 0.25, 1e-12);
}

#[test]
fn test_sweetspot_dilution_detection_synthetic() {
    let db = synthetic_db();
    // TargetLowUnlock T1 unlocks at ilvl 65 (weight 1000).
    // At ilvl 65: MovementVelocity (T2+T3 = 2000), TargetLowUnlock (T1+T2 = 2000), JunkEarly (4000) -> total = 8000, hit = 1000 -> 12.5%.
    // At ilvl 75: DilutionTrap75 (+6000) unlocks -> total = 14000 -> hit drops to 1000/14000 = 7.1428%!
    // At ilvl 82: MovementVelocity T1 (+1000) + DilutionTrap82 (+4000) unlock -> total = 19000 -> hit drops to 1000/19000 = 5.263%!
    let req = SweetspotRequest::new(
        "Boots (INT)",
        AffixSide::Prefix,
        vec!["TargetLowUnlock".to_string()],
        Some(1),
    );
    let rep = analyze_sweetspot(&db, &req);

    assert_eq!(rep.unlock_ilvl, Some(65));
    assert_eq!(rep.optimal_ilvl, Some(65));
    approx_eq(rep.optimal_hit_prob, 1000.0 / 8000.0, 1e-12);
    approx_eq(rep.ilvl82_hit_prob, 1000.0 / 19000.0, 1e-12);
    approx_eq(rep.ilvl84_hit_prob, 1000.0 / 19000.0, 1e-12);
    assert!(rep.gain_vs_ilvl82_pct.unwrap() > 130.0);
    assert!(rep.gain_vs_ilvl84_pct.unwrap() > 130.0);

    let cliff = rep
        .worst_dilution_cliff
        .as_ref()
        .expect("worst dilution cliff detected");
    assert_eq!(cliff.from_ilvl, 65);
    assert_eq!(cliff.to_ilvl, 75);
    approx_eq(cliff.added_weight, 6000.0, 1e-9);
    assert!(cliff.added_families.contains(&"DilutionTrap75".to_string()));

    assert!(
        rep.dilution_traps
            .iter()
            .any(|t| t.family == "DilutionTrap75" && (t.avoided_weight - 6000.0).abs() < 1e-6)
    );
    assert!(
        rep.dilution_traps
            .iter()
            .any(|t| t.family == "DilutionTrap82" && (t.avoided_weight - 4000.0).abs() < 1e-6)
    );
    assert!(rep.recommendation.contains("ilvl 65"));
}

#[test]
fn test_sweetspot_optional_live_poe2db() {
    let Ok(path_str) = std::env::var("POE2DB_JSON_PATH") else {
        return;
    };
    let path = Path::new(&path_str);
    if !path.exists() {
        return;
    }
    let db = Poe2Db::load_from_file(path).expect("load live poe2db_1_0.json");
    let req = SweetspotRequest::new(
        "Boots (INT)",
        AffixSide::Prefix,
        vec!["MovementVelocity".to_string()],
        Some(1),
    );
    let rep = analyze_sweetspot(&db, &req);
    assert!(rep.optimal_ilvl.is_some());
    assert!(rep.optimal_hit_prob > 0.0);
    assert!(!rep.breakpoints.is_empty());
    assert!(!rep.recommendation.is_empty());
}

#[test]
fn test_markov_exact_geometric_series_and_counterfactuals() {
    // 1. Direct linear solver & matrix inverse sanity
    let a = vec![vec![2.0, 1.0], vec![1.0, 3.0]];
    let b = vec![5.0, 10.0];
    let x = solve_linear_system(&a, &b).expect("invertible 2x2");
    approx_eq(x[0], 1.0, 1e-12);
    approx_eq(x[1], 3.0, 1e-12);
    let inv = invert_matrix(&a).expect("inverse 2x2");
    approx_eq(inv[0][0], 0.6, 1e-12);
    approx_eq(inv[0][1], -0.2, 1e-12);
    approx_eq(inv[1][0], -0.2, 1e-12);
    approx_eq(inv[1][1], 0.4, 1e-12);

    // 2. Analytic geometric series:
    //    State A retries with prob (1 - p), hits WIN with prob p.
    //    Expected steps = 1/p, expected currency cost = c/p, net EV = payout - base - c/p.
    let p = 0.25_f64;
    let step_cost = 2.0_f64;
    let base_cost = 5.0_f64;
    let payout = 30.0_f64;
    let geom = MarkovChain::new("Geometric Retry", "A", base_cost)
        .add_transient(
            "A",
            "Retry",
            step_cost,
            vec![
                MarkovTransition::new("WIN", p),
                MarkovTransition::new("A", 1.0 - p),
            ],
            None,
        )
        .add_absorbing("WIN", payout);

    let sol = geom.solve().expect("solvable geometric chain");
    approx_eq(sol.expected_steps, 1.0 / p, 1e-12);
    approx_eq(sol.expected_currency_cost, step_cost / p, 1e-12);
    approx_eq(sol.expected_total_cost, base_cost + step_cost / p, 1e-12);
    approx_eq(sol.expected_payout, payout, 1e-12);
    approx_eq(sol.expected_net_ev, payout - base_cost - step_cost / p, 1e-12);
    approx_eq(sol.absorption_probabilities["WIN"], 1.0, 1e-12);

    // 3. Multi-state chain with stop-point counterfactual:
    //    A (cost 1) -> 0.5 B, 0.5 BRICK (payout 0)
    //    B (cost 10) -> 0.4 WIN (payout 40), 0.6 BRICK (payout 0)
    //    From B: continue_ev = 0.4 * 40 - 10 = 6.0.
    //    If we can sell B immediately for 12.0 -> local_delta = +6.0 ("STOP & SELL")!
    //    Global EV baseline = 0.5 * 6.0 - 1.0 - base(2.0) = 0.0.
    //    Global EV if stop at B = 0.5 * 12.0 - 1.0 - base(2.0) = 3.0 -> global_delta = +3.0!
    let chain = MarkovChain::new("Two-Stage Craft", "A", 2.0)
        .add_transient(
            "A",
            "Exalt",
            1.0,
            vec![
                MarkovTransition::new("B", 0.5),
                MarkovTransition::new("BRICK", 0.5),
            ],
            Some(1.0),
        )
        .add_transient(
            "B",
            "Desecrate",
            10.0,
            vec![
                MarkovTransition::new("WIN", 0.4),
                MarkovTransition::new("BRICK", 0.6),
            ],
            Some(12.0),
        )
        .add_absorbing("WIN", 40.0)
        .add_absorbing("BRICK", 0.0);

    let sol2 = chain.solve().expect("two-stage chain solves");
    approx_eq(sol2.expected_net_ev, 0.0, 1e-12);
    approx_eq(sol2.expected_steps, 1.5, 1e-12);
    approx_eq(sol2.absorption_probabilities["WIN"], 0.2, 1e-12);
    approx_eq(sol2.absorption_probabilities["BRICK"], 0.8, 1e-12);

    let cf_b = sol2
        .stop_counterfactuals
        .iter()
        .find(|c| c.state == "B")
        .expect("counterfactual for B");
    approx_eq(cf_b.continue_ev, 6.0, 1e-12);
    approx_eq(cf_b.local_delta, 6.0, 1e-12);
    approx_eq(cf_b.global_ev_if_stop, 3.0, 1e-12);
    approx_eq(cf_b.global_delta, 3.0, 1e-12);
    assert!(cf_b.recommend_stop);
    assert_eq!(cf_b.recommendation, "STOP & SELL");

    // Ad-hoc counterfactual at low sell price (2.0 < continue_ev 6.0) -> CONTINUE
    let cf_low = chain.stop_counterfactual("B", 2.0).expect("ad-hoc cf");
    assert!(!cf_low.recommend_stop);
    assert_eq!(cf_low.recommendation, "CONTINUE");
    approx_eq(cf_low.global_delta, -2.0, 1e-12);
}

#[test]
fn test_markov_vs_monte_carlo_funnel_convergence() {
    // 2-step funnel matching an exact Markov chain:
    //   Base cost = 2.0 div
    //   Step 1 ("Exalt", cost 1.5): hit 0.40 -> Step 2, miss 0.60 -> BRICK1 (salvage 0.5)
    //   Step 2 ("Desecrate+Echo", cost 3.0): hit 0.50 -> HIT (resale 30.0),
    //     retry 0.30 (max_retries 50 -> effectively geometric), miss 0.20 -> BRICK2 (salvage 4.0)
    let markov = MarkovChain::new("Convergence Craft", "S1", 2.0)
        .add_transient(
            "S1",
            "Exalt",
            1.5,
            vec![
                MarkovTransition::new("S2", 0.40),
                MarkovTransition::new("BRICK1", 0.60),
            ],
            None,
        )
        .add_transient(
            "S2",
            "Desecrate",
            3.0,
            vec![
                MarkovTransition::new("HIT", 0.50),
                MarkovTransition::new("S2", 0.30),
                MarkovTransition::new("BRICK2", 0.20),
            ],
            None,
        )
        .add_absorbing("HIT", 30.0)
        .add_absorbing("BRICK1", 0.5)
        .add_absorbing("BRICK2", 4.0);
    let exact = markov.solve().expect("exact convergence chain");

    let mut step2 = FunnelStep::gate("Desecrate", 3.0, 0.50, 4.0);
    step2.retry_prob = 0.30;
    step2.max_retries = 50;
    let recipe = FunnelRecipe::new(
        "Convergence Craft",
        2.0,
        30.0,
        vec![FunnelStep::gate("Exalt", 1.5, 0.40, 0.5), step2],
    );

    let mc = simulate_funnel(&recipe, 60_000, 20, 1337);
    approx_eq(mc.mean_cost_div, exact.expected_total_cost, 0.12);
    approx_eq(mc.mean_revenue_div, exact.expected_payout, 0.30);
    approx_eq(mc.net_ev_div, exact.expected_net_ev, 0.35);
    approx_eq(mc.hit_rate, exact.absorption_probabilities["HIT"], 0.01);
}

#[test]
fn test_funnel_determinism_percentiles_ruin_risk_and_sensitivity() {
    let db = uniform_three_family_db();
    let mut odds_req = OddsRequest::exalt("Ring", 82, AffixSide::Prefix, vec!["TargetFam".to_string()]);
    odds_req.attempt_cost_div = Some(1.0);
    let odds = compute_odds(&db, &odds_req);

    let recipe = FunnelRecipe::new(
        "Profit Ring",
        2.0,
        25.0,
        vec![
            FunnelStep::from_odds("Prefix Exalt", &odds, 0.5),
            FunnelStep::gate("Suffix Finish", 2.0, 0.60, 4.0),
        ],
    );

    let r1 = simulate_funnel_default(&recipe);
    let r2 = simulate_funnel_default(&recipe);
    assert_eq!(r1, r2, "seeded Monte Carlo must be bit-for-bit deterministic");
    assert_eq!(r1.trials, 10_000);
    assert!(r1.p10_profit_div <= r1.p50_profit_div);
    assert!(r1.p50_profit_div <= r1.p90_profit_div);
    assert!(r1.prob_net_loss_batch >= 0.0 && r1.prob_net_loss_batch <= 1.0);
    assert!(!r1.sensitivity.is_empty());

    // Monotonic sensitivity: higher step costs -> strictly lower net EV; higher hit resale -> strictly higher net EV
    let cost_sweep = sensitivity_sweep(
        &recipe,
        SensitivityTarget::StepCosts,
        &[0.5, 1.0, 2.0],
        4_000,
        20,
        99,
    );
    assert!(cost_sweep[0].net_ev_div > cost_sweep[1].net_ev_div);
    assert!(cost_sweep[1].net_ev_div > cost_sweep[2].net_ev_div);

    let rev_sweep = sensitivity_sweep(
        &recipe,
        SensitivityTarget::HitResale,
        &[0.5, 1.0, 2.0],
        4_000,
        20,
        99,
    );
    assert!(rev_sweep[0].net_ev_div < rev_sweep[1].net_ev_div);
    assert!(rev_sweep[1].net_ev_div < rev_sweep[2].net_ev_div);

    // Extreme ruin risk checks
    let guaranteed_loss = FunnelRecipe::new("Trap", 10.0, 5.0, vec![FunnelStep::gate("Step", 2.0, 1.0, 0.0)]);
    let rep_loss = simulate_funnel(&guaranteed_loss, 500, 10, 7);
    approx_eq(rep_loss.prob_net_loss_batch, 1.0, 1e-12);

    let guaranteed_win = FunnelRecipe::new("Free Money", 1.0, 10.0, vec![FunnelStep::gate("Step", 1.0, 1.0, 0.0)]);
    let rep_win = simulate_funnel(&guaranteed_win, 500, 10, 7);
    approx_eq(rep_win.prob_net_loss_batch, 0.0, 1e-12);
}

#[test]
fn test_edge_cases_zero_panics_and_json_roundtrip() {
    // 1. Empty Poe2Db, unknown slot, zero weight, impossible target, all blocked, 0 open slots
    let empty_db = Poe2Db::empty();
    let req_empty = OddsRequest::exalt("Unknown Slot", 82, AffixSide::Both, vec!["Anything".to_string()]);
    let rep_empty = compute_odds(&empty_db, &req_empty);
    approx_eq(rep_empty.hit_prob, 0.0, 1e-12);
    assert!(rep_empty.expected_attempts.is_none());
    assert!(rep_empty.ci_80.is_none());

    let db = synthetic_db();
    // Zero-weight family target
    let req_zero = OddsRequest::exalt("Boots (INT)", 82, AffixSide::Prefix, vec!["ZeroWeightMod".to_string()]);
    approx_eq(compute_odds(&db, &req_zero).hit_prob, 0.0, 1e-12);

    // Impossible target (T1 MovementVelocity needs ilvl 82, querying ilvl 1)
    let mut req_imp = OddsRequest::exalt("Boots (INT)", 1, AffixSide::Prefix, vec!["MovementVelocity".to_string()]);
    req_imp.max_tier = Some(1);
    approx_eq(compute_odds(&db, &req_imp).hit_prob, 0.0, 1e-12);

    // 0 open slots
    let mut req_full = OddsRequest::exalt("Boots (INT)", 82, AffixSide::Prefix, vec!["MovementVelocity".to_string()]);
    req_full.open_prefixes = Some(0);
    approx_eq(compute_odds(&db, &req_full).hit_prob, 0.0, 1e-12);

    // Sweetspot on impossible target & empty DB
    let sw_empty = analyze_sweetspot(
        &empty_db,
        &SweetspotRequest::new("Boots (INT)", AffixSide::Prefix, vec!["Missing".to_string()], Some(1)),
    );
    assert!(sw_empty.optimal_ilvl.is_none());
    approx_eq(sw_empty.optimal_hit_prob, 0.0, 1e-12);

    // Confidence tries edge cases
    assert!(confidence_tries(0.0).expected_attempts.is_none());
    assert!(confidence_tries(-0.5).ci_80.is_none());
    assert!(confidence_tries(f64::NAN).ci_90.is_none());
    assert_eq!(confidence_tries(1.0).ci_90, Some(1));

    // Funnel edge cases: trials = 0, batch_size = 0, empty steps
    let empty_recipe = FunnelRecipe::new("Empty", 2.0, 5.0, vec![]);
    let rep0 = simulate_funnel(&empty_recipe, 0, 0, 42);
    assert_eq!(rep0.trials, 0);
    let rep_no_steps = simulate_funnel(&empty_recipe, 100, 0, 42);
    approx_eq(rep_no_steps.net_ev_div, 3.0, 1e-12);
    approx_eq(rep_no_steps.hit_rate, 1.0, 1e-12);

    // RNG edge cases
    let mut rng = SimRng::new(0);
    assert_eq!(rng.next_usize(0), 0);
    assert_eq!(rng.next_usize(1), 0);
    assert_eq!(rng.choose_weighted(&[]), None);
    assert_eq!(rng.choose_weighted(&[0.0, -1.0, f64::NAN]), None);

    // Markov error cases: singular absorbing-free cycle, bad sum, unknown target, absorbing start
    let singular = MarkovChain::new("Infinite Loop", "A", 0.0)
        .add_transient("A", "Loop", 1.0, vec![MarkovTransition::new("A", 1.0)], None)
        .add_absorbing("WIN", 10.0);
    assert!(matches!(singular.solve(), Err(MarkovError::SingularMatrix { .. })));

    let bad_sum = MarkovChain::new("Bad Sum", "A", 0.0)
        .add_transient("A", "Act", 1.0, vec![MarkovTransition::new("WIN", 0.5)], None)
        .add_absorbing("WIN", 10.0);
    assert!(matches!(
        bad_sum.solve(),
        Err(MarkovError::ProbabilitySumMismatch { .. })
    ));

    let abs_start = MarkovChain::new("Already Done", "WIN", 2.0).add_absorbing("WIN", 10.0);
    let abs_sol = abs_start.solve().expect("absorbing start succeeds");
    approx_eq(abs_sol.expected_steps, 0.0, 1e-12);
    approx_eq(abs_sol.expected_net_ev, 8.0, 1e-12);

    // JSON serialization round-trips for all 4 report types (+ min_tier serde alias!)
    let alias_req: OddsRequest = serde_json::from_str(
        r#"{"slot_key":"Boots (INT)","ilvl":75,"side":"suffix","target_families":["FireResistance"],"min_tier":2}"#,
    )
    .expect("min_tier alias deserializes");
    assert_eq!(alias_req.max_tier, Some(2));

    let odds_json = serde_json::to_string(&compute_odds(&db, &alias_req)).expect("serialize OddsReport");
    let _: OddsReport = serde_json::from_str(&odds_json).expect("deserialize OddsReport");

    let sw_json = serde_json::to_string(&sw_empty).expect("serialize SweetspotReport");
    let _: SweetspotReport = serde_json::from_str(&sw_json).expect("deserialize SweetspotReport");

    let mk_json = serde_json::to_string(&abs_sol).expect("serialize MarkovSolution");
    let _: MarkovSolution = serde_json::from_str(&mk_json).expect("deserialize MarkovSolution");

    let fn_json = serde_json::to_string(&rep_no_steps).expect("serialize FunnelReport");
    let _: FunnelReport = serde_json::from_str(&fn_json).expect("deserialize FunnelReport");
}

#[test]
fn test_wave2a_odds_aliases_pricing_bloodvial_and_desecrate_pools() {
    let json = r#"{
      "Boots (INT)": {
        "prefix": [
          {"family": "DefencesPercent", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"}]},
          {"family": "BaseLocalDefences", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Blazing"}]},
          {"family": "MovementVelocity", "tiers": [{"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"}]}
        ],
        "suffix": [
          {"family": "ItemFoundRarityIncrease", "tiers": [{"ilvl": 40, "weight": 1000, "weight_known": true, "str": "(15—18)% increased Rarity of Items found", "name": "of Excavation"}]},
          {"family": "FireResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}]}
        ],
        "desecrated_prefix": [
          {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecUniqueP", "str": "+10% increased Speed"}
        ],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraCBF", "str": "Cannot be Frozen"},
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "EldraDecomp", "str": "Grants Skill: Decompose"}
        ]
      },
      "Belt": {
        "prefix": [
          {"family": "IncreasedLife", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"}]},
          {"family": "IncreasedMana", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(70—89) to maximum Mana", "name": "Cobalt"}]}
        ],
        "suffix": [
          {"family": "FireResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of Magma"}]}
        ],
        "bloodmark": [
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "AdditionalCharm", "tags": ["conquerors_vampire_mod"], "str": "+1 Charm Slots"},
          {"gen": "suffix", "ilvl": 65, "weight": 1000, "weight_known": true, "family": "RingBonuses", "tags": ["conquerors_vampire_mod"], "str": "(15—20)% increased bonuses gained from left Equipped Ring"}
        ]
      },
      "Sapphire Jewel": {
        "prefix": [
          {"family": "SpellCriticalStrikeChanceIncrease", "tiers": [{"ilvl": 1, "weight": 1000, "weight_known": true, "str": "(10—15)% increased Critical Hit Chance for Spells", "name": "Arcane"}]},
          {"family": "IncreasedCastSpeed", "tiers": [{"ilvl": 1, "weight": 1000, "weight_known": true, "str": "(4—6)% increased Cast Speed", "name": "Quick"}]}
        ],
        "suffix": [
          {"family": "CriticalStrikeChanceIncrease", "tiers": [{"ilvl": 1, "weight": 1000, "weight_known": true, "str": "(10—15)% increased Critical Hit Chance", "name": "of Precision"}]}
        ]
      },
      "Focus": {
        "prefix": [
          {"family": "DefencesPercent", "tiers": [{"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"}]}
        ],
        "suffix": [],
        "bloodmark": []
      }
    }"#;
    let db = Poe2Db::load_from_str(json).expect("parse wave2a odds db");
    let prices = SolverPrices::test_fixture();

    // 1. Real poe2db_1_0.json family aliases work in BOTH target_families and blocked_groups!
    let mut req_alias = OddsRequest::exalt(
        "Boots (INT)",
        82,
        AffixSide::Prefix,
        vec!["PctES".to_string()],
    );
    req_alias.blocked_groups = vec!["FlatES".to_string()];
    let rep_alias = compute_odds(&db, &req_alias);
    // DefencesPercent (1000) / (DefencesPercent 1000 + MovementVelocity 1000) = 0.50 (BaseLocalDefences blocked!)
    approx_eq(rep_alias.target_weight, 1000.0, 1e-9);
    approx_eq(rep_alias.total_weight, 2000.0, 1e-9);
    approx_eq(rep_alias.hit_prob, 0.5, 1e-12);

    // 2. Desecrate includes `desecrated_prefix` pool + Ancient Bone uses live `Ancient Rib` price!
    let mut req_desec = OddsRequest::exalt(
        "Boots (INT)",
        82,
        AffixSide::Prefix,
        vec!["DesecUniqueP".to_string()],
    );
    req_desec.mechanic = CraftMechanic::Desecrate {
        ancient_bone: true,
        echoes: 0,
        choices: 3,
    };
    let rep_desec = compute_odds_with_prices(&db, &req_desec, &prices);
    assert!(rep_desec.hit_prob > 0.0, "Desecrate MUST include desecrated_prefix pool");
    let expected_anc_rib_div = prices.price_div("Ancient Rib").unwrap()
        + prices.price_div("Omen of Sinistral Necromancy").unwrap();
    approx_eq(rep_desec.attempt_cost_div, expected_anc_rib_div, 1e-9);

    // 3. Belt Forgemark uses Hide (Incurable Hide), NOT Auric Gold!
    let mut req_belt_fm = OddsRequest::exalt(
        "Belt",
        82,
        AffixSide::Prefix,
        vec!["IncreasedLife".to_string()],
    );
    req_belt_fm.mechanic = CraftMechanic::Forgemark {
        grade: CurrencyGrade::Greater,
    };
    let rep_belt_fm = compute_odds_with_prices(&db, &req_belt_fm, &prices);
    approx_eq(
        rep_belt_fm.attempt_cost_div,
        prices.price_div("Incurable Hide").unwrap(),
        1e-9,
    );

    // 4. Jewel Desecrate uses `Preserved Cranium` & Forgemark uses `Raw Bloodstone`!
    let mut req_jewel_desec = OddsRequest::exalt(
        "Sapphire Jewel",
        82,
        AffixSide::Prefix,
        vec!["CastSpeed".to_string()],
    );
    req_jewel_desec.mechanic = CraftMechanic::Desecrate {
        ancient_bone: false,
        echoes: 0,
        choices: 3,
    };
    let rep_jd = compute_odds_with_prices(&db, &req_jewel_desec, &prices);
    approx_eq(
        rep_jd.attempt_cost_div,
        prices.price_div("Preserved Cranium").unwrap()
            + prices.price_div("Omen of Sinistral Necromancy").unwrap(),
        1e-9,
    );
    let mut req_jewel_fm = OddsRequest::exalt(
        "Sapphire Jewel",
        82,
        AffixSide::Prefix,
        vec!["SpellCrit".to_string()],
    );
    req_jewel_fm.mechanic = CraftMechanic::Forgemark {
        grade: CurrencyGrade::Greater,
    };
    let rep_jf = compute_odds_with_prices(&db, &req_jewel_fm, &prices);
    approx_eq(rep_jf.hit_prob, 0.5, 1e-12);
    approx_eq(
        rep_jf.attempt_cost_div,
        prices.price_div("Raw Bloodstone").unwrap(),
        1e-9,
    );

    // 5. Bloodvial slot legality (PoE2 1.0.1: Focus/Shield/Buckler unlocked for Eldra, NOT Sevira;
    //    Quiver/Sceptre still rejected; Belt Sevira legal at ilvl 65, blocked at 64)
    let mut req_focus_bv = OddsRequest::exalt(
        "Focus",
        82,
        AffixSide::Suffix,
        vec!["FocusEldraBM".to_string()],
    );
    req_focus_bv.mechanic = CraftMechanic::Bloodvial {
        total_candidates: 4,
        matching_candidates: 1,
        min_item_ilvl: 65,
        sevira: false,
    };
    assert!(
        poe2_craft_sim::odds::validate_odds_request(&db, &req_focus_bv).is_ok(),
        "PoE2 1.0.1 unlocked Bloodvial of Eldra on Focus"
    );
    let rep_focus_bv = compute_odds_with_prices(&db, &req_focus_bv, &prices);
    approx_eq(rep_focus_bv.hit_prob, 0.25, 1e-12);
    approx_eq(
        rep_focus_bv.attempt_cost_div,
        prices.price_div("Bloodvial of Eldra").unwrap(),
        1e-9,
    );

    let mut req_focus_sevira = req_focus_bv.clone();
    req_focus_sevira.mechanic = CraftMechanic::Bloodvial {
        total_candidates: 4,
        matching_candidates: 1,
        min_item_ilvl: 65,
        sevira: true,
    };
    assert!(
        poe2_craft_sim::odds::validate_odds_request(&db, &req_focus_sevira).is_err(),
        "Bloodvial of Sevira MUST still be rejected on Focus"
    );

    let mut req_quiver_bv = OddsRequest::exalt(
        "Quiver",
        82,
        AffixSide::Suffix,
        vec!["IllegalBM".to_string()],
    );
    req_quiver_bv.mechanic = CraftMechanic::Bloodvial {
        total_candidates: 1,
        matching_candidates: 1,
        min_item_ilvl: 65,
        sevira: false,
    };
    let db_quiver = Poe2Db::load_from_str(r#"{"Quiver": {"prefix": [], "suffix": [], "bloodmark": []}}"#).unwrap();
    assert!(
        poe2_craft_sim::odds::validate_odds_request(&db_quiver, &req_quiver_bv).is_err(),
        "Quiver MUST be rejected by validate_odds_request for Bloodvials"
    );
    let rep_quiver_bv = compute_odds_with_prices(&db_quiver, &req_quiver_bv, &prices);
    approx_eq(rep_quiver_bv.hit_prob, 0.0, 1e-12);

    let mut req_belt_bv65 = OddsRequest::exalt(
        "Belt",
        65,
        AffixSide::Suffix,
        vec!["AdditionalCharm".to_string()],
    );
    req_belt_bv65.mechanic = CraftMechanic::Bloodvial {
        total_candidates: 2,
        matching_candidates: 1,
        min_item_ilvl: 65,
        sevira: true,
    };
    assert!(poe2_craft_sim::odds::validate_odds_request(&db, &req_belt_bv65).is_ok());
    let rep_belt_bv65 = compute_odds_with_prices(&db, &req_belt_bv65, &prices);
    approx_eq(rep_belt_bv65.hit_prob, 0.5, 1e-12);
    approx_eq(
        rep_belt_bv65.attempt_cost_div,
        prices.price_div("Bloodvial of Sevira").unwrap(),
        1e-9,
    );

    let mut req_belt_bv64 = req_belt_bv65.clone();
    req_belt_bv64.ilvl = 64;
    let rep_belt_bv64 = compute_odds_with_prices(&db, &req_belt_bv64, &prices);
    approx_eq(rep_belt_bv64.hit_prob, 0.0, 1e-12);
}

#[test]
fn regression_amulet_plus3_skills_all_t1_and_sweetspot_sample_mod_shows_top_ilvl_tier() {
    let raw = r#"{
        "Amulet": {
            "prefix": [],
            "suffix": [
                {
                    "family": "IncreaseSocketedGemLevel",
                    "tags": ["gem"],
                    "tiers": [
                        {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Spell Skills", "name": "of the Archmage"},
                        {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Minion Skills", "name": "of the Overseer"},
                        {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Trap Skills", "name": "of the Saboteur"},
                        {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Melee Skills", "name": "of the Warlord"},
                        {"ilvl": 75, "weight": 100, "weight_known": true, "str": "+3 to Level of all Projectile Skills", "name": "of the Marksman"},
                        {"ilvl": 41, "weight": 200, "weight_known": true, "str": "+2 to Level of all Minion Skills", "name": "of the Commander"},
                        {"ilvl": 11, "weight": 300, "weight_known": true, "str": "+1 to Level of all Minion Skills", "name": "of the Acolyte"}
                    ]
                },
                {
                    "family": "FireResistance",
                    "tags": ["fire", "resistance"],
                    "tiers": [
                        {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Fire Resistance", "name": "of Tzteosh"},
                        {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(31—35)% to Fire Resistance", "name": "of the Magma"},
                        {"ilvl": 1,  "weight": 1000, "weight_known": true, "str": "+(6—10)% to Fire Resistance", "name": "of the Whelpling"}
                    ]
                }
            ]
        }
    }"#;
    let db = Poe2Db::load_from_str(raw).expect("load amulet db");

    // 1. `--target Minion --max-tier 1` MUST hit `+3 to Level of all Minion Skills` as T1!
    for skill in ["Spell", "Minion", "Trap", "Melee", "Projectile"] {
        let mut req = OddsRequest::exalt("Amulet", 82, AffixSide::Suffix, vec![]);
        req.target_text_contains = vec![skill.to_string()];
        req.max_tier = Some(1);
        let rep = compute_odds(&db, &req);
        assert_eq!(
            rep.matched_mods.len(),
            1,
            "--target {skill} --max-tier 1 must match exactly 1 T1 +3 mod, got: {:?}",
            rep.matched_mods
        );
        assert_eq!(rep.matched_mods[0].tier, 1);
        assert!(
            rep.matched_mods[0].text.contains(&format!("+3 to Level of all {skill} Skills")),
            "expected +3 {skill}, got: {}",
            rep.matched_mods[0].text
        );
        assert!(rep.hit_prob > 0.0);
    }

    // 2. Sweetspot `DilutionTrap::sample_text` MUST display the highest-ilvl newly unlocked avoided tier
    //    (`i82` `+(41—45)% to Fire Resistance`), NEVER the `i1` tier `+(6—10)% to Fire Resistance`!
    let mut sw_req = SweetspotRequest::new("Amulet", AffixSide::Suffix, vec![], Some(1));
    sw_req.target_text_contains = vec!["Minion".to_string()];
    let sw_rep = analyze_sweetspot(&db, &sw_req);
    assert_eq!(sw_rep.optimal_ilvl, Some(75));
    let fire_trap = sw_rep
        .dilution_traps
        .iter()
        .find(|t| t.family == "FireResistance")
        .expect("FireResistance dilution trap at ilvl 82");
    assert_eq!(fire_trap.unlock_ilvl, 82);
    assert_eq!(
        fire_trap.sample_text, "+(41—45)% to Fire Resistance",
        "DilutionTrap.sample_text must show the i82 avoided T1 mod, NOT the i1 mod! got: {}",
        fire_trap.sample_text
    );
}
