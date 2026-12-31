//! Comprehensive unit & integration test suite for `poe2-craft-sim`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use poe2_craft_solver::{Draw, DrawMod, with_rerolls};
use poe2_craft_sim::{
    AffixSide, CraftMechanic, CraftVsBuyVerdict, CurrencyGrade, DESEC_HIT, DESEC_NONE,
    FunnelRecipe, FunnelReport, FunnelStep, MarkovChain, MarkovError, MarkovSolution,
    MarkovTransition, MdpError, MdpSolution, MdpSpec, OddsReport, OddsRequest, Poe2Db,
    RecoveryConfig, SensitivityTarget, SimRng, SolverPrices, StartRarity, SweetspotReport,
    SweetspotRequest, TargetModSpec, analyze_sweetspot, compute_odds, compute_odds_with_prices,
    confidence_tries, effective_bailout_value, effective_restart_cost_with_3_to_1, invert_matrix,
    recycle_3_to_1_salvage_value, sensitivity_sweep, simulate_funnel, simulate_funnel_default,
    solve_linear_system, solve_mdp, two_draw_hit_prob,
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

// =========================================================================
// Upgrade #3: Exact Target-Spec Bellman MDP Optimizer Integration Tests
// =========================================================================

fn mdp_geometric_db() -> Poe2Db {
    // Prefix families:
    //   MissC (4000), MissA (2000), MissB (2000), TargetP (1000)
    //   When start_junk_p = 2, deterministic top-weight junk blocked = {MissC, MissA}.
    //   Remaining prefix pool = TargetP (1000) + MissB (2000) -> exact hit prob p = 1/3!
    // Suffix families:
    //   SufA (2000), SufB (2000), SufC (2000)
    let json = r#"{
      "Ring": {
        "prefix": [
          {"family": "TargetP", "tags": ["life"], "tiers": [{"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+80 Life", "name": "Vigorous"}]},
          {"family": "MissA",   "tags": ["mana"], "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+20 Mana", "name": "Beryl"}]},
          {"family": "MissB",   "tags": ["mana"], "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+15 Mana", "name": "Cobalt"}]},
          {"family": "MissC",   "tags": ["mana"], "tiers": [{"ilvl": 10, "weight": 4000, "weight_known": true, "str": "+10 Mana", "name": "Azure"}]}
        ],
        "suffix": [
          {"family": "SufA", "tags": ["attribute"], "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+10 Str", "name": "of Brute"}]},
          {"family": "SufB", "tags": ["attribute"], "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+10 Dex", "name": "of Fox"}]},
          {"family": "SufC", "tags": ["attribute"], "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+10 Int", "name": "of Owl"}]}
        ]
      }
    }"#;
    Poe2Db::load_from_str(json).expect("valid geometric ring db")
}

fn minimal_rare_spec(slot_key: &str, targets: Vec<TargetModSpec>, base_cost_div: f64) -> MdpSpec {
    MdpSpec {
        name: "Test MDP".to_string(),
        slot_key: slot_key.to_string(),
        ilvl: 82,
        start_rarity: StartRarity::Rare,
        start_hits: Vec::new(),
        start_junk_p: 0,
        start_junk_s: 0,
        start_desec_state: DESEC_NONE,
        start_fractured: 0,
        start_crafted_used: false,
        targets,
        recovery: RecoveryConfig {
            base_cost_div,
            ..RecoveryConfig::default()
        },
        market_price_div: None,
        allow_catalysts: false,
        allow_desecrate: false,
        allow_lord_omens: false,
        allow_annul: false,
        allow_chaos: false,
        allow_omen_of_light: false,
        allow_essences: false,
        allow_fracture: false,
        side_split: false,
        rollouts: 0,
        seed: 42,
        max_states: None,
        max_p_override: 0,
        max_s_override: 0,
    }
}

#[test]
fn test_mdp_closed_form_geometric_exactness() {
    let db = mdp_geometric_db();
    // Only Exalted Orb priced via exchange-rate identity: 1 div = 100 ex => c_ex = 0.01d.
    let prices = SolverPrices::empty(20.0, 100.0);

    let mut spec = minimal_rare_spec(
        "Ring",
        vec![TargetModSpec {
            label: "TargetP".to_string(),
            side: AffixSide::Prefix,
            families: vec!["TargetP".to_string()],
            max_tier: Some(1),
            allow_desecrated: false,
            allow_essence: false,
        }],
        1.0,
    );
    spec.start_junk_p = 2;
    spec.start_junk_s = 3;

    let sol = solve_mdp(&db, &spec, &prices).expect("geometric MDP solves");
    // Exact closed form: p = 1/3, B = 1.0, c_ex = 0.01 -> E[total] = (B + c_ex) / p = 3.03d.
    let exact_total = (1.0 + 0.01) / (1.0 / 3.0);
    approx_eq(sol.expected_cost_div, exact_total, 1e-10);
    assert!(
        sol.bellman_residual < 1e-10,
        "bellman_residual = {}",
        sol.bellman_residual
    );
    assert_eq!(sol.policy.len(), 2);
}

#[test]
fn test_mdp_cycle_parity_against_markov_chain() {
    let db = mdp_geometric_db();
    // Rare Ring starting with 0P/3S (3 open prefixes) with Exalt (0.01d) + Annul (0.20d) and expensive base (10.0d).
    // Optimal policy exalts prefixes, and on full brick (3P/3S) uses Annul (forming a multi-node cycle!).
    let mut prices = SolverPrices::empty(20.0, 100.0);
    prices.insert("Orb of Annulment", 4.0); // 4 / 20 = 0.20d

    let mut spec = minimal_rare_spec(
        "Ring",
        vec![TargetModSpec {
            label: "TargetP".to_string(),
            side: AffixSide::Prefix,
            families: vec!["TargetP".to_string()],
            max_tier: Some(1),
            allow_desecrated: false,
            allow_essence: false,
        }],
        10.0,
    );
    spec.start_junk_p = 0;
    spec.start_junk_s = 3;
    spec.allow_annul = true;

    let sol = solve_mdp(&db, &spec, &prices).expect("cyclic MDP solves");
    assert!(sol.bellman_residual < 1e-10);
    assert!(
        sol.policy.iter().any(|r| r.action == "Orb of Annulment"),
        "expected Annul in cyclic optimal policy: {:?}",
        sol.policy
    );

    // Cross-check exact Bellman cost against an independently built MarkovChain for the same
    // policy transitions:
    //   J0 (0P/3S): Exalt (0.01d): TargetP=1000 / 9000 = 1/9 -> GOAL, 8/9 -> J1
    //   J1 (1P/3S, MissC blocked): Exalt (0.01d): TargetP=1000 / 5000 = 1/5 -> GOAL, 4/5 -> J2
    //   J2 (2P/3S, MissC+MissA blocked): Exalt (0.01d): TargetP=1000 / 3000 = 1/3 -> GOAL, 2/3 -> J3
    //   J3 (3P/3S): Annul (0.20d): 3/6 -> J2 (2P/3S), 3/6 -> J3S2 (3P/2S)
    // Wait: if Annul removes a suffix (3P/2S), the optimal policy may Annul again or Exalt/Restart.
    // Let's verify exact MarkovChain parity on the simpler 2-state cycle (start_junk_p=2, start_junk_s=0)
    // where all non-target prefixes/suffixes match exact closed-form Annul/Exalt cycle:
    let mut spec_s3 = spec.clone();
    spec_s3.start_junk_p = 2;
    spec_s3.start_junk_s = 3;
    spec_s3.recovery.base_cost_div = 50.0;
    // Also price Omen of Sinistral Annulment cheaply (0.05d) so J3 deterministically annuls a Prefix -> J2!
    prices.insert("Omen of Sinistral Annulment", 1.0); // 1/20 = 0.05d -> total 0.25d

    let sol_cyc = solve_mdp(&db, &spec_s3, &prices).expect("deterministic 2-node cycle solves");
    assert!(sol_cyc.bellman_residual < 1e-10);

    // Exact MarkovChain for J2 <-> J3:
    //   J2 (cost 0.01): 1/3 -> GOAL, 2/3 -> J3
    //   J3 (cost 0.25): 1.0 -> J2 (Sinistral Annulment removes 1 of 3 junk prefixes deterministically!)
    let mk = MarkovChain::new("J2-J3 Cycle", "J2", 50.0)
        .add_transient(
            "J2",
            "Exalted Orb",
            0.01,
            vec![
                MarkovTransition::new("GOAL", 1.0 / 3.0),
                MarkovTransition::new("J3", 2.0 / 3.0),
            ],
            None,
        )
        .add_transient(
            "J3",
            "Sinistral Annulment + Annul",
            0.25,
            vec![MarkovTransition::new("J2", 1.0)],
            None,
        )
        .add_absorbing("GOAL", 0.0)
        .solve()
        .expect("MarkovChain solves");

    approx_eq(sol_cyc.expected_cost_div, mk.expected_total_cost, 1e-10);
}

