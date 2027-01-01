//! Iteration 12 Empirical Red Critic regression suite:
//! - **Fix 12A (Bellman Terminal Continuation Confidence Propagation)**:
//!   When a multi-step Bellman chain starts from a high-confidence Step-1 Magic state
//!   (e.g. `Normal 0S Bow -> Transmute -> 1-mod Magic 162% Phys` at `70%` conf) whose EV is
//!   driven by a low-confidence Depth-2/3/4 Rare continuation (`35%` conf), `compute_policy_continuations`
//!   propagates EV-weighted (with `>= 40%` dominance clamp `<= top_ev_conf + 5`) terminal
//!   continuation confidence backwards along the optimal policy onto each root `OutcomeDetail`
//!   (`continuation_confidence: Option<u8>`), and `estimate_rare_outcome_confidence` takes
//!   `step1_conf.min(continuation_confidence)` so `35%` is NEVER laundered to `70%`!

use poe2_craft_solver::{Poe2Db, SolverPrices, parse_poe2_item};
use poe2_merchant::craft_advisor::confidence::propagate_policy_confidences;
use poe2_merchant::craft_advisor::eval::{
    price_outcome_texts_with_conf_and_cpd, price_outcome_texts_with_loaded_model_and_cpd,
};
use poe2_merchant::craft_advisor::policy_iter::{
    PolicyAction, PolicyChoice, PolicyNode, PolicyTarget, PolicyTransition,
};
use poe2_merchant::craft_advisor::{
    CraftAdvisorRequest, DEFAULT_MIN_CONFIDENCE, advise_item_v3_with_evaluator_depth,
    estimate_rare_outcome_confidence,
};
use poe2_merchant::local_model::{
    DEFAULT_BASE_TYPE_KEY, DecayedStat, LOCAL_MODEL_SCHEMA_VERSION, LocalFactorModel,
    ModFactorCurve, ModRollKnot, ModelOverridesFile, SlotFactorModel,
    save_local_factor_model_atomic,
};
use poe2_merchant::poe2price::Poe2PriceEstimate;
use poe2_merchant::v3_pricer::{V3PriceSource, V3PriceVerdict};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);
impl TempDir {
    fn new(label: &str) -> std::io::Result<Self> {
        let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "poe2-iter12-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p)?;
        Ok(Self(p))
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn mk_curve(roll: f64, log_mult: f64, samples: u64) -> ModFactorCurve {
    ModFactorCurve {
        knots: vec![ModRollKnot {
            roll,
            log_mult,
            weight: samples as f64,
            samples,
            last_seen_epoch_s: 0,
        }],
        total_samples: samples,
        last_seen_epoch_s: 0,
    }
}

fn mk_bow_db() -> Result<Poe2Db, String> {
    Poe2Db::load_from_str(
        r#"{
          "Bow": {
            "prefix": [
              {"family":"LocalPhysicalDamagePercent","tags":["attack","physical"],"tiers":[
                {"ilvl":75,"weight":200,"str":"(155—169)% increased Physical Damage","name":"Merciless"}
              ]},
              {"family":"Accuracy","tags":["attack"],"tiers":[
                {"ilvl":1,"weight":1000,"str":"+(20—30) to Accuracy Rating","name":"Bronze"}
              ]}
            ],
            "suffix": [
              {"family":"Dexterity","tags":["attribute"],"tiers":[
                {"ilvl":1,"weight":1000,"str":"+(10—14) to Dexterity","name":"of the Mongoose"}
              ]}
            ],
            "essence": [
              {"gen":"prefix","ilvl":1,"name":"Greater Essence of Abrasion","family":"LocalAddedPhysicalDamage","tags":["attack","physical"],"str":"Adds (25—35) to (50—65) Physical Damage"}
            ],
            "desecrated_prefix": [
              {"ilvl":65,"weight":1,"weight_known":false,"tags":["attack","physical"],"str":"+(18—26) to (38—52) Physical Damage","family":"DesecPhys"}
            ],
            "desecrated_suffix": [
              {"ilvl":65,"weight":1,"weight_known":false,"tags":["attack","speed"],"str":"(14—18)% increased Attack Speed","family":"DesecAS"}
            ]
          }
        }"#,
    )
}

fn mk_bow_prices() -> SolverPrices {
    let mut prices = SolverPrices {
        cpd: 20.0,
        ex_per_div: 250.0,
        ..Default::default()
    };
    for (name, c) in [
        ("Orb of Transmutation", 0.05),
        ("Greater Orb of Transmutation", 0.10),
        ("Perfect Orb of Transmutation", 0.25),
        ("Orb of Augmentation", 0.05),
        ("Greater Orb of Augmentation", 0.10),
        ("Perfect Orb of Augmentation", 0.25),
        ("Regal Orb", 0.20),
        ("Greater Regal Orb", 0.50),
        ("Perfect Regal Orb", 1.50),
        ("Orb of Alchemy", 0.15),
        ("Exalted Orb", 0.50),
        ("Greater Exalted Orb", 1.0),
        ("Perfect Exalted Orb", 4.0),
        ("Greater Essence of Abrasion", 1.0),
        ("Preserved Jawbone", 2.0),
        ("Ancient Jawbone", 10.0),
        ("Omen of Sinistral Necromancy", 2.0),
        ("Omen of Dextral Necromancy", 2.0),
        ("Omen of Abyssal Echoes", 4.0),
    ] {
        prices.prices_chaos.insert(name.to_ascii_lowercase(), c);
    }
    prices
}

fn mk_well_supported_step1_bow_model(league: &str) -> LocalFactorModel {
    let mut slot = SlotFactorModel::default();
    slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.to_string(),
        DecayedStat {
            value: 2.5,
            weight: 80.0,
            samples: 120,
            last_seen_epoch_s: 0,
        },
    );
    slot.base_ex_by_type.insert(
        "Obliterator Bow".to_string(),
        DecayedStat {
            value: 2.5,
            weight: 60.0,
            samples: 100,
            last_seen_epoch_s: 0,
        },
    );
    // High support on Step-1 1-mod Magic mods (`>= 65%` conf on Step-1 Magic text!).
    slot.mods
        .insert("#% increased Physical Damage".into(), mk_curve(162.0, 0.5, 80));
    slot.mods
        .insert("+# to Accuracy Rating".into(), mk_curve(25.0, -0.2, 80));
    slot.mods
        .insert("+# to Dexterity".into(), mk_curve(12.0, -0.2, 80));
    slot.mods
        .insert("Weapon DPS: #".into(), mk_curve(140.0, 0.0, 80));
    slot.mods
        .insert("Physical DPS: #".into(), mk_curve(220.0, 0.0, 80));
    slot.mods
        .insert("Attacks per Second: #".into(), mk_curve(1.25, 0.0, 80));
    slot.mods
        .insert("Rune Sockets: #".into(), mk_curve(0.0, 0.0, 80));
    slot.rolling_abs_log_err = 0.25;
    slot.eval_count = 50;

