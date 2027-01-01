//! Iteration 9 Empirical Red Critic regression suite:
//! - **Fix 9A**: Stage C `Q20 + Iron Runes` projection subtracts `estimate_simple_finish_cost_div`
//!   (Single Source of Truth shared with Stage A `v3_pricer.rs`).
//! - **Fix 9B**: Recency-weighted fresh `+1S` Exceptional prototype count for the `< 20` confidence
//!   gate + steep `> 7d` regime-staleness decay in `aggregate_top_k_bracket`.
//! - **Fix 9C**: Sparse `1-2`-mod Magic/Normal queries NEVER classify `4+`-mod Rares as `Floor`
//!   (`n_floor == 0`) or extrapolate upward above the same-slot/same-tier Rare comp bracket.
//! - **Fix 9D**: `Orb of Alchemy` `Mid` does NOT hardcode `is_hit: true`, `effective_outcome_scale`
//!   guards sub-1c normal bases with `root_ml.max(0.05)` + caps `NormalBase` Alchemy `Miss`, and
//!   dense vendor-trash `Near` brackets (`n_near >= 5`, `<= 0.05d`) anchor `Hybrid` cleanly.
//! - **Fix 9E**: `Astrid's Creativity` separates physical `+1S` Exceptional socket tier from
//!   augment socket count so `2S` Astrid's items NEVER leak into `NonExceptionalOnly` brackets.
//! - **Fix 9F**: Cross-base distance penalty strengthens (`0.08 -> 0.75`) when `>= 8` same-base
//!   comps exist in the active socket tier.

use poe2_craft_solver::Poe2Db;
use poe2_merchant::craft_advisor::eval::{
    compute_normal_base_magic_scale, effective_outcome_scale,
    evaluate_candidates_with_evaluator, price_outcome_texts_with_loaded_model_and_cpd,
};
use poe2_merchant::craft_advisor::moves::{CandidateMove, CandidateOutcome};
use poe2_merchant::craft_advisor::pool_eval::evaluate_alchemy_move;
use poe2_merchant::gbdt::{
    GBDT_EXC_SOCKETS_FEAT, GbdtNode, GbdtTree, SlotGbdtModel,
};
use poe2_merchant::local_model::{
    CompBracketConfig, CompBracketSummary, CompPrototype, CompQueryContext, DEFAULT_BASE_TYPE_KEY,
    DecayedStat, LOCAL_MODEL_SCHEMA_VERSION, LocalFactorModel, ModFactorCurve, ModRollKnot,
    ModelOverridesFile, SlotFactorModel, SlotTrainingExample, adaptive_comp_blend_weight,
    extract_model_features,
};
use poe2_merchant::v3_pricer::{V3PriceSource, V3PriceVerdict};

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

fn mk_const_gbdt(base_log: f64, feat_names: Vec<String>, train_samples: usize) -> SlotGbdtModel {
    let mut gbdt = SlotGbdtModel::default();
    gbdt.feature_names = feat_names;
    gbdt.base_score = base_log;
    gbdt.learning_rate = 0.1;
    gbdt.trees = vec![GbdtTree {
        nodes: vec![GbdtNode {
            feature_idx: -1,
            threshold: 0.0,
            left: 0,
            right: 0,
            value: 0.0,
        }],
    }];
    gbdt.train_samples = train_samples;
    gbdt.min_train_log_ex = -2.0;
    gbdt.max_train_log_ex = 14.0;
    gbdt
}