#[test]
fn test_mdp_recovery_3_to_1_corrupted_partial_resale_and_negative_cycle_guard() {
    // 1. Direct helper checks
    approx_eq(effective_restart_cost_with_3_to_1(3.0, true, false, 0.0), 2.0, 1e-12);
    approx_eq(effective_restart_cost_with_3_to_1(3.0, true, true, 0.0), 3.0, 1e-12);
    approx_eq(recycle_3_to_1_salvage_value(3.0, true, false, 0.0), 1.0, 1e-12);
    approx_eq(effective_bailout_value(3.0, 0.5, true, false, 0.0, 1.8), 1.8, 1e-12);

    // 2. End-to-end 3-to-1 vs corrupted on geometric craft (p = 1/3, B = 3.0, c_ex = 0.01)
    let db = mdp_geometric_db();
    let prices = SolverPrices::empty(20.0, 100.0);
    let mut spec = minimal_rare_spec(
        "Ring",
        vec![TargetModSpec {
            label: "TargetP".to_string(),
            side: AffixSide::Prefix,
            families: vec!["TargetP".to_string()],
            max_tier: Some(1),
            allow_desecrated: false,
            allow_essence: false,
        }],
        3.0,
    );
    spec.start_junk_p = 2;
    spec.start_junk_s = 3;

    let sol_plain = solve_mdp(&db, &spec, &prices).expect("plain solve");
    approx_eq(sol_plain.expected_cost_div, (3.0 + 0.01) * 3.0, 1e-10);

    spec.recovery.recycle_3_to_1 = true;
    let sol_3to1 = solve_mdp(&db, &spec, &prices).expect("3-to-1 solve");
    // Restart cost = 2.0d -> V(start) = (0.01 + (2/3)*2.0) / (1/3) = 4.03d -> E[total] = 7.03d
    approx_eq(sol_3to1.expected_cost_div, 3.0 + (0.01 + (2.0 / 3.0) * 2.0) * 3.0, 1e-10);
    assert!(sol_3to1.policy.iter().any(|r| r.action.contains("3-to-1")));

    spec.recovery.corrupted = true;
    let sol_corrupt = solve_mdp(&db, &spec, &prices).expect("corrupted solve");
    approx_eq(sol_corrupt.expected_cost_div, sol_plain.expected_cost_div, 1e-10);

    // 3. Partial-hit resale override beats 3-to-1 salvage on a 2-target craft
    let mut spec2 = minimal_rare_spec(
        "Ring",
        vec![
            TargetModSpec {
                label: "TargetP".to_string(),
                side: AffixSide::Prefix,
                families: vec!["TargetP".to_string()],
                max_tier: Some(1),
                allow_desecrated: false,
                allow_essence: false,
            },
            TargetModSpec {
                label: "SufA".to_string(),
                side: AffixSide::Suffix,
                families: vec!["SufA".to_string()],
                max_tier: Some(1),
                allow_desecrated: false,
                allow_essence: false,
            },
        ],
        6.0,
    );
    spec2.start_junk_p = 2;
    spec2.start_junk_s = 2;
    spec2.recovery.recycle_3_to_1 = true;
    let sol_no_partial = solve_mdp(&db, &spec2, &prices).expect("2-target 3-to-1 solve");

    spec2.recovery.partial_hit_resale_div.insert(1, 4.5);
    let sol_with_partial = solve_mdp(&db, &spec2, &prices).expect("2-target partial resale solve");
    assert!(
        sol_with_partial.expected_cost_div < sol_no_partial.expected_cost_div - 0.5,
        "partial-hit resale (4.5d > 2.0d salvage) must strictly lower expected cost: {} vs {}",
        sol_with_partial.expected_cost_div,
        sol_no_partial.expected_cost_div
    );
    assert!(
        sol_with_partial
            .policy
            .iter()
            .any(|r| r.action.contains("partial-hit bailout")),
        "expected partial-hit bailout action in policy"
    );

    // 4. Negative-restart profit-cycle guard (bailout 10.0d > base_cost 1.0d)
    let mut spec_neg = spec;
    spec_neg.recovery.corrupted = false;
    spec_neg.recovery.recycle_3_to_1 = false;
    spec_neg.recovery.base_cost_div = 1.0;
    spec_neg.recovery.bailout_value_div = 10.0;
    let sol_neg = solve_mdp(&db, &spec_neg, &prices).expect("negative-restart guard resolves cleanly");
    assert!(sol_neg.expected_cost_div >= 1.0, "must not produce infinite negative cost");
    assert!(sol_neg.bellman_residual < 1e-9);
    assert!(
        !sol_neg.warnings.is_empty(),
        "must emit warning when clamping negative-cost restart cycle"
    );
}