    let mut model = LocalFactorModel::new(league);
    model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
    model.slots.insert("Bow".into(), slot);
    model
}

/// Fix 12A (End-to-End): On a Normal `0S Obliterator Bow` whose Step-1 Magic `162% Phys` outcome
/// has high confidence (`>= 65%`), when EV is driven by a Depth-2/3 Rare continuation (`Gr. Abrasion`
/// -> `Desecrated`) with LOW confidence (`35%`), Bellman propagation MUST attach
/// `continuation_confidence < 50%` onto the Step-1 `OutcomeDetail`, `estimate_rare_outcome_confidence`
/// MUST return `< 50%` (never laundering `35% -> 70%`), and `advise_item_v3_with_evaluator_depth`
/// with `DEFAULT_MIN_CONFIDENCE` MUST gate to `LOW_CONF`!
///
/// Control: when the same Depth-2/3 Rare continuation has HIGH confidence (`78%`), the move MUST
/// stay ungated (`>= 50%`).
#[test]
fn fix12a_bellman_continuation_propagates_low_conf_depth3_rare_to_step1_magic() {
    let dir = TempDir::new("bow-depth3-conf").expect("create temp dir");
    let league = "Conquerors of Wraeclast";
    let pdb = mk_bow_db().expect("load test Bow poe2db");
    let prices = mk_bow_prices();
    let model = mk_well_supported_step1_bow_model(league);
    save_local_factor_model_atomic(&dir.0, &model).unwrap();
    let ov = ModelOverridesFile::default();

    let normal_bow = "\
Item Class: Bows
Rarity: Normal
Obliterator Bow
--------
Physical Damage: 50-90
Attacks per Second: 1.25
--------
Item Level: 81";

    // Precondition: Step-1 1-mod Magic `162% Phys` has high confidence (`>= 65%`) on its own!
    let step1_magic_phys = "\
Item Class: Bows
Rarity: Magic
Merciless Obliterator Bow
--------
Physical Damage: 131-236 (augmented)
Attacks per Second: 1.25
--------
Item Level: 81
--------
162% increased Physical Damage";
    let p_step1 = parse_poe2_item(step1_magic_phys, &pdb).expect("parse step1 magic");
    let step1_conf = model
        .predict_item_local_fast(
            &ov,
            &p_step1.slot_key,
            &p_step1.base_type,
            step1_magic_phys,
            &p_step1,
            prices.effective_epd(),
        )
        .confidence;
    assert!(
        step1_conf >= 55,
        "Test precondition: Step-1 Magic 162% Phys conf must be >= 55% (> DEFAULT_MIN_CONFIDENCE), got {step1_conf}%"
    );

    let pricing = V3PriceVerdict {
        fair_div: 0.02,
        fast_div: 0.015,
        as_is_ml_div: 0.02,
        ml_estimate: Some(Poe2PriceEstimate {
            price_div: 0.02,
            price_ex: 5.0,
            confidence: 90,
            ..Default::default()
        }),
        source: V3PriceSource::LocalModel,
        reliability: poe2_merchant::live_comps::PriceReliability::High,
        liquidity_note: Some("Normal base floor (42 listings)".to_string()),
        ..Default::default()
    };

    // Oracle returning `(price_div, confidence)`:
    // - Step-1 Magic `162% Phys` alone: low price `0.02d`, HIGH conf `70%`
    // - Step-1 Magic trash misses: `0.01d`, HIGH conf `72%`
    // - Depth-2 Rare (`162% Phys` + `Gr. Abrasion` crafted): `0.03d`, conf `58%` (needs Depth-3!)
    // - Depth-3 Rare (`162% Phys` + `Gr. Abrasion` + `Desecrated` / 3rd mod): HUGE EV `18.0d`,
    //   LOW conf `35%`!
    let make_oracle = |terminal_rare_conf: u8| {
        let pdb_ref = &pdb;
        move |texts: &[&str]| -> Vec<Option<(f64, u8)>> {
            texts
                .iter()
                .map(|t| {
                    let p = parse_poe2_item(t, pdb_ref).ok()?;
                    let has_phys_pct = p
                        .mods
                        .iter()
                        .any(|m| m.text.contains("increased Physical Damage"));
                    let has_flat_phys = p
                        .mods
                        .iter()
                        .any(|m| m.text.contains("Physical Damage") && m.crafted);
                    let has_desec = p.mods.iter().any(|m| m.desecrated);
                    if p.rarity.eq_ignore_ascii_case("Rare")
                        && has_phys_pct
                        && has_flat_phys
                        && (has_desec || p.mods.len() >= 3)
                    {
                        Some((18.0, terminal_rare_conf))
                    } else if p.rarity.eq_ignore_ascii_case("Rare")
                        && has_phys_pct
                        && has_flat_phys
                    {
                        Some((0.03, 58))
                    } else if p.rarity.eq_ignore_ascii_case("Magic") && has_phys_pct {
                        Some((0.02, 70))
                    } else {
                        Some((0.01, 72))
                    }
                })
                .collect()
        }
    };

    // 1. Ungated inspection (`min_confidence: 0`) proves Bellman discovers the multi-step chain
    //    AND propagates `continuation_confidence == Some(35)` onto the Step-1 Magic hit branch.
    let req_ungated = CraftAdvisorRequest {
        item_text: normal_bow,
        league,
        league_dir: &dir.0,
        pdb: &pdb,
        prices: &prices,
        allow_live_comps: false,
        no_cache: true,
        min_craft_net_div: 0.05,
        min_confidence: 0,
        allow_auto_resolve_queue: false,
        poesessid: None,
        bin_override: None,
    };
    let rep_ungated =
        advise_item_v3_with_evaluator_depth(&req_ungated, pricing.clone(), 4, make_oracle(35))
            .expect("ungated depth-4 advise");
    assert_ne!(
        rep_ungated.verdict.badge, "STOP",
        "Depth-4 Bellman must find the profitable Transmute -> Gr. Abrasion -> Desecrate chain"
    );
    assert!(
        rep_ungated.verdict.net_div > 1.0,
        "Expected strong positive EV from Depth-3 terminal Rare, got {:+.2}d",
        rep_ungated.verdict.net_div
    );
    let propagated_hit = rep_ungated
        .verdict
        .outcomes
        .iter()
        .find(|o| o.continuation_confidence.is_some())
        .expect("EV-driving Step-1 branch MUST carry propagated continuation_confidence");
    assert!(
        propagated_hit.continuation_confidence.unwrap() < DEFAULT_MIN_CONFIDENCE,
        "Propagated continuation_confidence must reflect Depth-3 35% Rare (< 50%), got {:?}",
        propagated_hit.continuation_confidence
    );

    let parsed_norm = parse_poe2_item(normal_bow, &pdb).expect("parse normal bow");
    let est_conf = estimate_rare_outcome_confidence(
        &parsed_norm,
        &rep_ungated.verdict,
        &pdb,
        &model,
        &ov,
        prices.effective_epd(),
    );
    assert!(
        est_conf < DEFAULT_MIN_CONFIDENCE,
        "Fix 12A: estimate_rare_outcome_confidence MUST return < 50% (never laundering 35% -> 70%), got {est_conf}%"
    );

    // 2. Gated call (`min_confidence: DEFAULT_MIN_CONFIDENCE`) MUST refuse with `LOW_CONF`!
    let mut req_gated = req_ungated.clone();
    req_gated.min_confidence = DEFAULT_MIN_CONFIDENCE;
    let rep_gated =
        advise_item_v3_with_evaluator_depth(&req_gated, pricing.clone(), 4, make_oracle(35))
            .expect("gated depth-4 advise");
    assert!(
        rep_gated.confidence_gated && rep_gated.verdict.badge == "LOW_CONF",
        "Fix 12A: Low-confidence Depth-3 continuation (35%) MUST gate the Normal->Magic chain to LOW_CONF, got badge={} conf={}% gated={}",
        rep_gated.verdict.badge,
        rep_gated.confidence_score,
        rep_gated.confidence_gated
    );
    assert!(
        rep_gated.confidence_score < DEFAULT_MIN_CONFIDENCE,
        "Gated report confidence_score must be < 50%, got {}%",
        rep_gated.confidence_score
    );

    // 3. Control: when the Depth-3 Rare continuation has HIGH confidence (`78%`), the exact same
    //    multi-step chain MUST remain ungated (`>= 50%`)!
    let rep_high =
        advise_item_v3_with_evaluator_depth(&req_gated, pricing, 4, make_oracle(78))
            .expect("high-conf control depth-4 advise");
    assert!(
        !rep_high.confidence_gated && rep_high.verdict.badge != "LOW_CONF",
        "Fix 12A control: high-confidence Depth-3 continuation (78%) must NOT be falsely gated, got badge={} conf={}%",
        rep_high.verdict.badge,
        rep_high.confidence_score
    );
    assert!(
        rep_high.confidence_score >= DEFAULT_MIN_CONFIDENCE,
        "Control confidence_score must be >= 50%, got {}%",
        rep_high.confidence_score
    );
}