/// Fix 9A: Stage C `Q20 + Iron Runes` projection MUST subtract `estimate_simple_finish_cost_div`
/// before deciding whether projected `Q20+Iron` beats `as_is`.
#[test]
fn fix9a_stage_c_q20_iron_projection_subtracts_finish_cost_div() {
    let pdb = Poe2Db::empty();
    let epd = 250.0_f64;
    let cpd = 18.0_f64; // 20 Scraps (1.6c) + 2 Greater Iron Runes (1.0c) = 2.6c / 18 = 0.1444d

    let q0_item = "\
Item Class: Body Armours
Rarity: Rare
Test Shell
Vile Robe
--------
Energy Shield: 350 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
95% increased Energy Shield
+45 to maximum Energy Shield
+30% to Fire Resistance";

    let mut slot = SlotFactorModel::default();
    slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.to_string(),
        DecayedStat {
            value: 0.45 * epd,
            weight: 40.0,
            samples: 80,
            last_seen_epoch_s: 0,
        },
    );
    slot.base_ex_by_type.insert(
        "Vile Robe".to_string(),
        DecayedStat {
            value: 0.45 * epd,
            weight: 40.0,
            samples: 80,
            last_seen_epoch_s: 0,
        },
    );
    // Piece-wise ES curve: at as-is ES=350 -> 1.0x (0.45d); at projected Q20+2xIron ES (~500+) ->
    // 0.50 / 0.45 = 1.1111x (0.50d raw projected, so net_proj = 0.50 - 0.1444 = 0.3556d < 0.45d!).
    slot.mods.insert(
        "Energy Shield: #".to_string(),
        ModFactorCurve {
            knots: vec![
                ModRollKnot {
                    roll: 350.0,
                    log_mult: 0.0,
                    weight: 40.0,
                    samples: 40,
                    last_seen_epoch_s: 0,
                },
                ModRollKnot {
                    roll: 480.0,
                    log_mult: (0.50_f64 / 0.45_f64).ln(),
                    weight: 40.0,
                    samples: 40,
                    last_seen_epoch_s: 0,
                },
                ModRollKnot {
                    roll: 900.0,
                    log_mult: (0.50_f64 / 0.45_f64).ln(),
                    weight: 40.0,
                    samples: 40,
                    last_seen_epoch_s: 0,
                },
            ],
            total_samples: 80,
            last_seen_epoch_s: 0,
        },
    );
    slot.mods.insert("+#% to Fire Resistance".to_string(), mk_curve(30.0, 0.0, 40));

    let mut model = LocalFactorModel::default();
    model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
    model.slots.insert("Body Armour (INT)".to_string(), slot);
    let ov = ModelOverridesFile::default();

    let priced = price_outcome_texts_with_loaded_model_and_cpd(&[q0_item], &model, &ov, epd, cpd, &pdb);
    let got = priced[0].expect("priced Q0 2S body armour");
    assert!(
        (got - 0.45).abs() < 0.01,
        "Fix 9A: Q0 2S Rare (as_is=0.45d, raw_proj=0.50d, finish_cost=0.1444d -> net=0.3556d) MUST return as_is 0.45d, NOT 0.50d (got {got:.4}d)"
    );

    // When raw projected value IS genuinely higher (`1.20d`, net = `1.0556d > 0.45d`), Stage C must
    // return `net_proj` (`~1.0556d`), NOT raw `1.20d`!
    let es_curve = model
        .slots
        .get_mut("Body Armour (INT)")
        .expect("slot")
        .mods
        .get_mut("Energy Shield: #")
        .expect("es curve");
    es_curve.knots[1].log_mult = (1.20_f64 / 0.45_f64).ln();
    es_curve.knots[2].log_mult = (1.20_f64 / 0.45_f64).ln();
    let priced_hi =
        price_outcome_texts_with_loaded_model_and_cpd(&[q0_item], &model, &ov, epd, cpd, &pdb);
    let got_hi = priced_hi[0].expect("priced high proj");
    assert!(
        (got_hi - (1.20 - 2.6 / 18.0)).abs() < 0.01,
        "Fix 9A: profitable Q20+Iron projection must subtract finish_cost (~1.0556d, NOT raw 1.20d), got {got_hi:.4}d"
    );
}