#[test]
fn test_mdp_poe2_1_0_1_rules_family_retention_lords_crafted_fracture_catalysts() {
    let json = r#"{
      "Ring": {
        "prefix": [
          {
            "family": "TargetP1",
            "tags": ["fire"],
            "tiers": [
              {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(30-40) Fire Dmg", "name": "Flaring"},
              {"ilvl": 40, "weight": 3000, "weight_known": true, "str": "+(5-10) Fire Dmg", "name": "Heated"}
            ]
          },
          {
            "family": "TargetP2",
            "tags": ["cold"],
            "tiers": [{"ilvl": 50, "weight": 1000, "weight_known": true, "str": "+(20-30) Cold Dmg", "name": "Icy"}]
          },
          {
            "family": "LowJunkP",
            "tags": ["mana"],
            "tiers": [{"ilvl": 10, "weight": 4000, "weight_known": true, "str": "+15 Mana", "name": "Beryl"}]
          },
          {
            "family": "LowJunkP2",
            "tags": ["mana"],
            "tiers": [{"ilvl": 10, "weight": 4000, "weight_known": true, "str": "+20 Mana", "name": "Cobalt"}]
          }
        ],
        "suffix": [
          {
            "family": "SufJunk1",
            "tags": ["attribute"],
            "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+10 Str", "name": "of Brute"}]
          },
          {
            "family": "SufJunk2",
            "tags": ["attribute"],
            "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+10 Dex", "name": "of Fox"}]
          },
          {
            "family": "SufJunk3",
            "tags": ["attribute"],
            "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+10 Int", "name": "of Owl"}]
          }
        ],
        "desecrated_suffix": [
          {"ilvl": 65, "weight": 1, "weight_known": false, "lord": "Ulaman", "family": "UlamanTarget", "str": "Ulaman Target Mod"},
          {"ilvl": 65, "weight": 1, "weight_known": false, "lord": "Ulaman", "family": "UlamanOther1", "str": "Ulaman Mod 2"},
          {"ilvl": 65, "weight": 1, "weight_known": false, "lord": "Ulaman", "family": "UlamanOther2", "str": "Ulaman Mod 3"}
        ],
        "essence": [
          {"gen": "prefix", "ilvl": 50, "name": "Greater Essence of Flames", "family": "TargetP1", "str": "+(30-40) Fire Dmg"}
        ],
        "perfect_essence": [
          {"gen": "prefix", "ilvl": 50, "name": "Perfect Essence of Ice", "family": "TargetP2", "str": "+(20-30) Cold Dmg"}
        ]
      },
      "Boots (INT)": {
        "prefix": [
          {"family": "TargetP1", "tags": ["fire"], "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+30 Fire", "name": "Flaring"}]},
          {"family": "LowJunkP", "tags": ["mana"], "tiers": [{"ilvl": 10, "weight": 4000, "weight_known": true, "str": "+15 Mana", "name": "Beryl"}]}
        ],
        "suffix": [
          {"family": "SufJunk1", "tags": ["attribute"], "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+10 Str", "name": "of Brute"}]}
        ],
        "desecrated_suffix": [
          {"ilvl": 65, "weight": 1, "weight_known": false, "lord": "Ulaman", "family": "UlamanTarget", "str": "Ulaman Target Mod"},
          {"ilvl": 65, "weight": 1, "weight_known": false, "lord": "Ulaman", "family": "UlamanOther1", "str": "Ulaman Mod 2"},
          {"ilvl": 65, "weight": 1, "weight_known": false, "lord": "Ulaman", "family": "UlamanOther2", "str": "Ulaman Mod 3"}
        ]
      },
      "Belt": {
        "prefix": [
          {"family": "TargetP1", "tags": ["fire"], "tiers": [{"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+30 Fire", "name": "Flaring"}]},
          {"family": "LowJunkP", "tags": ["mana"], "tiers": [{"ilvl": 10, "weight": 4000, "weight_known": true, "str": "+15 Mana", "name": "Beryl"}]}
        ],
        "suffix": [
          {"family": "SufJunk1", "tags": ["attribute"], "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+10 Str", "name": "of Brute"}]}
        ]
      },
      "Sapphire Jewel": {
        "prefix": [
          {"family": "TargetP1", "tags": ["fire"], "tiers": [{"ilvl": 1, "weight": 1000, "weight_known": true, "str": "+10% Fire", "name": "Flaring"}]},
          {"family": "LowJunkP", "tags": ["mana"], "tiers": [{"ilvl": 1, "weight": 4000, "weight_known": true, "str": "+10% Mana", "name": "Beryl"}]}
        ],
        "suffix": [
          {"family": "SufJunk1", "tags": ["attribute"], "tiers": [{"ilvl": 1, "weight": 1000, "weight_known": true, "str": "+5 Str", "name": "of Brute"}]}
        ],
        "desecrated_suffix": [
          {"ilvl": 65, "weight": 1, "weight_known": false, "lord": "Ulaman", "family": "UlamanTarget", "str": "Ulaman Target Mod"},
          {"ilvl": 65, "weight": 1, "weight_known": false, "lord": "Ulaman", "family": "UlamanOther1", "str": "Ulaman Mod 2"},
          {"ilvl": 65, "weight": 1, "weight_known": false, "lord": "Ulaman", "family": "UlamanOther2", "str": "Ulaman Mod 3"}
        ]
      }
    }"#;
    let db = Poe2Db::load_from_str(json).expect("valid PoE2 1.0.1 rules db");
    let mut prices = SolverPrices::test_fixture();
    prices.insert("Perfect Essence of Ice", 1.0);

    // (a) Family Retention: Perfect Exalt (min_ilvl 50) drops T2 TargetP1 (ilvl 20, w=3000)
    //     while retaining LowJunkP (ilvl 10, w=4000)!
    //     Start 2P/3S -> blocked = {LowJunkP, LowJunkP2}; remaining = TargetP1 + TargetP2 (1000).
    //     Wait: with 1P/3S -> blocked = {LowJunkP}; remaining = TargetP1 (T1 1000 + T2 3000) + TargetP2 (1000) + LowJunkP2 (4000) = 9000 -> Normal p = 1/9.
    //     Under Perfect Exalt (i50): TargetP1 T2 drops, LowJunkP2 (i10) RETAINED via Family Retention -> total = 1000 + 1000 + 4000 = 6000 -> Perfect p = 1/6!
    let mut spec_fr = minimal_rare_spec(
        "Ring",
        vec![TargetModSpec {
            label: "T1 TargetP1".into(),
            side: AffixSide::Prefix,
            families: vec!["TargetP1".into()],
            max_tier: Some(1),
            allow_desecrated: false,
            allow_essence: false,
        }],
        100.0,
    );
    spec_fr.start_junk_p = 1;
    spec_fr.start_junk_s = 3;
    let sol_fr = solve_mdp(&db, &spec_fr, &prices).expect("family retention solve");
    let start_row = &sol_fr.policy[0];
    assert_eq!(start_row.action, "Perfect Exalted Orb");
    // Exact p_progress = 1000 / 6000 = 1/6 (proving LowJunkP2 was retained by Family Retention!)
    approx_eq(start_row.p_progress, 1.0 / 6.0, 1e-12);

    // (b) Abyssal Lord Omen: N == 3 Ulaman mods on Ring -> 100% hit prob, NO Echoes needed!
    //     Blocked on Boots (INT) (Armour) and Sapphire Jewel (Jewel)!
    let lord_target = vec![TargetModSpec {
        label: "UlamanTarget".into(),
        side: AffixSide::Suffix,
        families: vec!["UlamanTarget".into()],
        max_tier: Some(1),
        allow_desecrated: true,
        allow_essence: false,
    }];
    let mut spec_ring_lord = minimal_rare_spec("Ring", lord_target.clone(), 5.0);
    spec_ring_lord.start_junk_p = 3;
    spec_ring_lord.start_junk_s = 0;
    spec_ring_lord.allow_desecrate = true;
    spec_ring_lord.allow_lord_omens = true;
    let sol_ring_lord = solve_mdp(&db, &spec_ring_lord, &prices).expect("ring lord solve");
    assert!(
        sol_ring_lord.policy[0].action.contains("Omen of the Sovereign"),
        "expected Sovereign Lord Omen on Ring: {:?}",
        sol_ring_lord.policy[0]
    );
    approx_eq(sol_ring_lord.policy[0].p_progress, 1.0, 1e-12);
    assert!(
        !sol_ring_lord.policy[0].action.contains("Echoes"),
        "100% N==3 Lord pool must not waste Abyssal Echoes"
    );

    for blocked_slot in ["Boots (INT)", "Sapphire Jewel"] {
        let mut spec_blk = minimal_rare_spec(blocked_slot, lord_target.clone(), 5.0);
        spec_blk.start_junk_p = if blocked_slot == "Sapphire Jewel" { 2 } else { 3 };
        spec_blk.allow_desecrate = true;
        spec_blk.allow_lord_omens = true;
        let sol_blk = solve_mdp(&db, &spec_blk, &prices).expect("armour/jewel desec solve");
        assert!(
            sol_blk
                .policy
                .iter()
                .all(|r| !r.action.contains("Omen of the Sovereign")),
            "Lord Omen MUST be blocked on {blocked_slot}: {:?}",
            sol_blk.policy
        );
    }

    // (c) Crafted 1/1 cap:
    //     1) On a Magic base when Regal is unavailable, Greater Essence of Flames upgrades Magic->Rare
    //        and sets crafted_used=true, blocking Perfect Essence of Ice on every crafted_used=true state!
    //     2) On a Rare base targeting TargetP2, Perfect Essence of Ice is chosen when crafted_used=false
    //        and strictly blocked when start_crafted_used=true!
    let mut ess_only_prices = SolverPrices::empty(22.5, 250.0);
    ess_only_prices.insert("Greater Essence of Flames", 0.40);
    ess_only_prices.insert("Perfect Essence of Ice", 1.00);
    ess_only_prices.insert("Omen of Dextral Crystallisation", 8.90);
    let mut spec_craft_cap = minimal_rare_spec(
        "Ring",
        vec![
            TargetModSpec {
                label: "TargetP1".into(),
                side: AffixSide::Prefix,
                families: vec!["TargetP1".into()],
                max_tier: Some(1),
                allow_desecrated: false,
                allow_essence: true,
            },
            TargetModSpec {
                label: "TargetP2".into(),
                side: AffixSide::Prefix,
                families: vec!["TargetP2".into()],
                max_tier: Some(1),
                allow_desecrated: false,
                allow_essence: true,
            },
        ],
        20.0,
    );
    spec_craft_cap.start_rarity = StartRarity::Magic;
    spec_craft_cap.start_junk_p = 1;
    spec_craft_cap.start_junk_s = 1;
    spec_craft_cap.allow_essences = true;
    let sol_cap = solve_mdp(&db, &spec_craft_cap, &ess_only_prices).expect("crafted cap solve");
    assert_eq!(sol_cap.policy[0].action, "Greater Essence of Flames");
    assert!(
        sol_cap
            .policy
            .iter()
            .filter(|r| r.state.crafted_used)
            .all(|r| !r.action.contains("Essence")),
        "once crafted_used=true, no second Essence may be used: {:?}",
        sol_cap.policy
    );

    let mut spec_rare_ess = minimal_rare_spec(
        "Ring",
        vec![TargetModSpec {
            label: "TargetP2".into(),
            side: AffixSide::Prefix,
            families: vec!["TargetP2".into()],
            max_tier: Some(1),
            allow_desecrated: false,
            allow_essence: true,
        }],
        20.0,
    );
    spec_rare_ess.start_junk_p = 2;
    spec_rare_ess.start_junk_s = 2;
    spec_rare_ess.allow_essences = true;
    let sol_ess_open = solve_mdp(&db, &spec_rare_ess, &ess_only_prices).expect("rare ess open");
    assert!(
        sol_ess_open
            .policy
            .iter()
            .any(|r| r.action.contains("Perfect Essence of Ice")),
        "expected Perfect Essence of Ice in optimal policy when crafted_used=false: {:?}",
        sol_ess_open.policy
    );
    spec_rare_ess.start_crafted_used = true;
    let sol_ess_used = solve_mdp(&db, &spec_rare_ess, &ess_only_prices).expect("rare ess used");
    assert!(
        sol_ess_used
            .policy
            .iter()
            .all(|r| !r.action.contains("Essence")),
        "Perfect Essence MUST be blocked when start_crafted_used=true: {:?}",
        sol_ess_used.policy
    );
    assert!(
        sol_ess_used.expected_cost_div > sol_ess_open.expected_cost_div + 10.0,
        "blocking Essence via crafted_used=true must increase expected cost dramatically: {} vs {}",
        sol_ess_used.expected_cost_div,
        sol_ess_open.expected_cost_div
    );

    // (d) Fracturing Orb >= 4 non-desecrated gate:
    //     3 ordinary + 1 desecrated (total=4, fracturable=3) MUST NOT allow Fracturing Orb!
    //     4 ordinary + 0 desecrated (fracturable=4) with a rare hit + 3 suffix junk + Annul MUST allow & choose it!
    let frac_db = Poe2Db::load_from_str(r#"{
      "Ring": {
        "prefix": [
          {"family": "RareHitP", "tags": ["life"], "tiers": [{"ilvl": 75, "weight": 50, "weight_known": true, "str": "+100 Life", "name": "Vigorous"}]},
          {"family": "WantP2",   "tags": ["mana"], "tiers": [{"ilvl": 50, "weight": 200, "weight_known": true, "str": "+80 Mana", "name": "Cobalt"}]},
          {"family": "JunkP1",   "tags": ["mana"], "tiers": [{"ilvl": 10, "weight": 4000, "weight_known": true, "str": "+10 Mana", "name": "Beryl"}]},
          {"family": "JunkP2",   "tags": ["mana"], "tiers": [{"ilvl": 10, "weight": 4000, "weight_known": true, "str": "+15 Mana", "name": "Azure"}]},
          {"family": "JunkP3",   "tags": ["mana"], "tiers": [{"ilvl": 10, "weight": 4000, "weight_known": true, "str": "+20 Mana", "name": "Cerulean"}]}
        ],
        "suffix": [
          {"family": "JunkS1", "tags": ["attribute"], "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+10 Str", "name": "of Brute"}]},
          {"family": "JunkS2", "tags": ["attribute"], "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+10 Dex", "name": "of Fox"}]},
          {"family": "JunkS3", "tags": ["attribute"], "tiers": [{"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+10 Int", "name": "of Owl"}]}
        ]
      }
    }"#).expect("valid fracture gate db");
    let mut frac_prices = SolverPrices::empty(22.5, 250.0);
    frac_prices.insert("Orb of Annulment", 1.0);
    frac_prices.insert("Fracturing Orb", 0.5);
    let mut spec_frac_blocked = minimal_rare_spec(
        "Ring",
        vec![
            TargetModSpec {
                label: "RareHitP".into(),
                side: AffixSide::Prefix,
                families: vec!["RareHitP".into()],
                max_tier: Some(1),
                allow_desecrated: false,
                allow_essence: false,
            },
            TargetModSpec {
                label: "WantP2".into(),
                side: AffixSide::Prefix,
                families: vec!["WantP2".into()],
                max_tier: Some(1),
                allow_desecrated: false,
                allow_essence: false,
            },
        ],
        500.0,
    );
    spec_frac_blocked.start_hits = vec![0];
    spec_frac_blocked.start_junk_p = 0;
    spec_frac_blocked.start_junk_s = 3; // 1 hit + 0 jp + 3 js = 4 total mods
    spec_frac_blocked.start_desec_state = DESEC_HIT; // 1 is desecrated => only 3 fracturable!
    spec_frac_blocked.allow_fracture = true;
    spec_frac_blocked.allow_annul = true;
    let sol_frac_blocked = solve_mdp(&frac_db, &spec_frac_blocked, &frac_prices).expect("frac blocked solve");
    assert_ne!(
        sol_frac_blocked.policy[0].action, "Fracturing Orb",
        "Fracturing Orb MUST be blocked when only 3 non-desecrated mods exist"
    );

    let mut spec_frac_ok = spec_frac_blocked.clone();
    spec_frac_ok.start_desec_state = DESEC_NONE; // 4 non-desecrated mods!
    let sol_frac_ok = solve_mdp(&frac_db, &spec_frac_ok, &frac_prices).expect("frac legal solve");
    assert!(
        sol_frac_ok
            .policy
            .iter()
            .any(|r| r.action == "Fracturing Orb"),
        "Fracturing Orb should be legal & chosen with 4 non-desecrated mods: {:?}",
        sol_frac_ok.policy
    );
    assert!(
        sol_frac_ok.expected_cost_div < sol_frac_blocked.expected_cost_div,
        "legal Fracturing Orb protecting rare hit must reduce expected cost: {} vs {}",
        sol_frac_ok.expected_cost_div,
        sol_frac_blocked.expected_cost_div
    );

    // (e) Catalysts legal on Ring/Amulet ONLY (blocked on Belt & Boots)
    for (slot_key, expect_cat) in [("Ring", true), ("Belt", false), ("Boots (INT)", false)] {
        let mut spec_cat = minimal_rare_spec(
            slot_key,
            vec![TargetModSpec {
                label: "T1 TargetP1".into(),
                side: AffixSide::Prefix,
                families: vec!["TargetP1".into()],
                max_tier: Some(1),
                allow_desecrated: false,
                allow_essence: false,
            }],
            50.0,
        );
        spec_cat.start_junk_p = 0;
        spec_cat.start_junk_s = 3;
        spec_cat.allow_catalysts = true;
        let sol_cat = solve_mdp(&db, &spec_cat, &prices).expect("catalyst slot solve");
        let used_cat = sol_cat
            .policy
            .iter()
            .any(|r| r.action.contains("Catalysing"));
        assert_eq!(
            used_cat, expect_cat,
            "slot '{slot_key}' catalyst usage mismatch (expected {expect_cat}): {:?}",
            sol_cat.policy
        );
    }
}