/// Fix 12A (Unit Math): Verify `propagate_policy_confidences` on:
/// 1. Terminal STOP node (`v0_conf` preserved),
/// 2. Acyclic multi-step chain with `>= 40%` EV-dominance clamp (`<= top_ev_conf + 5`),
/// 3. 2-node cyclic SCC (`s1 <-> s2`) propagating exit confidence without cycle laundering,
/// 4. 1-node self-loop (`s -> s`) propagating non-self exit confidence.
#[test]
fn fix12a_propagate_policy_confidences_handles_chains_dominance_clamp_and_cycles() {
    // Graph:
    // - node 0: root (STOP, v0_conf = None)
    // - node 1: Step-1 Magic (`v0_conf = 70`), takes action 0 -> 100% node 2
    // - node 2: Step-2 Rare (`v0_conf = 60`), takes action 0 ->
    //     10% Terminal(20.0d, conf=35) [EV=2.0, 91% of EV!] +
    //     90% Terminal(0.22d, conf=80) [EV=0.198, 9% of EV]
    // - node 3 & node 4: 2-node cyclic SCC (`3 -> 4` 100%; `4 -> 3` 50% + `4 -> Terminal(15d, conf=34)` 50%)
    // - node 5: 1-node self-loop (`5 -> 5` 60% + `5 -> Terminal(10d, conf=36)` 40%)
    // - node 6: Terminal STOP node (`v0_conf = 74`)
    let nodes = vec![
        PolicyNode {
            v0_div: 0.05,
            actions: vec![],
        },
        PolicyNode {
            v0_div: 0.05,
            actions: vec![PolicyAction {
                move_id: "step2".into(),
                short_name: "Gr. Abrasion".into(),
                action_label: "Gr. Abrasion".into(),
                cost_div: 0.05,
                is_zero_risk: true,
                is_no_arb_one_way: false,
                transitions: vec![PolicyTransition {
                    target: PolicyTarget::Node(2),
                    prob: 1.0,
                    extra_cost_div: 0.0,
                }],
            }],
        },
        PolicyNode {
            v0_div: 0.10,
            actions: vec![PolicyAction {
                move_id: "step3".into(),
                short_name: "Sinistral Necro".into(),
                action_label: "Sinistral Necro".into(),
                cost_div: 0.10,
                is_zero_risk: false,
                is_no_arb_one_way: false,
                transitions: vec![
                    PolicyTransition {
                        target: PolicyTarget::Terminal(20.0),
                        prob: 0.10,
                        extra_cost_div: 0.0,
                    },
                    PolicyTransition {
                        target: PolicyTarget::Terminal(0.22),
                        prob: 0.90,
                        extra_cost_div: 0.0,
                    },
                ],
            }],
        },
        PolicyNode {
            v0_div: 1.0,
            actions: vec![PolicyAction {
                move_id: "cycle_a".into(),
                short_name: "Cycle A".into(),
                action_label: "Cycle A".into(),
                cost_div: 0.2,
                is_zero_risk: false,
                is_no_arb_one_way: false,
                transitions: vec![PolicyTransition {
                    target: PolicyTarget::Node(4),
                    prob: 1.0,
                    extra_cost_div: 0.0,
                }],
            }],
        },
        PolicyNode {
            v0_div: 1.0,
            actions: vec![PolicyAction {
                move_id: "cycle_b".into(),
                short_name: "Cycle B".into(),
                action_label: "Cycle B".into(),
                cost_div: 0.2,
                is_zero_risk: false,
                is_no_arb_one_way: false,
                transitions: vec![
                    PolicyTransition {
                        target: PolicyTarget::Node(3),
                        prob: 0.50,
                        extra_cost_div: 0.0,
                    },
                    PolicyTransition {
                        target: PolicyTarget::Terminal(15.0),
                        prob: 0.50,
                        extra_cost_div: 0.0,
                    },
                ],
            }],
        },
        PolicyNode {
            v0_div: 1.0,
            actions: vec![PolicyAction {
                move_id: "self_loop".into(),
                short_name: "Self Loop".into(),
                action_label: "Self Loop".into(),
                cost_div: 0.1,
                is_zero_risk: false,
                is_no_arb_one_way: false,
                transitions: vec![
                    PolicyTransition {
                        target: PolicyTarget::Node(5),
                        prob: 0.60,
                        extra_cost_div: 0.0,
                    },
                    PolicyTransition {
                        target: PolicyTarget::Terminal(10.0),
                        prob: 0.40,
                        extra_cost_div: 0.0,
                    },
                ],
            }],
        },
        PolicyNode {
            v0_div: 2.0,
            actions: vec![],
        },
    ];
    let policy: Vec<PolicyChoice> = vec![
        None,
        Some(0),
        Some(0),
        Some(0),
        Some(0),
        Some(0),
        None,
    ];
    let values = vec![0.05, 2.05, 2.10, 14.2, 14.6, 9.75, 2.0];
    let node_v0_confs = vec![None, Some(70), Some(60), Some(82), Some(80), Some(78), Some(74)];
    let action_term_confs = vec![
        vec![],
        vec![vec![None]],
        vec![vec![Some(35), Some(80)]],
        vec![vec![None]],
        vec![vec![None, Some(34)]],
        vec![vec![None, Some(36)]],
        vec![],
    ];

    let confs = propagate_policy_confidences(
        &nodes,
        &policy,
        &values,
        &node_v0_confs,
        &action_term_confs,
    );

    assert_eq!(confs[0], None);
    assert_eq!(confs[6], Some(74), "STOP node must preserve its own v0_conf");
    let c2 = confs[2].expect("node 2 conf");
    assert!(
        (35..=40).contains(&c2),
        "Node 2 EV-weighted + 40%-dominance clamped conf must be in 35..=40, got {c2}"
    );
    assert_eq!(
        confs[1], confs[2],
        "Node 1 (100% -> Node 2) must inherit Node 2's propagated confidence ({c2}), NOT its own 70%"
    );
    assert_eq!(
        confs[3],
        Some(34),
        "2-node SCC relay node 3 must inherit SCC exit conf 34%"
    );
    assert_eq!(
        confs[4],
        Some(34),
        "2-node SCC exit node 4 must inherit SCC exit conf 34%"
    );
    assert_eq!(
        confs[5],
        Some(36),
        "1-node self-loop node 5 must propagate non-self exit conf 36%"
    );
}