/// Fix 9B: Stale (`> 7d`) `+1S` Exceptional prototypes must NOT defeat the `< 20` confidence gate,
/// and stale `> 7d` outliers must not drown out fresh `<= 3d` comps in `aggregate_top_k_bracket`.
#[test]
fn fix9b_stale_exceptional_prototypes_do_not_defeat_confidence_gate_or_drown_fresh_comps() {
    let now_s = 1_800_000_000u64;
    let epd = 250.0_f64;

    let mut slot = SlotFactorModel::default();
    slot.rolling_abs_log_err = 0.22;
    slot.eval_count = 100;
    slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.to_string(),
        DecayedStat { value: 25.0, weight: 40.0, samples: 120, last_seen_epoch_s: now_s },
    );
    slot.base_ex_by_type.insert(
        "Gothic Quarterstaff".to_string(),
        DecayedStat { value: 25.0, weight: 40.0, samples: 120, last_seen_epoch_s: now_s },
    );
    slot.mods.insert("Weapon DPS: #".to_string(), mk_curve(600.0, 0.4, 80));
    slot.mods.insert("Rune Sockets: #".to_string(), mk_curve(3.0, 1.5, 45));
    slot.gbdt = Some(mk_const_gbdt(
        (0.50 * epd).ln(),
        vec!["Weapon DPS: #".into(), "Rune Sockets: #".into()],
        125,
    ));
    slot.comp_base_types = vec!["Gothic Quarterstaff".into()];
    slot.comp_feature_vocab = vec!["Rune Sockets: #".into(), "Weapon DPS: #".into()];

    // 80 fresh 2S non-exceptional comps (`age = 1h`)
    for i in 0..80u64 {
        let p_ex = 0.05 * epd;
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: p_ex.ln() as f32,
            model_ln_ex: p_ex.ln() as f32,
            total_score: 0.4,
            sample_weight: 1.0,
            observed_epoch_s: now_s - 3600 - i * 60,
            val_feats: vec![(1, 0.4)],
        });
    }
    // 44 STALE 10-day-old 3S Exceptional prototypes at 280d + ONLY 1 FRESH 3S prototype at 0.50d
    for i in 0..44u64 {
        let p_ex = 280.0 * epd;
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: p_ex.ln() as f32,
            model_ln_ex: p_ex.ln() as f32,
            total_score: 1.9,
            sample_weight: 1.0,
            observed_epoch_s: now_s - 10 * 86_400 - i * 60,
            val_feats: vec![(0, 1.5), (1, 0.4)],
        });
    }
    slot.comp_prototypes.push(CompPrototype {
        base_type_id: 0,
        ln_clear_ex: (0.50 * epd).ln() as f32,
        model_ln_ex: (0.50 * epd).ln() as f32,
        total_score: 1.9,
        sample_weight: 1.0,
        observed_epoch_s: now_s - 3600,
        val_feats: vec![(0, 1.5), (1, 0.4)],
    });

    let eff_fresh = slot.exc_socket_effective_fresh_count(None, now_s);
    assert!(
        eff_fresh < 20.0 && (eff_fresh - 1.0).abs() < 1e-6,
        "Fix 9B: 44 stale 10d + 1 fresh 3S protos must have effective fresh count ~1.0 (< 20), got {eff_fresh:.3}"
    );

    let mut model = LocalFactorModel::default();
    model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
    model.slots.insert("Quarterstaff".to_string(), slot);
    let ov = ModelOverridesFile::default();

    let pdb = Poe2Db::empty();
    let qs_2s_txt = "\
Item Class: Quarterstaves
Rarity: Rare
Test Staff
Gothic Quarterstaff
--------
Physical Damage: 250-450 (augmented)
Attacks per Second: 1.71
--------
Sockets: S S
--------
Item Level: 82
--------
120% increased Physical Damage";
    let qs_3s_txt = "\
Item Class: Quarterstaves
Rarity: Rare
Test Staff
Gothic Quarterstaff
--------
Physical Damage: 250-450 (augmented)
Attacks per Second: 1.71
--------
Sockets: S S S
--------
Item Level: 82
--------
120% increased Physical Damage";
    let p_2s = poe2_craft_solver::parse_poe2_item(qs_2s_txt, &pdb).expect("parse 2S staff");
    let p_3s = poe2_craft_solver::parse_poe2_item(qs_3s_txt, &pdb).expect("parse 3S staff");
    let pred_2s = model.predict_item_local(&ov, "Quarterstaff", "Gothic Quarterstaff", qs_2s_txt, &p_2s, epd);
    let pred_3s = model.predict_item_local(&ov, "Quarterstaff", "Gothic Quarterstaff", qs_3s_txt, &p_3s, epd);
    assert!(
        pred_2s.confidence >= 50,
        "Fresh 2S Quarterstaff (n=80) must remain ungated (>= 50%), got {}",
        pred_2s.confidence
    );
    assert!(
        pred_3s.confidence < 50,
        "Fix 9B: 3S Quarterstaff with 44 stale 10d + 1 fresh proto MUST cap confidence < 50%, got {}",
        pred_3s.confidence
    );

    // Also verify `aggregate_top_k_bracket` recency weighting prevents 12d-old 280d outliers from
    // drowning out fresh 1d 0.05d comps inside `top_k`.
    let mut rec_slot = SlotFactorModel::default();
    rec_slot.comp_base_types = vec!["Gothic Quarterstaff".into()];
    rec_slot.comp_feature_vocab = vec!["Weapon DPS: #".into()];
    for i in 0..6u64 {
        rec_slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: (0.05 * epd).ln() as f32,
            model_ln_ex: (0.05 * epd).ln() as f32,
            total_score: 0.4,
            sample_weight: 1.0,
            observed_epoch_s: now_s - 86_400 + i * 60,
            val_feats: vec![(0, 0.4)],
        });
        rec_slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: (280.0 * epd).ln() as f32,
            model_ln_ex: (0.05 * epd).ln() as f32,
            total_score: 0.4,
            sample_weight: 1.0,
            observed_epoch_s: now_s - 12 * 86_400 + i * 60,
            val_feats: vec![(0, 0.4)],
        });
    }
    let (_, rec_sum) = rec_slot
        .predict_comp_bracket_with_config(
            "Gothic Quarterstaff",
            (0.05 * epd).ln(),
            &[("Weapon DPS: #", 0.4)],
            epd,
            CompBracketConfig::default(),
            Some(now_s),
        )
        .expect("recency bracket");
    assert!(
        rec_sum.bracket_div < 0.25,
        "Fix 9B: 6 fresh 0.05d comps must strongly outweigh 6 stale 12d 280d outliers (got {:.4}d)",
        rec_sum.bracket_div
    );
}