#[test]
fn test_mdp_mc_rollout_parity_and_craft_vs_buy_verdicts() {
    let db = mdp_geometric_db();
    let prices = SolverPrices::empty(20.0, 100.0);

    let mut spec = minimal_rare_spec(
        "Ring",
        vec![TargetModSpec {
            label: "TargetP".to_string(),
            side: AffixSide::Prefix,
            families: vec!["TargetP".to_string()],
            max_tier: Some(1),
            allow_desecrated: false,
            allow_essence: false,
        }],
        1.0,
    );
    spec.start_junk_p = 2;
    spec.start_junk_s = 3;
    spec.rollouts = 20_000;
    spec.seed = 1337;

    // 1. Craft verdict (market price 25% above exact 3.03d)
    spec.market_price_div = Some(4.0);
    let r1 = solve_mdp(&db, &spec, &prices).expect("MC solve 1");
    let r2 = solve_mdp(&db, &spec, &prices).expect("MC solve 2");
    assert_eq!(r1, r2, "seeded MDP MC rollouts must be bit-for-bit deterministic");
    assert_eq!(r1.rollouts_completed, 20_000);
    let rel_err = (r1.mc_mean_div - r1.expected_cost_div).abs() / r1.expected_cost_div;
    assert!(
        rel_err < 0.03,
        "MC mean {} drifted {:.2}% from exact {}",
        r1.mc_mean_div,
        rel_err * 100.0,
        r1.expected_cost_div
    );
    assert!(r1.mc_p10_div <= r1.mc_p50_div);
    assert!(r1.mc_p50_div <= r1.mc_p90_div);
    assert!(r1.mc_p90_div <= r1.mc_p95_div);
    assert_eq!(
        r1.craft_vs_buy.as_ref().expect("craft_vs_buy").verdict,
        CraftVsBuyVerdict::Craft
    );

    // 2. TossUp verdict (market price within ±5%)
    spec.market_price_div = Some(3.05);
    let r_toss = solve_mdp(&db, &spec, &prices).expect("MC tossup");
    assert_eq!(
        r_toss.craft_vs_buy.as_ref().expect("craft_vs_buy").verdict,
        CraftVsBuyVerdict::TossUp
    );

    // 3. Buy verdict (market price 25% below exact 3.03d)
    spec.market_price_div = Some(2.25);
    let r_buy = solve_mdp(&db, &spec, &prices).expect("MC buy");
    assert_eq!(
        r_buy.craft_vs_buy.as_ref().expect("craft_vs_buy").verdict,
        CraftVsBuyVerdict::Buy
    );

    // 4. JSON roundtrip of full MdpSolution
    let json_str = serde_json::to_string(&r1).expect("serialize MdpSolution");
    let roundtrip: MdpSolution = serde_json::from_str(&json_str).expect("deserialize MdpSolution");
    assert_eq!(roundtrip.slot_key, r1.slot_key);
    assert_eq!(roundtrip.policy.len(), r1.policy.len());
    approx_eq(roundtrip.expected_cost_div, r1.expected_cost_div, 1e-12);
    approx_eq(roundtrip.mc_mean_div, r1.mc_mean_div, 1e-12);
}