/// Fix 12A (Outcome Pricing Parity): `price_outcome_texts_with_conf_and_cpd` MUST produce
/// bit-exact identical Divine prices to `price_outcome_texts_with_loaded_model_and_cpd` while
/// returning real calibrated confidences (`>= 60%` on well-supported Magic item, `< 50%` on
/// sparse/unseen chase Rare) with zero extra model evaluations.
#[test]
fn fix12a_price_outcome_texts_with_conf_and_cpd_matches_scalar_price_and_surfaces_confidence() {
    let pdb = mk_bow_db().expect("load test Bow poe2db");
    let model = mk_well_supported_step1_bow_model("Conquerors of Wraeclast");
    let ov = ModelOverridesFile::default();
    let epd = 250.0;
    let cpd = 20.0;

    let step1_magic = "\
Item Class: Bows
Rarity: Magic
Merciless Obliterator Bow
--------
Physical Damage: 131-236 (augmented)
Attacks per Second: 1.25
--------
Item Level: 81
--------
162% increased Physical Damage";

    let unseen_chase_rare = "\
Item Class: Bows
Rarity: Rare
Miracle Bow
Obliterator Bow
--------
Physical Damage: 180-310 (augmented)
Attacks per Second: 1.25
--------
Item Level: 81
--------
162% increased Physical Damage
Adds 35 to 60 Physical Damage
+4 to Level of all Projectile Skills";

    let texts = [step1_magic, unseen_chase_rare];
    let with_conf = price_outcome_texts_with_conf_and_cpd(&texts, &model, &ov, epd, cpd, &pdb);
    let scalar_only =
        price_outcome_texts_with_loaded_model_and_cpd(&texts, &model, &ov, epd, cpd, &pdb);

    assert_eq!(with_conf.len(), 2);
    assert_eq!(scalar_only.len(), 2);
    for i in 0..2 {
        assert_eq!(
            with_conf[i].map(|(v, _)| v),
            scalar_only[i],
            "Price at index {i} must be bit-exact identical"
        );
    }
    let magic_conf = with_conf[0].expect("magic priced").1;
    let rare_conf = with_conf[1].expect("rare priced").1;
    assert!(
        magic_conf >= 55 && rare_conf < DEFAULT_MIN_CONFIDENCE,
        "Expected well-supported Magic conf >= 55% and unseen chase Rare conf < 50%, got magic={magic_conf}% rare={rare_conf}%"
    );
}