/// Fix 9C: A 1-mod Magic 2S Tower Shield against 12 4-6-mod 2S Rare shields at 0.11d-0.55d must
/// NEVER classify those Rares as `Floor` and must NEVER extrapolate upward above 0.55d.
#[test]
fn fix9c_sparse_magic_shield_never_classifies_4mod_rares_as_floor_or_extrapolates_upward() {
    let now_s = 1_800_000_000u64;
    let epd = 250.0_f64;

    let mut slot = SlotFactorModel::default();
    slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.to_string(),
        DecayedStat { value: 2.0 * epd, weight: 30.0, samples: 60, last_seen_epoch_s: now_s },
    );
    slot.base_ex_by_type.insert(
        "Tawhoan Tower Shield".to_string(),
        DecayedStat { value: 2.0 * epd, weight: 30.0, samples: 60, last_seen_epoch_s: now_s },
    );
    slot.mods.insert("Rune Sockets: #".into(), mk_curve(2.0, 0.9, 30));
    slot.mods.insert("+#% to Chaos Resistance".into(), mk_curve(25.0, 0.6, 30));
    slot.mods.insert("Armour: #".into(), mk_curve(600.0, 0.3, 30));
    slot.gbdt = Some(mk_const_gbdt(
        (2.44 * epd).ln(),
        vec!["Rune Sockets: #".into(), "+#% to Chaos Resistance".into()],
        60,
    ));

    slot.comp_base_types = vec!["Tawhoan Tower Shield".into()];
    slot.comp_feature_vocab = vec![
        "Rune Sockets: #".into(),
        "+#% to Chaos Resistance".into(),
        "+# to maximum Life".into(),
        "+#% to Fire Resistance".into(),
        "+#% to Cold Resistance".into(),
        "+# to Strength".into(),
    ];
    // 12 4-6-mod 2S Rare shields at 0.11d..0.55d (plus 20 0S comps so n_protos >= 30 for Hybrid)
    for i in 0..12u64 {
        let div = 0.11 + (i as f64) * 0.04;
        let ln_clear = (div * epd).ln() as f32;
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: ln_clear,
            model_ln_ex: (0.25 * epd).ln() as f32,
            total_score: 2.2,
            sample_weight: 1.0,
            observed_epoch_s: now_s - i * 60,
            val_feats: vec![(0, 0.9), (1, 0.4), (2, 0.3), (3, 0.25), (4, 0.2), (5, 0.15)],
        });
    }
    for i in 0..20u64 {
        let ln_clear = (0.05 * epd).ln() as f32;
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: ln_clear,
            model_ln_ex: ln_clear,
            total_score: 0.4,
            sample_weight: 1.0,
            observed_epoch_s: now_s - i * 60,
            val_feats: vec![(2, 0.3)],
        });
    }

    // 1. Direct CompBracket check with high `q_model_ln_ex` (2.44d >> 0.25d Rare comps)
    let q_feats = vec![
        ("Rune Sockets: #", 0.9),
        ("+#% to Chaos Resistance", 0.6),
    ];
    let q_ctx = CompQueryContext {
        is_non_rare: true,
        is_exc_sockets: Some(true),
        explicit_affix_count: Some(1),
    };
    let (_, sum) = slot
        .predict_comp_bracket_with_context(
            "Tawhoan Tower Shield",
            (2.44 * epd).ln(),
            &q_feats,
            epd,
            (CompBracketConfig::default(), Some(now_s)),
            q_ctx,
        )
        .expect("magic shield bracket");
    assert_eq!(
        sum.n_floor, 0,
        "Fix 9C: 1-mod Magic shield MUST NEVER classify 4-6-mod Rare shields as Floor: {sum:?}"
    );
    assert!(
        sum.bracket_div <= 0.55,
        "Fix 9C: 1-mod Magic shield bracket must NOT extrapolate above 0.55d Rare shields (got {:.4}d): {sum:?}",
        sum.bracket_div
    );

    // 2. Full Hybrid `predict_item_local` check on verbatim 1-mod Magic 2S Tower Shield
    let mut model = LocalFactorModel::default();
    model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
    model.slots.insert("Tower Shield".to_string(), slot);
    let ov = ModelOverridesFile::default();
    let pdb = Poe2Db::empty();
    let magic_shield = "\
Item Class: Shields
Rarity: Magic
Tawhoan Tower Shield of Bameth
--------
Armour: 600
--------
Sockets: S S
--------
Item Level: 81
--------
+25% to Chaos Resistance";
    let parsed = poe2_craft_solver::parse_poe2_item(magic_shield, &pdb).expect("parse shield");
    let pred = model.predict_item_local(&ov, "Tower Shield", "Tawhoan Tower Shield", magic_shield, &parsed, epd);
    let b = pred.comp_bracket.as_ref().expect("comp bracket present");
    assert_eq!(b.n_floor, 0, "Fix 9C Hybrid: n_floor must be 0: {b:?}");
    assert!(
        pred.price_div <= 0.55,
        "Fix 9C Hybrid: 1-mod Magic 2S Tower Shield must stay <= 0.55d (not 1.89d!), got {:.4}d (bracket={b:?})",
        pred.price_div
    );
}