#[test]
fn test_mdp_missing_prices_zero_hardcoding() {
    let db = mdp_geometric_db();
    let empty_prices = SolverPrices::empty(22.5, 250.0);

    // 1. Rare craft with empty SolverPrices: uses Exalted Orb exchange-rate identity cleanly,
    //    never panics, and records every skipped unpriced currency in `missing_prices`.
    let mut spec_rare = minimal_rare_spec(
        "Ring",
        vec![TargetModSpec {
            label: "TargetP".into(),
            side: AffixSide::Prefix,
            families: vec!["TargetP".into()],
            max_tier: Some(1),
            allow_desecrated: true,
            allow_essence: true,
        }],
        1.0,
    );
    spec_rare.allow_annul = true;
    spec_rare.allow_desecrate = true;
    spec_rare.allow_catalysts = true;
    let sol = solve_mdp(&db, &spec_rare, &empty_prices).expect("rare empty-price solve");
    assert!(sol.bellman_residual < 1e-10);
    assert!(
        sol.missing_prices.iter().any(|m| m == "Greater Exalted Orb"),
        "expected Greater Exalted Orb in missing_prices: {:?}",
        sol.missing_prices
    );
    assert!(
        sol.missing_prices.iter().any(|m| m == "Perfect Exalted Orb"),
        "expected Perfect Exalted Orb in missing_prices: {:?}",
        sol.missing_prices
    );

    // 2. Magic craft with empty SolverPrices: no Augment/Regal/Essence priced -> clean UnreachableGoal!
    let mut spec_magic = spec_rare;
    spec_magic.start_rarity = StartRarity::Magic;
    assert!(matches!(
        solve_mdp(&db, &spec_magic, &empty_prices),
        Err(MdpError::UnreachableGoal { .. })
    ));
}