/// Fix 9D: `Orb of Alchemy` `Mid` is NOT hardcoded `is_hit: true`, `effective_outcome_scale` guards
/// sub-1c normal bases with `root_ml.max(0.05)` + caps `NormalBase` Alchemy `Miss`, and dense
/// vendor-trash `Near` brackets anchor `Hybrid` cleanly.
#[test]
fn fix9d_alchemy_mid_not_hardcoded_hit_sub1c_scale_guarded_and_dense_trash_bracket_anchored() {
    // Part 1: `evaluate_alchemy_move` MUST NOT hardcode `is_hit: true` on `Mid`.
    let pdb = Poe2Db::load_from_str(
        r#"{
          "Ring": {
            "prefix": [
              {"family":"AddedCold","tags":["attack"],"tiers":[
                {"ilvl":1,"weight":500,"str":"Adds (1—2) to (3—4) Cold Damage to Attacks","name":"Frigid"},
                {"ilvl":60,"weight":200,"str":"Adds (18—22) to (32—40) Cold Damage to Attacks","name":"Glaciated"}
              ]},
              {"family":"MaxLife","tags":["life"],"tiers":[
                {"ilvl":1,"weight":500,"str":"+(10—19) to maximum Life","name":"Hale"},
                {"ilvl":55,"weight":200,"str":"+(70—79) to maximum Life","name":"Vigorous"}
              ]},
              {"family":"MaxMana","tags":["mana"],"tiers":[
                {"ilvl":1,"weight":500,"str":"+(10—19) to maximum Mana","name":"Beryl"},
                {"ilvl":55,"weight":200,"str":"+(90—109) to maximum Mana","name":"Cobalt"}
              ]}
            ],
            "suffix": [
              {"family":"FireRes","tags":["resistance"],"tiers":[
                {"ilvl":1,"weight":500,"str":"+(6—11)% to Fire Resistance","name":"of the Whelpling"},
                {"ilvl":65,"weight":200,"str":"+(36—40)% to Fire Resistance","name":"of the Magma"}
              ]},
              {"family":"ColdRes","tags":["resistance"],"tiers":[
                {"ilvl":1,"weight":500,"str":"+(6—11)% to Cold Resistance","name":"of the Inuit"},
                {"ilvl":65,"weight":200,"str":"+(36—40)% to Cold Resistance","name":"of the Yeti"}
              ]},
              {"family":"LightRes","tags":["resistance"],"tiers":[
                {"ilvl":1,"weight":500,"str":"+(6—11)% to Lightning Resistance","name":"of the Cloud"},
                {"ilvl":65,"weight":200,"str":"+(36—40)% to Lightning Resistance","name":"of the Tempest"}
              ]}
            ]
          }
        }"#,
    )
    .expect("load ring db");
    let ring_txt = "\
Item Class: Rings
Rarity: Normal
Topaz Ring
--------
Item Level: 80
--------
+25% to Lightning Resistance (implicit)";
    let parsed_ring = poe2_craft_solver::parse_poe2_item(ring_txt, &pdb).expect("parse ring");
    let mut ring_model = LocalFactorModel::default();
    let mut ring_slot = SlotFactorModel::default();
    ring_slot.mods.insert("Adds # to # Cold Damage to Attacks".into(), mk_curve(30.0, 1.8, 30));
    ring_slot.mods.insert("+# to maximum Life".into(), mk_curve(75.0, 0.9, 30));
    ring_slot.mods.insert("+# to maximum Mana".into(), mk_curve(100.0, 0.1, 30));
    ring_slot.mods.insert("+#% to Fire Resistance".into(), mk_curve(38.0, 1.4, 30));
    ring_slot.mods.insert("+#% to Cold Resistance".into(), mk_curve(38.0, 0.8, 30));
    ring_slot.mods.insert("+#% to Lightning Resistance".into(), mk_curve(38.0, 0.1, 30));
    ring_model.slots.insert("Ring".into(), ring_slot);
    let ov = ModelOverridesFile::default();
    let alch_ev = evaluate_alchemy_move(&parsed_ring, ring_txt, None, "Alchemy", &pdb, &ring_model, &ov, 0.0031)
        .expect("alchemy eval");
    let mid_out = alch_ev
        .outcomes
        .iter()
        .find(|o| o.label.starts_with("Mid"))
        .expect("Mid outcome present");
    assert!(
        !mid_out.is_hit,
        "Fix 9D Bug 1: Orb of Alchemy Mid outcome MUST NOT hardcode is_hit=true: {mid_out:?}"
    );

    // Part 2: `effective_outcome_scale` guards `root_ml.max(0.05)` so a 0.033d junk Rare on a
    // 0.0031d Topaz Ring stays scaled (does NOT snap to 1.0x!), AND Alchemy Miss caps at root_unified.
    let pricing = V3PriceVerdict {
        fair_div: 0.0031,
        fast_div: 0.0031,
        as_is_ml_div: 0.015,
        source: V3PriceSource::LocalModel,
        liquidity_note: Some("Normal base floor (Topaz Ring i80)".to_string()),
        ..Default::default()
    };
    let nms = compute_normal_base_magic_scale(&pricing);
    assert!((nms - (0.0031 / 0.015)).abs() < 1e-4, "nms={nms}");
    let rare_junk_txt = "Item Class: Rings\nRarity: Rare\nJunk Loop\nTopaz Ring\n--------\n+12 to maximum Life";
    let junk_scale = effective_outcome_scale(rare_junk_txt, 0.033, &pricing, 1.0, nms);
    assert!(
        (junk_scale - nms).abs() < 1e-4,
        "Fix 9D Bug 2: 0.033d junk Rare on 0.0031d NormalBase must keep full normal_magic_scale ({nms:.4}), NOT 1.0x (got {junk_scale:.4})"
    );
    let chase_scale = effective_outcome_scale(rare_junk_txt, 0.25, &pricing, 1.0, nms);
    assert!(
        (chase_scale - 1.0).abs() < 1e-6,
        "Fix 9D Bug 2: genuine 0.25d chase Rare must still keep 1.0x scale (got {chase_scale:.4})"
    );
    let alch_cand = CandidateMove {
        move_id: "magic_alchemy".into(),
        short_name: "Orb of Alchemy".into(),
        action_label: "Orb of Alchemy (Normal -> 4-mod Rare)".into(),
        badge: "ALCHEMY".into(),
        cost_div: 0.003,
        outcomes: vec![CandidateOutcome {
            label: "Miss (junk 4-mod)".into(),
            prob: 1.0,
            is_hit: false,
            synthesized_text: Some(rare_junk_txt.to_string()),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        }],
        ..Default::default()
    };
    let scored = evaluate_candidates_with_evaluator(&[alch_cand], &pricing, 0.0, |txts| vec![Some(0.033); txts.len()]);
    let mv = scored.iter().find(|m| m.move_id == "magic_alchemy").expect("alch move");
    assert!(
        mv.outcomes[0].value_div <= 0.0031 + 1e-6,
        "Fix 9D Bug 2: NormalBase Orb of Alchemy Miss must cap at <= root_unified (0.0031d), got {:.4}d",
        mv.outcomes[0].value_div
    );

    // Part 3: Dense vendor-trash `Near` bracket (`n_near >= 5`, `bracket_div <= 0.05d`) anchors
    // `Hybrid` close to `0.003d` while leaving mid/high-tier items (`>= 0.06d`) untouched!
    let epd = 250.0_f64;
    let trash_sum = CompBracketSummary {
        bracket_div: 0.003,
        n_near: 9,
        near_min_div: Some(0.002),
        near_max_div: Some(0.005),
        ..Default::default()
    };
    let w_trash = adaptive_comp_blend_weight(0.50, (0.078 * epd).ln(), (0.003 * epd).ln(), &trash_sum);
    assert!(
        w_trash >= 0.88,
        "Fix 9D Bug 3: dense vendor-trash Near(9) @ 0.003d vs 0.078d GBDT must boost comp weight >= 0.88, got {w_trash:.3}"
    );
    let mid_sum = CompBracketSummary {
        bracket_div: 2.0,
        n_near: 9,
        near_min_div: Some(1.8),
        near_max_div: Some(2.2),
        ..Default::default()
    };
    let w_mid = adaptive_comp_blend_weight(0.50, (10.0 * epd).ln(), (2.0 * epd).ln(), &mid_sum);
    assert!(
        (w_mid - 0.50).abs() < 1e-9,
        "Fix 9D Bug 3: mid/high-tier (>0.05d) blend weight must stay strictly unchanged at 0.50, got {w_mid:.3}"
    );
}

/// Fix 9E: A `2S` `Astrid's Creativity` item stays physically `Exceptional` and NEVER leaks into
/// a `0S` non-exceptional item's `NonExceptionalOnly` comp bracket.
#[test]
fn fix9e_astrids_2s_item_stays_exceptional_and_never_leaks_into_non_exceptional_bracket() {
    let pdb = Poe2Db::empty();
    let now_s = 1_800_000_000u64;
    let epd = 250.0_f64;

    let astrid_2s = "\
Item Class: Gloves
Rarity: Rare
Mirror Grip
Vaal Gloves
--------
Energy Shield: 260 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
Can have 1 additional Crafted Modifier (rune)
--------
95% increased Energy Shield
+35% to Fire Resistance";

    let plain_0s = "\
Item Class: Gloves
Rarity: Rare
Plain Grip
Vaal Gloves
--------
Energy Shield: 260 (augmented)
--------
Item Level: 82
--------
95% increased Energy Shield
+35% to Fire Resistance";

    let p_astrid = poe2_craft_solver::parse_poe2_item(astrid_2s, &pdb).expect("parse astrid 2S");
    let p_0s = poe2_craft_solver::parse_poe2_item(plain_0s, &pdb).expect("parse plain 0S");
    let f_astrid = extract_model_features(astrid_2s, &p_astrid);
    let f_0s = extract_model_features(plain_0s, &p_0s);

    assert!(
        f_astrid
            .iter()
            .any(|(k, v)| k == GBDT_EXC_SOCKETS_FEAT && (*v - 2.0).abs() < 1e-6),
        "Fix 9E: 2S Astrid's Gloves must preserve physical {GBDT_EXC_SOCKETS_FEAT}=2.0: {f_astrid:?}"
    );
    assert!(
        !f_astrid.iter().any(|(k, _)| k == "Rune Sockets: #"),
        "Fix 9E: 2S Astrid's Gloves still has only 1 effective augment socket (Rune Sockets: # omitted): {f_astrid:?}"
    );

    // Train a real slot model containing 20 0S/1S non-exceptional Gloves @ 0.50d and 10 2S Astrid's
    // Gloves @ 120d.
    let mut examples: Vec<SlotTrainingExample> = Vec::new();
    for i in 0..20u64 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (0.50 + (i as f64) * 0.01) * epd,
            features: f_0s.clone(),
            sample_weight: 1.0,
            timestamp_s: now_s - i * 60,
        });
    }
    for i in 0..10u64 {
        examples.push(SlotTrainingExample {
            base_type: "Vaal Gloves".into(),
            price_ex: (100.0 + (i as f64) * 5.0) * epd,
            features: f_astrid.clone(),
            sample_weight: 1.0,
            timestamp_s: now_s - i * 60,
        });
    }
    let mut model = LocalFactorModel::new("Conquerors of Wraeclast");
    let ov = ModelOverridesFile::default();
    let fitted = model.fit_slot_from_examples(&ov, "Gloves (INT)", &examples, now_s);
    assert!(fitted >= 1, "must fit curves for Gloves (INT)");

    let slot = model.slots.get("Gloves (INT)").expect("fitted slot");
    assert_eq!(slot.comp_prototypes.len(), 30);
    let exc_cnt = slot.exc_socket_effective_fresh_count(None, now_s);
    assert!(
        (exc_cnt - 10.0).abs() < 1e-6,
        "Fix 9E: all 10 2S Astrid's prototypes must count as Exceptional (expected 10.0, got {exc_cnt:.2})"
    );

    let pred_0s = model.predict_item_local(&ov, "Gloves (INT)", "Vaal Gloves", plain_0s, &p_0s, epd);
    let b_0s = pred_0s.comp_bracket.as_ref().expect("0S bracket");
    assert!(
        b_0s.bracket_div < 2.0,
        "Fix 9E: 0S non-exceptional Gloves MUST NOT pull 100d+ 2S Astrid's comps (bracket={:.4}d, {b_0s:?})",
        b_0s.bracket_div
    );

    let pred_astrid =
        model.predict_item_local(&ov, "Gloves (INT)", "Vaal Gloves", astrid_2s, &p_astrid, epd);
    let b_astrid = pred_astrid.comp_bracket.as_ref().expect("2S Astrid bracket");
    assert!(
        b_astrid.near_min_div.unwrap_or(0.0) >= 100.0 && b_astrid.bracket_div > 20.0,
        "Fix 9E: 2S Astrid's Gloves MUST isolate strictly to 100d+ Exceptional comps (bracket={:.4}d, {b_astrid:?})",
        b_astrid.bracket_div
    );
}