#[test]
fn test_mdp_normal_base_transmute_magic_annul_alchemy_and_chaos() {
    let json = r#"{
      "Gloves (INT)": {
        "prefix": [
          {
            "family": "DefencesPercent",
            "tags": ["defences"],
            "tiers": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Unassailable"},
              {"ilvl": 30, "weight": 3000, "weight_known": true, "str": "(43—55)% increased Energy Shield", "name": "Reinforced"}
            ]
          },
          {
            "family": "BaseLocalDefences",
            "tags": ["defences"],
            "tiers": [
              {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Blazing"},
              {"ilvl": 46, "weight": 1000, "weight_known": true, "str": "+(42—47) to maximum Energy Shield", "name": "Seething"},
              {"ilvl": 16, "weight": 3000, "weight_known": true, "str": "+(18—24) to maximum Energy Shield", "name": "Glimmering"}
            ]
          },
          {
            "family": "IncreasedLife",
            "tags": ["life"],
            "tiers": [
              {"ilvl": 60, "weight": 2000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"},
              {"ilvl": 10, "weight": 2000, "weight_known": true, "str": "+(10—19) to maximum Life", "name": "Hale"}
            ]
          },
          {
            "family": "IncreasedMana",
            "tags": ["mana"],
            "tiers": [
              {"ilvl": 40, "weight": 2000, "weight_known": true, "str": "+(50—69) to maximum Mana", "name": "Cobalt"}
            ]
          }
        ],
        "suffix": [
          {
            "family": "FireResistance",
            "tags": ["fire", "resistance"],
            "tiers": [
              {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Fire Resistance", "name": "of Tzteosh"},
              {"ilvl": 20, "weight": 2000, "weight_known": true, "str": "+(16—20)% to Fire Resistance", "name": "of the Hearth"}
            ]
          },
          {
            "family": "Intelligence",
            "tags": ["attribute"],
            "tiers": [
              {"ilvl": 60, "weight": 2000, "weight_known": true, "str": "+(25—30) to Intelligence", "name": "of the Genius"}
            ]
          },
          {
            "family": "Dexterity",
            "tags": ["attribute"],
            "tiers": [
              {"ilvl": 20, "weight": 2000, "weight_known": true, "str": "+(10—15) to Dexterity", "name": "of the Fox"}
            ]
          }
        ],
        "perfect_essence": [
          {"gen": "suffix", "ilvl": 1, "name": "Essence of Horror", "family": "SoulCore", "str": "60% increased effect of Socketed Augment Items"}
        ]
      }
    }"#;
    let db = Poe2Db::load_from_str(json).expect("valid Gloves (INT) db");
    let mut prices = SolverPrices::test_fixture();
    prices.insert("Orb of Transmutation", 0.02);
    prices.insert("Orb of Augmentation", 0.02);
    prices.insert("Regal Orb", 0.06);

    // 1. Validation: Normal starting base rejects non-zero starting mods / desec / frac / crafted.
    let mut bad_normal = minimal_rare_spec(
        "Gloves (INT)",
        vec![TargetModSpec {
            label: "T1 %ES".into(),
            side: AffixSide::Prefix,
            families: vec!["DefencesPercent".into()],
            max_tier: Some(1),
            allow_desecrated: false,
            allow_essence: false,
        }],
        1.0,
    );
    bad_normal.start_rarity = StartRarity::Normal;
    bad_normal.start_junk_p = 1;
    assert!(matches!(
        solve_mdp(&db, &bad_normal, &prices),
        Err(MdpError::InvalidParameter { .. })
    ));
    bad_normal.start_junk_p = 0;
    bad_normal.start_crafted_used = true;
    assert!(matches!(
        solve_mdp(&db, &bad_normal, &prices),
        Err(MdpError::InvalidParameter { .. })
    ));

    // 2. Normal-base Magic-fishing Annul loop:
    //    When T2 dilution sits at ilvl 60 (above Perfect Exalt/Regal min_ilvl 50, below
    //    Perfect Transmute/Augment min_ilvl 70!) on an expensive 20d Normal white base,
    //    Magic-fishing (Normal -> Perfect Transmute -> Annul <-> Perfect Augment) strictly beats
    //    upgrading to Rare!
    let fish_db = Poe2Db::load_from_str(r#"{
      "Boots (INT)": {
        "prefix": [
          {
            "family": "MovementVelocity",
            "tags": ["speed"],
            "tiers": [
              {"ilvl": 82, "weight": 1000, "weight_known": true, "str": "35% increased Movement Speed", "name": "Hellion's"},
              {"ilvl": 65, "weight": 12000, "weight_known": true, "str": "30% increased Movement Speed", "name": "Cheetah's"}
            ]
          },
          {
            "family": "IncreasedLife",
            "tags": ["life"],
            "tiers": [
              {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(70—89) to maximum Life", "name": "Vigorous"}
            ]
          }
        ],
        "suffix": [
          {
            "family": "FireResistance",
            "tags": ["fire", "resistance"],
            "tiers": [
              {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(41—45)% to Fire Resistance", "name": "of Tzteosh"}
            ]
          }
        ]
      }
    }"#).expect("valid Magic-fishing Boots db");
    let mut spec_fish = minimal_rare_spec(
        "Boots (INT)",
        vec![TargetModSpec {
            label: "T1 MS".into(),
            side: AffixSide::Prefix,
            families: vec!["MovementVelocity".into()],
            max_tier: Some(1),
            allow_desecrated: false,
            allow_essence: false,
        }],
        20.0,
    );
    spec_fish.ilvl = 82;
    spec_fish.start_rarity = StartRarity::Normal;
    spec_fish.allow_annul = true;
    spec_fish.allow_chaos = false;
    spec_fish.rollouts = 15_000;
    spec_fish.seed = 2026;
    let mut fish_prices = prices.clone();
    fish_prices.prices_chaos.remove("orb of alchemy");

    let sol_fish = solve_mdp(&fish_db, &spec_fish, &fish_prices).expect("Magic-fishing MDP solves");
    assert_eq!(sol_fish.start_state.rarity, 0);
    assert!(
        sol_fish.bellman_residual < 1e-9,
        "bellman_residual = {}",
        sol_fish.bellman_residual
    );
    assert!(
        sol_fish.policy[0].action.contains("Transmutation"),
        "expected Transmutation from Normal start, got: {:?}",
        sol_fish.policy[0]
    );
    assert!(
        sol_fish
            .policy
            .iter()
            .any(|r| r.state.rarity == 1 && r.action == "Orb of Annulment"),
        "expected Magic-rarity Orb of Annulment in Magic-fishing loop: {:?}",
        sol_fish.policy
    );
    assert!(
        sol_fish
            .policy
            .iter()
            .any(|r| r.state.rarity == 1
                && r.state.hit_mask == 0
                && r.state.junk_p == 0
                && r.state.junk_s == 0
                && r.action.contains("Augmentation")),
        "expected 0-mod Magic Augmentation after Annul: {:?}",
        sol_fish.policy
    );
    let fish_rel_err =
        (sol_fish.mc_mean_div - sol_fish.expected_cost_div).abs() / sol_fish.expected_cost_div;
    assert!(
        fish_rel_err < 0.03,
        "Magic-fishing MC mean {} drifted {:.2}% from exact {}",
        sol_fish.mc_mean_div,
        fish_rel_err * 100.0,
        sol_fish.expected_cost_div
    );

    // 3. Full Normal-base craft with Transmute + Augment + Annul + Alchemy + Chaos + Essence of Horror (SoulCore)!
    let mut spec_full = minimal_rare_spec(
        "Gloves (INT)",
        vec![
            TargetModSpec {
                label: "T1 DefencesPercent".into(),
                side: AffixSide::Prefix,
                families: vec!["DefencesPercent".into()],
                max_tier: Some(1),
                allow_desecrated: true,
                allow_essence: true,
            },
            TargetModSpec {
                label: "T1-2 BaseLocalDefences".into(),
                side: AffixSide::Prefix,
                families: vec!["BaseLocalDefences".into()],
                max_tier: Some(2),
                allow_desecrated: true,
                allow_essence: true,
            },
            TargetModSpec {
                label: "SoulCore".into(),
                side: AffixSide::Suffix,
                families: vec!["SoulCore".into()],
                max_tier: None,
                allow_desecrated: true,
                allow_essence: true,
            },
        ],
        2.0,
    );
    spec_full.ilvl = 81;
    spec_full.start_rarity = StartRarity::Normal;
    spec_full.allow_annul = true;
    spec_full.allow_chaos = true;
    spec_full.allow_desecrate = true;
    spec_full.allow_essences = true;
    spec_full.allow_omen_of_light = true;
    spec_full.market_price_div = Some(30.0);
    spec_full.rollouts = 15_000;
    spec_full.seed = 777;

    let sol_full = solve_mdp(&db, &spec_full, &prices).expect("full Normal Gloves MDP solves");
    assert_eq!(sol_full.start_state.rarity, 0);
    assert!(
        sol_full.bellman_residual < 1e-9,
        "bellman_residual = {}",
        sol_full.bellman_residual
    );
    assert!(
        sol_full
            .policy
            .iter()
            .any(|r| r.action.contains("Essence of Horror")),
        "expected Essence of Horror in optimal policy for SoulCore target: {:?}",
        sol_full.policy
    );
    let full_rel_err =
        (sol_full.mc_mean_div - sol_full.expected_cost_div).abs() / sol_full.expected_cost_div;
    assert!(
        full_rel_err < 0.03,
        "full Normal Gloves MC mean {} drifted {:.2}% from exact {}",
        sol_full.mc_mean_div,
        full_rel_err * 100.0,
        sol_full.expected_cost_div
    );
    let cvb = sol_full
        .craft_vs_buy
        .as_ref()
        .expect("craft_vs_buy summary present");
    assert_eq!(cvb.batch_size, 10);
    approx_eq(cvb.batch_expected_profit_div, 10.0 * cvb.savings_div, 1e-9);
    approx_eq(
        cvb.roi_pct,
        (cvb.savings_div / cvb.expected_craft_cost_div) * 100.0,
        1e-9,
    );
    assert!(cvb.batch_prob_profitable >= 0.0 && cvb.batch_prob_profitable <= 1.0);

    // 4. Chaos Orb / Greater Chaos Orb / Perfect Chaos Orb on an expensive Rare base:
    //    Verify Chaos strictly beats buying a new 100d base and matches MC rollout parity < 3%!
    let mut spec_chaos = minimal_rare_spec(
        "Gloves (INT)",
        vec![TargetModSpec {
            label: "T1 DefencesPercent".into(),
            side: AffixSide::Prefix,
            families: vec!["DefencesPercent".into()],
            max_tier: Some(1),
            allow_desecrated: false,
            allow_essence: false,
        }],
        100.0,
    );
    spec_chaos.ilvl = 81;
    spec_chaos.start_junk_p = 3;
    spec_chaos.start_junk_s = 3;
    spec_chaos.allow_chaos = true;
    spec_chaos.allow_annul = false;
    spec_chaos.rollouts = 15_000;
    spec_chaos.seed = 99;

    let sol_chaos = solve_mdp(&db, &spec_chaos, &prices).expect("Rare Chaos spam MDP solves");
    assert!(sol_chaos.bellman_residual < 1e-9);
    assert!(
        sol_chaos.policy[0].action.contains("Chaos Orb"),
        "expected Chaos Orb on full 6-mod expensive Rare base: {:?}",
        sol_chaos.policy[0]
    );
    assert!(
        sol_chaos.expected_cost_div < 110.0,
        "Chaos spamming should cost far less than restarting 100d bases: {}",
        sol_chaos.expected_cost_div
    );
    let chaos_rel_err =
        (sol_chaos.mc_mean_div - sol_chaos.expected_cost_div).abs() / sol_chaos.expected_cost_div;
    assert!(
        chaos_rel_err < 0.03,
        "Chaos MC mean {} drifted {:.2}% from exact {}",
        sol_chaos.mc_mean_div,
        chaos_rel_err * 100.0,
        sol_chaos.expected_cost_div
    );

    // 5. Alchemy on Normal base when only Orb of Alchemy is priced:
    //    Verifies exact 2P+2S without-replacement math on a 3-family prefix DB.
    let alch_db = uniform_three_family_db();
    let mut alch_prices = SolverPrices::empty(20.0, 100.0);
    alch_prices.insert("Orb of Alchemy", 0.20); // 0.01d
    let mut spec_alch = minimal_rare_spec(
        "Ring",
        vec![TargetModSpec {
            label: "TargetFam".into(),
            side: AffixSide::Prefix,
            families: vec!["TargetFam".into()],
            max_tier: Some(1),
            allow_desecrated: false,
            allow_essence: false,
        }],
        1.0,
    );
    spec_alch.start_rarity = StartRarity::Normal;
    spec_alch.allow_chaos = false;
    spec_alch.allow_annul = false;
    // Remove Exalt by making TargetFam the ONLY prefix? No, uniform_three_family_db has 3 prefixes:
    // TargetFam (1000), MissA (2000), MissB (2000).
    // Draw 1 prefix: p1 = 1/5. Miss -> blocks MissA or MissB (2000), remaining = 3000 -> Draw 2: p2 = 1/3.
    // Exact Alchemy hit prob in 2P draws = 1 - (4/5)*(2/3) = 7/15!
    // If Alchemy misses (2P junk = MissA+MissB, 2S junk), Exalted Orb (0.01d) on 3rd prefix is 100% TargetFam!
    let sol_alch = solve_mdp(&alch_db, &spec_alch, &alch_prices).expect("Normal Alchemy MDP solves");
    assert_eq!(sol_alch.policy[0].action, "Orb of Alchemy");
    approx_eq(sol_alch.policy[0].p_progress, 7.0 / 15.0, 1e-12);
    // Expected remaining = 0.01 (Alch) + (8/15) * 0.01 (Exalt 3rd prefix -> 100% hit)
    approx_eq(
        sol_alch.expected_remaining_div,
        0.01 + (8.0 / 15.0) * 0.01,
        1e-10,
    );
}

#[test]
fn test_mdp_two_fractured_same_side_double_fracture_essence_cycle() {
    use poe2_craft_sim::{FRAC_2P_JUNK, FRAC_2S_JUNK};

    // 1. 2-Fractured Suffix Gloves (`FRAC_2S_JUNK`, 2 fractured junk suffixes + 1 open suffix):
    //    Targeting `IncreaseSocketedGemLevel:t1` (+2 Melee Skills) on Suffix.
    //    With expensive Omen of Light (10d) vs cheap Suffix Scrubber Essence (0.05d) + Dextral Necro
    //    + Preserved Rib, Howard Policy Iteration + Tarjan SCC MUST automatically discover the
    //    Double Fracture Essence Cycle (`Preserved Rib -> Scrubber Essence -> Dextral Necro + Rib`)
    //    and match the exact closed-form geometric series cost to < 1e-9!
    let gloves_db = Poe2Db::load_from_str(r#"{
      "Gloves (INT)": {
        "prefix": [
          {"family": "LocalEnergyShield", "tags": ["defences"], "tiers": [
            {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(50—60) to maximum Energy Shield", "name": "Resplendent"}
          ]}
        ],
        "suffix": [
          {"family": "IncreaseSocketedGemLevel", "tags": ["attack", "gem"], "tiers": [
            {"ilvl": 75, "weight": 500, "weight_known": true, "str": "+2 to Level of all Melee Skills", "name": "of the Grandmaster"}
          ]},
          {"family": "FireResistance", "tags": ["fire", "resistance"], "tiers": [
            {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of the Magma"}
          ]},
          {"family": "ColdResistance", "tags": ["cold", "resistance"], "tiers": [
            {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Polar"}
          ]},
          {"family": "LightningResistance", "tags": ["lightning", "resistance"], "tiers": [
            {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Lightning Resistance", "name": "of the Tempest"}
          ]},
          {"family": "Intelligence", "tags": ["attribute"], "tiers": [
            {"ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(25—30) to Intelligence", "name": "of the Genius"}
          ]},
          {"family": "Dexterity", "tags": ["attribute"], "tiers": [
            {"ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(25—30) to Dexterity", "name": "of the Fox"}
          ]},
          {"family": "IgniteDuration", "tags": [], "tiers": [
            {"ilvl": 35, "weight": 1500, "weight_known": true, "str": "(12—16)% reduced Ignite Duration on you", "name": "of Dousing"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "perfect_essence": [
          {"gen": "suffix", "ilvl": 72, "name": "Perfect Essence of Opulence", "family": "EssenceGoldDropped", "is_alloy": false, "str": "(10—15)% increased Quantity of Gold Dropped by Slain Enemies"},
          {"gen": "suffix", "ilvl": 1, "name": "Essence of the Abyss", "family": "EssenceAbyss", "is_alloy": false, "str": "Mark of the Abyssal Lord"}
        ]
      }
    }"#).expect("valid 2-frac Gloves db");

    // Clean prices (cpd = 20.0): Preserved Rib = 2c (0.10d), Dextral Necro = 4c (0.20d),
    // Perfect Essence of Opulence = 1c (0.05d), Omen of Light = 200c (10.0d), Base = 50d!
    let mut pr = SolverPrices::empty(20.0, 200.0);
    pr.insert("Preserved Rib", 2.0);
    pr.insert("Omen of Dextral Necromancy", 4.0);
    pr.insert("Perfect Essence of Opulence", 1.0);
    pr.insert("Omen of Light", 200.0);
    pr.insert("Orb of Annulment", 5.0);
    pr.insert("Greater Exalted Orb", 2.0);

    let mut spec_2s = minimal_rare_spec(
        "Gloves (INT)",
        vec![TargetModSpec {
            label: "+2 Melee Skills".into(),
            side: AffixSide::Suffix,
            families: vec!["IncreaseSocketedGemLevel".into()],
            max_tier: Some(1),
            allow_desecrated: true,
            allow_essence: true,
        }],
        50.0,
    );
    spec_2s.start_rarity = StartRarity::Rare;
    spec_2s.start_fractured = FRAC_2S_JUNK;
    spec_2s.start_junk_p = 3; // 3/3 Prefixes full -> Exalt/open-slot Prefix impossible; pure 2-Frac Suffix Cycle!
    spec_2s.start_junk_s = 3; // 2 fractured junk suffixes + 1 unfractured Desecrated junk suffix!
    spec_2s.start_desec_state = poe2_craft_sim::DESEC_JUNK_S;
    spec_2s.allow_desecrate = true;
    spec_2s.allow_essences = true;
    spec_2s.allow_omen_of_light = true;
    spec_2s.allow_annul = false;
    spec_2s.allow_chaos = false;
    spec_2s.rollouts = 15_000;
    spec_2s.seed = 2026;

    let sol_2s = solve_mdp(&gloves_db, &spec_2s, &pr).expect("2-frac Suffix Gloves solves");
    assert!(
        sol_2s.bellman_residual < 1e-9,
        "bellman_residual = {}",
        sol_2s.bellman_residual
    );
    assert!(
        sol_2s
            .policy
            .iter()
            .any(|r| r.action.contains("Perfect Essence of Opulence (scrub desec)")),
        "optimal policy must use Scrubber Essence on DESEC_JUNK_S: {:?}",
        sol_2s.policy
    );
    let replace_row = sol_2s
        .policy
        .iter()
        .find(|r| r.action.contains("Dextral Necro (replace)"))
        .expect("optimal policy must use Dextral Necro (replace) to close the Double Fracture Essence Cycle");
    assert!(
        !sol_2s
            .policy
            .iter()
            .any(|r| r.action.contains("Omen of Light")),
        "optimal policy must NEVER pay 10d Omen of Light when 0.05d Scrubber Essence cycle exists: {:?}",
        sol_2s.policy
    );

    // Exact closed-form verification on the 2-state cycle:
    // Start state is `3P/3S [desec:junkS] [frac:2S]` -> Scrubber (0.05d) -> Dextral Necro + Rib (0.30d)
    // = 0.35d per cycle, repeating on miss with hit prob `p_hit = replace_row.p_progress`:
    // Exact E[rem] = 0.35 / p_hit!
    let p_hit = replace_row.p_progress;
    let expected_rem_exact = 0.35 / p_hit;
    approx_eq(sol_2s.expected_remaining_div, expected_rem_exact, 1e-9);
    let rel_err = (sol_2s.mc_mean_div - sol_2s.expected_cost_div).abs() / sol_2s.expected_cost_div;
    assert!(
        rel_err < 0.02,
        "2-Frac Essence Cycle MC mean {} drifted {:.2}% from exact {}",
        sol_2s.mc_mean_div,
        rel_err * 100.0,
        sol_2s.expected_cost_div
    );

    // 2. Validation checks for FRAC_2P_JUNK / FRAC_2S_JUNK:
    let mut bad_magic = spec_2s.clone();
    bad_magic.start_rarity = StartRarity::Magic;
    assert!(matches!(
        solve_mdp(&gloves_db, &bad_magic, &pr),
        Err(MdpError::InvalidParameter { .. })
    ));
    let mut bad_junk = spec_2s.clone();
    bad_junk.start_junk_s = 1;
    assert!(matches!(
        solve_mdp(&gloves_db, &bad_junk, &pr),
        Err(MdpError::InvalidParameter { .. })
    ));

    // 3. 2-Fractured Prefix Amulet (`FRAC_2P_JUNK`) targeting Spirit (Prefix) + +3 Proj (Suffix):
    let amulet_db = Poe2Db::load_from_str(r#"{
      "Amulet": {
        "prefix": [
          {"family": "BaseSpirit", "tags": ["spirit"], "tiers": [
            {"ilvl": 75, "weight": 400, "weight_known": true, "str": "+(41—50) to Spirit", "name": "Spirit's"}
          ]},
          {"family": "IncreasedLife", "tags": ["life"], "tiers": [
            {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "+(80—90) to maximum Life", "name": "Athlete's"}
          ]},
          {"family": "IncreasedMana", "tags": ["mana"], "tiers": [
            {"ilvl": 50, "weight": 1200, "weight_known": true, "str": "+(50—65) to maximum Mana", "name": "Sapphire"}
          ]},
          {"family": "Accuracy", "tags": ["attack"], "tiers": [
            {"ilvl": 40, "weight": 1200, "weight_known": true, "str": "+(60—80) to Accuracy Rating", "name": "Sharp"}
          ]},
          {"family": "EnergyShield", "tags": ["defences"], "tiers": [
            {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(40—49) to maximum Energy Shield", "name": "Blazing"}
          ]},
          {"family": "ArmourPercent", "tags": ["defences"], "tiers": [
            {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(20—25)% increased Armour", "name": "Reinforced"}
          ]},
          {"family": "EvasionPercent", "tags": ["defences"], "tiers": [
            {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(20—25)% increased Evasion Rating", "name": "Agile"}
          ]}
        ],
        "suffix": [
          {"family": "IncreaseSocketedGemLevel", "tags": ["gem"], "tiers": [
            {"ilvl": 75, "weight": 200, "weight_known": true, "str": "+3 to Level of all Projectile Skills", "name": "of the Marksman"}
          ]},
          {"family": "FireResistance", "tags": ["fire", "resistance"], "tiers": [
            {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of the Magma"}
          ]},
          {"family": "ColdResistance", "tags": ["cold", "resistance"], "tiers": [
            {"ilvl": 72, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Polar"}
          ]},
          {"family": "Intelligence", "tags": ["attribute"], "tiers": [
            {"ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(25—30) to Intelligence", "name": "of the Genius"}
          ]}
        ],
        "desecrated_prefix": [],
        "desecrated_suffix": [],
        "perfect_essence": [
          {"gen": "prefix", "ilvl": 25, "name": "Runic Alloy", "family": "RunicWardPercent", "is_alloy": true, "str": "(24—30)% increased Runic Ward"}
        ]
      }
    }"#).expect("valid 2-frac Amulet db");
    let mut pr_am = SolverPrices::test_fixture();
    pr_am.insert("Preserved Collarbone", 1.5);
    pr_am.insert("Omen of Sinistral Necromancy", 8.0);
    pr_am.insert("Runic Alloy", 1.0);
    pr_am.insert("Omen of Light", 220.0);

    let mut spec_2p = minimal_rare_spec(
        "Amulet",
        vec![
            TargetModSpec {
                label: "T1 Spirit".into(),
                side: AffixSide::Prefix,
                families: vec!["BaseSpirit".into()],
                max_tier: Some(1),
                allow_desecrated: true,
                allow_essence: true,
            },
            TargetModSpec {
                label: "+3 Proj".into(),
                side: AffixSide::Suffix,
                families: vec!["IncreaseSocketedGemLevel".into()],
                max_tier: Some(1),
                allow_desecrated: true,
                allow_essence: true,
            },
        ],
        20.0,
    );
    spec_2p.start_rarity = StartRarity::Rare;
    spec_2p.start_fractured = FRAC_2P_JUNK;
    spec_2p.start_junk_p = 2;
    spec_2p.start_hits = vec![1]; // Already has +3 Proj on Suffix; solve Spirit on 2-Frac Prefix!
    spec_2p.allow_desecrate = true;
    spec_2p.allow_essences = true;
    spec_2p.allow_omen_of_light = true;
    spec_2p.allow_annul = true;
    spec_2p.allow_chaos = true;
    spec_2p.rollouts = 15_000;
    spec_2p.seed = 42;

    let sol_2p = solve_mdp(&amulet_db, &spec_2p, &pr_am).expect("2-frac Prefix Amulet solves");
    assert!(sol_2p.bellman_residual < 1e-9);
    assert!(
        sol_2p
            .policy
            .iter()
            .all(|r| r.state.junk_p >= 2),
        "2 fractured prefixes must NEVER be removed by any action: {:?}",
        sol_2p.policy
    );
    assert!(
        sol_2p
            .policy
            .iter()
            .any(|r| r.action.contains("Runic Alloy (scrub desec)")),
        "2-Frac Prefix Amulet must use Runic Alloy (scrub desec) in cycle: {:?}",
        sol_2p.policy
    );
    let rel_am = (sol_2p.mc_mean_div - sol_2p.expected_cost_div).abs() / sol_2p.expected_cost_div;
    assert!(
        rel_am < 0.03,
        "2-Frac Prefix Amulet MC mean {} drifted {:.2}% from exact {}",
        sol_2p.mc_mean_div,
        rel_am * 100.0,
        sol_2p.expected_cost_div
    );
}