/// Fix 9F: When `>= 8` same-base `Sorcerous Tiara 2S` comps exist at `1.0d` alongside `Ancestral
/// Tiara 2S` comps at `20.0d`, `CompBracket` anchors to `Sorcerous Tiara` (`<= 2.0d`), not
/// `Ancestral Tiara`.
#[test]
fn fix9f_cross_base_penalty_anchors_to_abundant_same_base_comps() {
    let now_s = 1_800_000_000u64;
    let epd = 250.0_f64;

    let mut slot = SlotFactorModel::default();
    slot.comp_base_types = vec!["Sorcerous Tiara".into(), "Ancestral Tiara".into()];
    slot.comp_feature_vocab = vec![
        "Rune Sockets: #".into(),
        "Energy Shield: #".into(),
        "+#% to Fire Resistance".into(),
    ];

    // 10 same-base `Sorcerous Tiara 2S` comps at 1.0d (ES log_mult = 0.72, slightly offset from query 0.85)
    for i in 0..10u64 {
        let p_ex = (0.95 + (i as f64) * 0.02) * epd;
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: p_ex.ln() as f32,
            model_ln_ex: p_ex.ln() as f32,
            total_score: 1.82,
            sample_weight: 1.0,
            observed_epoch_s: now_s - i * 60,
            val_feats: vec![(0, 0.9), (1, 0.72), (2, 0.2)],
        });
    }
    // 12 cross-base `Ancestral Tiara 2S` comps at 20.0d with IDENTICAL query ES (0.85) & model_ln_ex!
    for i in 0..12u64 {
        let p_ex = (18.0 + (i as f64) * 0.5) * epd;
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 1,
            ln_clear_ex: p_ex.ln() as f32,
            model_ln_ex: (2.0 * epd).ln() as f32,
            total_score: 1.95,
            sample_weight: 1.0,
            observed_epoch_s: now_s - i * 60,
            val_feats: vec![(0, 0.9), (1, 0.85), (2, 0.2)],
        });
    }

    let q_feats = vec![
        ("Rune Sockets: #", 0.9),
        ("Energy Shield: #", 0.85),
        ("+#% to Fire Resistance", 0.2),
    ];
    let (_, sum) = slot
        .predict_comp_bracket_with_config(
            "Sorcerous Tiara",
            (1.1 * epd).ln(),
            &q_feats,
            epd,
            CompBracketConfig::default(),
            Some(now_s),
        )
        .expect("sorcerous tiara bracket");
    assert!(
        sum.bracket_div <= 2.0,
        "Fix 9F: with 10 same-base Sorcerous Tiara 2S comps @ 1.0d, CompBracket must anchor <= 2.0d (not Ancestral Tiara 20d!), got {:.4}d ({sum:?})",
        sum.bracket_div
    );
}
