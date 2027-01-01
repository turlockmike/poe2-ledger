//! Iteration 11 Empirical Red Critic regression suite:
//! - **Fix 11A**: Generalize sparse unpaid-extra-affix guard from `<= 2` to `<= 3`
//!   (`p_affix_count >= eff_q_affix + 2`) in `local_model/comp.rs`, `comp_policy.rs`, and
//!   `craft_advisor/moves/mdp_grounding.rs` so 3-mod synthesized targets never classify 5-6 mod
//!   finished comps as `Floor` or claim the p80 of 6-mod finished items.
//! - **Fix 11B**: EV-weighted outcome confidence in `craft_advisor::confidence` scores BOTH
//!   top-4 probability branches AND top-3 EV-driving (`prob * value_div`) branches, returning
//!   `min(prob_weighted_conf, ev_weighted_conf)` plus a dominance clamp (`<= top_ev_conf + 5`)
//!   when a single hit branch drives `>= 40%` of total EV.
//! - **Fix 11C**: Tight vendor-trash `Floor`+`Near` (`n_floor + n_near >= 4`, `<= 0.05d`) comp
//!   anchoring in `adaptive_comp_blend_weight`, plus `NormalBase` `Orb of Alchemy` `Mid`+`Miss`
//!   scaling/capping and exact no-arbitrage (`E[Alchemy(NormalBase)] <= base_price_div`) at both
//!   Depth-1 and Depth-2 miss recovery.

use poe2_craft_solver::{Poe2Db, SolverPrices, parse_poe2_item};
use poe2_merchant::craft_advisor::eval::{
    BellmanContext, collect_unique_outcome_texts, compute_policy_continuations,
    score_candidates_with_policy_and_cycles,
};
use poe2_merchant::craft_advisor::moves::{
    CandidateMove, CandidateOutcome, apply_unpaid_ceiling_bracket_guard,
    empirical_same_base_comp_ceiling_div,
};
use poe2_merchant::craft_advisor::{
    AdvisorMove, DEFAULT_MIN_CONFIDENCE, OutcomeDetail, estimate_rare_outcome_confidence,
};
use poe2_merchant::local_model::{
    CompBracketConfig, CompBracketSummary, CompPrototype, CompQueryContext, DEFAULT_BASE_TYPE_KEY,
    DecayedStat, LOCAL_MODEL_SCHEMA_VERSION, LocalFactorModel, ModFactorCurve, ModRollKnot,
    ModelOverridesFile, SlotFactorModel, adaptive_comp_blend_weight,
};
use poe2_merchant::v3_pricer::{V3PriceSource, V3PriceVerdict};
use std::collections::HashSet;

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

/// Fix 11A (Part 1): A 3-mod synthesized Rare query (`eff_q_affix == 3`, e.g. `Cultist Gauntlets`
/// `+2 Melee + Life + Horror`) matched against 5-6 mod finished comps (`p_affix_count >= 5`,
/// `17d..92d`) MUST have `n_floor == 0` and `n_unpaid_mod_ceiling > 0` (never classifying a 6-mod
/// `92d` comp as `Floor`!), while a real 5-mod query (`eff_q_affix == 5`) stays untouched.
#[test]
fn fix11a_three_mod_rare_query_marks_five_six_mod_comps_as_unpaid_ceiling_never_floor() {
    let epd = 250.0_f64;
    let mut slot = SlotFactorModel::default();
    slot.comp_base_types = vec!["Cultist Gauntlets".into()];
    slot.comp_feature_vocab = vec![
        "Rune Sockets: #".into(),
        "+# to Level of all Melee Skills".into(),
        "+# to maximum Life".into(),
        "#% increased Effect of Socketed Items".into(),
        "+#% to Fire Resistance".into(),
        "+#% to Cold Resistance".into(),
        "#% increased Attack Speed".into(),
    ];

    // 10 finished 6-mod gloves (`17d..92d`) whose model_ln_ex is slightly below the query's
    // extrapolated model_ln_ex so WITHOUT Fix 11A they were misclassified as `Floor` (`delta > 0.18`).
    let prices_div = [17.0, 22.0, 28.0, 32.0, 40.0, 48.0, 56.0, 68.0, 80.0, 92.0];
    for (i, &p_div) in prices_div.iter().enumerate() {
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: (p_div * epd).ln() as f32,
            model_ln_ex: (p_div * 0.65 * epd).ln() as f32,
            total_score: 2.5,
            sample_weight: 1.0,
            observed_epoch_s: 1_800_000_000 - (i as u64) * 60,
            // 1 header (0) + 6 explicit affixes (1..=6), each extra mod with small lift (< 0.65)
            val_feats: vec![
                (0, 0.8),
                (1, 0.9),
                (2, 0.4),
                (3, 0.6),
                (4, 0.18),
                (5, 0.18),
                (6, 0.20),
            ],
        });
    }

    let q_feats_3mod: Vec<(&str, f64)> = vec![
        ("Rune Sockets: #", 0.8),
        ("+# to Level of all Melee Skills", 0.9),
        ("+# to maximum Life", 0.4),
        ("#% increased Effect of Socketed Items", 0.6),
    ];
    let q_ctx_3mod = CompQueryContext {
        is_non_rare: false,
        is_exc_sockets: Some(true),
        explicit_affix_count: Some(3),
    };
    let q_model_ln = (120.0 * epd).ln();
    let (_, summary_3mod) = slot
        .predict_comp_bracket_with_context(
            "Cultist Gauntlets",
            q_model_ln,
            &q_feats_3mod,
            epd,
            (CompBracketConfig::default(), None),
            q_ctx_3mod,
        )
        .expect("comp bracket returned for 3-mod query");

    assert_eq!(
        summary_3mod.n_floor, 0,
        "Fix 11A: 3-mod query MUST have n_floor == 0 against 6-mod comps (never Floor 17-92d!), got {summary_3mod:?}"
    );
    assert!(
        summary_3mod.n_unpaid_mod_ceiling >= 4
            && summary_3mod.n_unpaid_mod_ceiling == summary_3mod.n_ceiling,
        "Fix 11A: every 6-mod comp in top_k must be flagged n_unpaid_mod_ceiling, got {summary_3mod:?}"
    );
    let expected_cap = summary_3mod.ceiling_min_div.expect("ceiling_min_div set") * 0.50;
    let (guarded_div, pure_ceil) =
        apply_unpaid_ceiling_bracket_guard(48.4, Some(&summary_3mod));
    assert!(
        pure_ceil && guarded_div <= expected_cap + 1e-4,
        "Fix 11A: unpaid-ceiling bracket guard must fire (pure_ceil=true, <= {expected_cap:.2}d), got pure_ceil={pure_ceil} div={guarded_div:.4}d"
    );

    // Control: a genuine 5-mod Rare (`eff_q_affix == 5`) matched against the same 6-mod comps
    // must remain untouched (zero false unpaid-ceiling flags, Floor comps still work for CV).
    let q_ctx_5mod = CompQueryContext {
        is_non_rare: false,
        is_exc_sockets: Some(true),
        explicit_affix_count: Some(5),
    };
    let (_, summary_5mod) = slot
        .predict_comp_bracket_with_context(
            "Cultist Gauntlets",
            q_model_ln,
            &q_feats_3mod,
            epd,
            (CompBracketConfig::default(), None),
            q_ctx_5mod,
        )
        .expect("comp bracket returned for 5-mod query");
    assert_eq!(
        summary_5mod.n_unpaid_mod_ceiling, 0,
        "Fix 11A control: 5-mod real item must NOT trigger sparse unpaid-affix guard, got {summary_5mod:?}"
    );
    assert!(
        summary_5mod.n_floor > 0,
        "Fix 11A control: 5-mod real item must still classify weaker comps as Floor, got {summary_5mod:?}"
    );
}

/// Fix 11A (Part 2): In `empirical_same_base_comp_ceiling_div`, a 3-mod `Cultist Gauntlets`
/// target matched against 6-mod `28d..92d` finished comps (even with low per-mod lift < 0.65)
/// MUST exclude those 6-mod comps from `unconfounded_prices` and apply a conservative p25 ceiling
/// rather than claiming the p80 (`~74d` / `48.4d`) of 6-mod finished items.
#[test]
fn fix11a_same_base_comp_ceiling_caps_three_mod_target_conservatively_against_six_mod_comps() {
    let epd = 250.0_f64;
    let mut slot = SlotFactorModel::default();
    slot.comp_base_types = vec!["Cultist Gauntlets".into()];
    slot.comp_feature_vocab = vec![
        "Rune Sockets: #".into(),
        "+# to Level of all Melee Skills".into(),
        "+# to maximum Life".into(),
        "#% increased Effect of Socketed Items".into(),
        "+#% to Fire Resistance".into(),
        "+#% to Cold Resistance".into(),
        "+# to Dexterity".into(),
    ];
    let finished_prices = [28.0, 30.0, 34.0, 42.0, 50.0, 62.0, 74.0, 92.0];
    for (i, &p_div) in finished_prices.iter().enumerate() {
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: (p_div * epd).ln() as f32,
            model_ln_ex: (p_div * epd).ln() as f32,
            total_score: 2.2,
            sample_weight: 1.0,
            observed_epoch_s: 1_800_000_000 - (i as u64) * 60,
            // 6 explicit affixes (1..=6), total extra lift = 0.15 + 0.15 + 0.15 = 0.45 < 0.65!
            val_feats: vec![
                (0, 0.8),
                (1, 0.9),
                (2, 0.4),
                (3, 0.6),
                (4, 0.15),
                (5, 0.15),
                (6, 0.15),
            ],
        });
    }

    let targets_3mod: HashSet<String> = [
        "+# to level of all melee skills".to_string(),
        "+# to maximum life".to_string(),
        "#% increased effect of socketed items".to_string(),
    ]
    .into_iter()
    .collect();

    let cap_div = empirical_same_base_comp_ceiling_div(
        &slot,
        "Cultist Gauntlets",
        true,
        Some(&targets_3mod),
        epd,
    )
    .expect("same-base ceiling returned");
    assert!(
        cap_div <= 35.0,
        "Fix 11A: 3-mod Cultist Gauntlets vs 6-mod 28-92d comps MUST cap conservatively at p25 (<= 35d, NEVER p80 74d / 48.4d!), got {cap_div:.4}d"
    );

    // Also verify when 6-mod finished prototypes carry ONLY 3 high-lift val_feats (`|lm| >= 0.05`)
    // plus the true recorded `GBDT_AFFIX_COUNT_FEAT = 6.0` marker (matching real seeded models
    // where 3 extra mods have `|lm| < 0.05`!).
    let mut slot_recorded = SlotFactorModel::default();
    slot_recorded.comp_base_types = vec!["Cultist Gauntlets".into()];
    slot_recorded.comp_feature_vocab = vec![
        "Rune Sockets: #".into(),
        "+# to Level of all Melee Skills".into(),
        "+# to maximum Life".into(),
        "#% increased Effect of Socketed Items".into(),
        poe2_merchant::gbdt::GBDT_AFFIX_COUNT_FEAT.into(),
    ];
    for (i, &p_div) in finished_prices.iter().enumerate() {
        slot_recorded.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: (p_div * epd).ln() as f32,
            model_ln_ex: (p_div * 0.65 * epd).ln() as f32,
            total_score: 1.9,
            sample_weight: 1.0,
            observed_epoch_s: 1_800_000_000 - (i as u64) * 60,
            // Only 3 high-lift affixes in val_feats, but true item has 6 affixes (`fid 4 = 6.0`)!
            val_feats: vec![(0, 0.8), (1, 0.9), (2, 0.4), (3, 0.6), (4, 6.0)],
        });
    }
    let cap_recorded = empirical_same_base_comp_ceiling_div(
        &slot_recorded,
        "Cultist Gauntlets",
        true,
        Some(&targets_3mod),
        epd,
    )
    .expect("same-base ceiling with recorded affix_count");
    assert!(
        cap_recorded <= 35.0,
        "Fix 11A (recorded affix_count): 3-mod target vs 6-mod comps with 3 low-lift hidden mods MUST cap at p25 (<= 35d), got {cap_recorded:.4}d"
    );
    let q_feats_3mod: Vec<(&str, f64)> = vec![
        ("Rune Sockets: #", 0.8),
        ("+# to Level of all Melee Skills", 0.9),
        ("+# to maximum Life", 0.4),
        ("#% increased Effect of Socketed Items", 0.6),
    ];
    let q_ctx_3mod = CompQueryContext {
        is_non_rare: false,
        is_exc_sockets: Some(true),
        explicit_affix_count: Some(3),
    };
    let (_, sum_recorded) = slot_recorded
        .predict_comp_bracket_with_context(
            "Cultist Gauntlets",
            (120.0 * epd).ln(),
            &q_feats_3mod,
            epd,
            (CompBracketConfig::default(), None),
            q_ctx_3mod,
        )
        .expect("comp bracket with recorded affix_count");
    assert_eq!(
        sum_recorded.n_floor, 0,
        "Fix 11A (recorded affix_count): 3-mod query MUST have n_floor == 0 against 6-mod comps with 3 low-lift hidden mods, got {sum_recorded:?}"
    );
    assert!(
        sum_recorded.n_unpaid_mod_ceiling >= 4,
        "Fix 11A (recorded affix_count): 6-mod comps must be flagged n_unpaid_mod_ceiling, got {sum_recorded:?}"
    );
}

/// Fix 11B: `estimate_rare_outcome_confidence` MUST weight by EV (`prob * value_div`) as well as
/// probability and clamp when a single hit branch drives `>= 40%` of EV, so 4 high-prob trash
/// misses (`95%` total, `0.01d`, high conf) can NEVER launder a low-prob (`5%`) high-EV (`10.0d`,
/// `98%` of EV, low conf) hit above `50%`!
#[test]
fn fix11b_ev_weighted_confidence_prevents_trash_misses_from_laundering_low_conf_hit() {
    let pdb = Poe2Db::load_from_str(
        r#"{
          "Bow": {
            "prefix": [
              {"family":"LocalPhysicalDamagePercent","tags":["attack","physical"],"tiers":[
                {"ilvl":75,"weight":50,"str":"(155—169)% increased Physical Damage","name":"Merciless"}
              ]},
              {"family":"Accuracy","tags":["attack"],"tiers":[
                {"ilvl":1,"weight":1000,"str":"+(20—30) to Accuracy Rating","name":"Bronze"},
                {"ilvl":20,"weight":1000,"str":"+(50—70) to Accuracy Rating","name":"Iron"}
              ]},
              {"family":"ManaOnKill","tags":["mana"],"tiers":[
                {"ilvl":1,"weight":1000,"str":"Gain (2—4) Mana per Enemy Killed","name":"of Consumption"}
              ]}
            ],
            "suffix": [
              {"family":"Dexterity","tags":["attribute"],"tiers":[
                {"ilvl":1,"weight":1000,"str":"+(10—14) to Dexterity","name":"of the Mongoose"}
              ]},
              {"family":"LightRadius","tags":["light"],"tiers":[
                {"ilvl":1,"weight":1000,"str":"(5—10)% increased Light Radius","name":"of Shining"}
              ]}
            ]
          }
        }"#,
    )
    .expect("load bow db");

    let epd = 250.0_f64;
    let mut slot = SlotFactorModel::default();
    slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.to_string(),
        DecayedStat { value: 2.5, weight: 80.0, samples: 120, last_seen_epoch_s: 0 },
    );
    slot.base_ex_by_type.insert(
        "Obliterator Bow".to_string(),
        DecayedStat { value: 2.5, weight: 60.0, samples: 100, last_seen_epoch_s: 0 },
    );
    // High support for common trash miss mods -> high confidence (~70-85%),
    // while `% increased Physical Damage` is unseen/sparse -> low confidence (< 45%)!
    slot.mods.insert("+# to Accuracy Rating".into(), mk_curve(25.0, -0.2, 80));
    slot.mods.insert("+# to Dexterity".into(), mk_curve(12.0, -0.2, 80));
    slot.mods.insert("#% increased Light Radius".into(), mk_curve(8.0, -0.3, 80));
    slot.mods.insert("Gain # Mana per Enemy Killed".into(), mk_curve(3.0, -0.2, 80));
    slot.mods.insert("Weapon DPS: #".into(), mk_curve(120.0, 0.0, 80));
    slot.rolling_abs_log_err = 0.25;
    slot.eval_count = 50;

    let mut model = LocalFactorModel::default();
    model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
    model.slots.insert("Bow".into(), slot);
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
    let miss_1 = "\
Item Class: Bows
Rarity: Rare
Junk Bow A
Obliterator Bow
--------
Physical Damage: 50-90
Attacks per Second: 1.25
--------
Item Level: 81
--------
+25 to Accuracy Rating";
    let miss_2 = "\
Item Class: Bows
Rarity: Rare
Junk Bow B
Obliterator Bow
--------
Physical Damage: 50-90
Attacks per Second: 1.25
--------
Item Level: 81
--------
+12 to Dexterity";
    let miss_3 = "\
Item Class: Bows
Rarity: Rare
Junk Bow C
Obliterator Bow
--------
Physical Damage: 50-90
Attacks per Second: 1.25
--------
Item Level: 81
--------
8% increased Light Radius";
    let miss_4 = "\
Item Class: Bows
Rarity: Rare
Junk Bow D
Obliterator Bow
--------
Physical Damage: 50-90
Attacks per Second: 1.25
--------
Item Level: 81
--------
Gain 3 Mana per Enemy Killed";
    // High-EV low-prob hit with unseen mods -> low confidence!
    let hit_phys = "\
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
+4 to Level of all Projectile Skills
Adds 35 to 60 Physical Damage";

    let p_miss = parse_poe2_item(miss_1, &pdb).expect("parse miss");
    let p_hit = parse_poe2_item(hit_phys, &pdb).expect("parse hit");
    let miss_conf = model
        .predict_item_local_fast(&ov, &p_miss.slot_key, &p_miss.base_type, miss_1, &p_miss, epd)
        .confidence;
    let hit_conf = model
        .predict_item_local_fast(&ov, &p_hit.slot_key, &p_hit.base_type, hit_phys, &p_hit, epd)
        .confidence;
    assert!(
        miss_conf >= 55 && hit_conf < DEFAULT_MIN_CONFIDENCE as u32,
        "Test precondition: trash miss conf ({miss_conf}%) must be >= 55% and chase hit conf ({hit_conf}%) must be < 50%"
    );

    let parsed_norm = parse_poe2_item(normal_bow, &pdb).expect("parse normal bow");
    let verdict = AdvisorMove {
        move_id: "magic_transmute".into(),
        short_name: "Perf. Transmute".into(),
        action_label: "Perfect Orb of Transmutation".into(),
        badge: "MAGIC".into(),
        ev_div: 0.5095,
        net_div: 0.50,
        hit_prob: 0.05,
        outcomes: vec![
            OutcomeDetail {
                label: "Miss Accuracy".into(),
                prob: 0.2375,
                value_div: 0.01,
                is_hit: false,
                synthesized_text: Some(miss_1.into()),
                continuation_confidence: None,
            },
            OutcomeDetail {
                label: "Miss Dex".into(),
                prob: 0.2375,
                value_div: 0.01,
                is_hit: false,
                synthesized_text: Some(miss_2.into()),
                continuation_confidence: None,
            },
            OutcomeDetail {
                label: "Miss Light".into(),
                prob: 0.2375,
                value_div: 0.01,
                is_hit: false,
                synthesized_text: Some(miss_3.into()),
                continuation_confidence: None,
            },
            OutcomeDetail {
                label: "Miss Mana".into(),
                prob: 0.2375,
                value_div: 0.01,
                is_hit: false,
                synthesized_text: Some(miss_4.into()),
                continuation_confidence: None,
            },
            OutcomeDetail {
                label: "Hit 162% Phys".into(),
                prob: 0.05,
                value_div: 10.0,
                is_hit: true,
                synthesized_text: Some(hit_phys.into()),
                continuation_confidence: None,
            },
        ],
        ..Default::default()
    };

    let conf = estimate_rare_outcome_confidence(&parsed_norm, &verdict, &pdb, &model, &ov, epd);
    assert!(
        conf < DEFAULT_MIN_CONFIDENCE && u32::from(conf) <= hit_conf + 5,
        "Fix 11B: EV-weighted confidence MUST reflect the 98%-EV hit ({hit_conf}%), NOT launder to trash misses ({miss_conf}%), got {conf}%"
    );
}

/// Fix 11C (Part 1): When 4 trash comps (`0.003d..0.005d`) land in `Floor` (`n_floor = 4,
/// n_near = 0`), `adaptive_comp_blend_weight` MUST still anchor Hybrid tightly to the trash
/// comp bracket while leaving mid/high-tier (`bracket_div > 0.05`) items untouched.
#[test]
fn fix11c_adaptive_comp_blend_anchors_floor_vendor_trash_rings() {
    let epd = 250.0_f64;
    let ring_floor_trash = CompBracketSummary {
        bracket_div: 0.004,
        n_floor: 4,
        n_near: 0,
        n_ceiling: 0,
        n_unpaid_mod_ceiling: 0,
        floor_min_div: Some(0.003),
        floor_max_div: Some(0.005),
        ..Default::default()
    };
    let w_trash = adaptive_comp_blend_weight(
        0.50,
        (0.065 * epd).ln(),
        (0.004 * epd).ln(),
        &ring_floor_trash,
    );
    assert!(
        w_trash >= 0.78,
        "Fix 11C: 4x 0.003-0.005d Floor trash ring comps must strongly boost comp blend weight (>= 0.78), got {w_trash:.4}"
    );
    let blended_div = ((1.0 - w_trash) * (0.065 * epd).ln() + w_trash * (0.004 * epd).ln()).exp() / epd;
    assert!(
        blended_div <= 0.01,
        "Fix 11C: anchored trash ring must drop from 0.065d to <= 0.01d, got {blended_div:.4}d"
    );

    // Control: mid-tier Floor bracket (`bracket_div = 0.50d > 0.05d`) stays untouched (`base_w`).
    let mid_floor = CompBracketSummary {
        bracket_div: 0.50,
        n_floor: 6,
        n_near: 0,
        n_ceiling: 0,
        floor_min_div: Some(0.40),
        floor_max_div: Some(0.55),
        ..Default::default()
    };
    let w_mid = adaptive_comp_blend_weight(0.50, (2.0 * epd).ln(), (0.50 * epd).ln(), &mid_floor);
    assert!(
        (w_mid - 0.50).abs() < 1e-9,
        "Fix 11C control: mid-tier items (> 0.05d) must keep exact base_w 0.50, got {w_mid:.4}"
    );
}

/// Fix 11C (Part 2): `Topaz Ring i81` (`0.003d`), `Utility Wraps i81 2S` (`0.22d`), and
/// `Grim Gloves i81 2S` (`0.42d`) NEVER yield `ev_div > base_price_div` (`net_div > 0.0`) from
/// `Orb of Alchemy` — neither as a Depth-1 move nor as a Depth-2 miss backstop on a bricked
/// unfractured Magic child!
#[test]
fn fix11c_normal_base_alchemy_never_exceeds_base_price_at_depth1_or_depth2_backstop() {
    let pdb = Poe2Db::load_from_str(
        r#"{
          "Ring": {
            "prefix": [
              {"family":"Accuracy","tags":["attack"],"tiers":[
                {"ilvl":1,"weight":1000,"str":"+(20—30) to Accuracy Rating","name":"Bronze"}
              ]},
              {"family":"MaxLife","tags":["life"],"tiers":[
                {"ilvl":45,"weight":500,"str":"+(60—79) to maximum Life","name":"Vigorous"}
              ]}
            ],
            "suffix": [
              {"family":"LightRadius","tags":["light"],"tiers":[
                {"ilvl":1,"weight":1000,"str":"(5—10)% increased Light Radius","name":"of Shining"}
              ]},
              {"family":"FireRes","tags":["resistance"],"tiers":[
                {"ilvl":40,"weight":500,"str":"+(25—30)% to Fire Resistance","name":"of the Drake"}
              ]}
            ]
          },
          "Gloves (STR/DEX)": {
            "prefix": [
              {"family":"Accuracy","tags":["attack"],"tiers":[
                {"ilvl":1,"weight":1000,"str":"+(20—30) to Accuracy Rating","name":"Bronze"}
              ]},
              {"family":"MaxLife","tags":["life"],"tiers":[
                {"ilvl":45,"weight":500,"str":"+(60—79) to maximum Life","name":"Vigorous"}
              ]}
            ],
            "suffix": [
              {"family":"LightRadius","tags":["light"],"tiers":[
                {"ilvl":1,"weight":1000,"str":"(5—10)% increased Light Radius","name":"of Shining"}
              ]},
              {"family":"FireRes","tags":["resistance"],"tiers":[
                {"ilvl":40,"weight":500,"str":"+(25—30)% to Fire Resistance","name":"of the Drake"}
              ]}
            ]
          }
        }"#,
    )
    .expect("load test db");

    let cases = [
        ("Topaz Ring", "Rings", "", 0.003_f64, 0.065_f64),
        ("Utility Wraps", "Gloves", "Sockets: S S\n--------\n", 0.22_f64, 0.31_f64),
        ("Grim Gloves", "Gloves", "Sockets: S S\n--------\n", 0.42_f64, 0.432_f64),
    ];

    for (base_name, item_class, sock_line, base_div, inflated_mid_div) in cases {
        let normal_txt = format!(
            "Item Class: {item_class}\nRarity: Normal\n{base_name}\n--------\n{sock_line}Item Level: 81"
        );
        let magic_brick_txt = format!(
            "Item Class: {item_class}\nRarity: Magic\nBronze {base_name}\n--------\n{sock_line}Item Level: 81\n--------\n+25 to Accuracy Rating"
        );
        let rare_hit_txt = format!(
            "Item Class: {item_class}\nRarity: Rare\nMiracle {base_name}\n{base_name}\n--------\n{sock_line}Item Level: 81\n--------\n+75 to maximum Life\n+29% to Fire Resistance\n+25 to Accuracy Rating\n8% increased Light Radius"
        );
        let rare_mid_txt = format!(
            "Item Class: {item_class}\nRarity: Rare\nOrdinary {base_name}\n{base_name}\n--------\n{sock_line}Item Level: 81\n--------\n+65 to maximum Life\n+26% to Fire Resistance\n+22 to Accuracy Rating\n7% increased Light Radius"
        );
        let rare_miss_txt = format!(
            "Item Class: {item_class}\nRarity: Rare\nTrash {base_name}\n{base_name}\n--------\n{sock_line}Item Level: 81\n--------\n+21 to Accuracy Rating\n6% increased Light Radius"
        );

        let pricing = V3PriceVerdict {
            fair_div: base_div,
            fast_div: base_div,
            as_is_ml_div: inflated_mid_div,
            source: V3PriceSource::LocalModel,
            liquidity_note: Some(format!("Normal base floor ({base_name} i81)")),
            ..Default::default()
        };
        let stop_mv = CandidateMove {
            move_id: "stop".into(),
            short_name: "Sell As-Is".into(),
            action_label: "STOP & Sell As-Is".into(),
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
        let alch_mv = CandidateMove {
            move_id: "magic_alchemy".into(),
            short_name: "Orb of Alchemy".into(),
            action_label: "Orb of Alchemy (Normal -> 4-mod Rare)".into(),
            badge: "ALCHEMY".into(),
            cost_div: 0.003,
            is_zero_risk: false,
            outcomes: vec![
                CandidateOutcome {
                    label: "Hit +75 Life + 29% Fire Res".into(),
                    prob: 0.04,
                    is_hit: true,
                    synthesized_text: Some(rare_hit_txt.clone()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                },
                CandidateOutcome {
                    label: "Mid ordinary 4-mod Rare".into(),
                    prob: 0.72,
                    is_hit: false,
                    synthesized_text: Some(rare_mid_txt.clone()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                },
                CandidateOutcome {
                    label: "Miss junk 4-mod Rare".into(),
                    prob: 0.24,
                    is_hit: false,
                    synthesized_text: Some(rare_miss_txt.clone()),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: None,
                },
            ],
            ..Default::default()
        };
        let trans_miss_mv = CandidateMove {
            move_id: "magic_transmute_greater".into(),
            short_name: "Gr. Transmute".into(),
            action_label: "Greater Orb of Transmutation".into(),
            badge: "MAGIC".into(),
            cost_div: 0.002,
            is_zero_risk: false,
            outcomes: vec![CandidateOutcome {
                label: "Miss +25 to Accuracy Rating".into(),
                prob: 1.0,
                is_hit: false,
                synthesized_text: Some(magic_brick_txt.clone()),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }],
            ..Default::default()
        };

        let cands = vec![stop_mv, alch_mv, trans_miss_mv];
        let col = collect_unique_outcome_texts(&cands, 32);
        let batch_prices: Vec<Option<f64>> = col
            .unique_texts
            .iter()
            .map(|t| {
                if t.contains("Miracle ") {
                    Some((base_div * 10.0).max(0.50))
                } else if t.contains("Ordinary ") {
                    Some(inflated_mid_div)
                } else {
                    Some(base_div)
                }
            })
            .collect();

        // Depth-2 Bellman continuations: bricked Magic child has `magic_alchemy` in `m2_cands`,
        // whose raw ML returns `inflated_mid_div > base_div` on all Rare outcomes.
        let prices = SolverPrices::test_fixture();
        let empty_model = LocalFactorModel::default();
        let empty_ov = ModelOverridesFile::default();
        let bellman = BellmanContext {
            root_item_text: &normal_txt,
            pdb: &pdb,
            prices: &prices,
            local_model: &empty_model,
            overrides: &empty_ov,
            depth: 2,
        };
        let policy_cont = compute_policy_continuations(
            &cands,
            &pricing,
            0.05,
            &col,
            &batch_prices,
            &bellman,
            |texts| {
                texts
                    .iter()
                    .map(|t| {
                        if t.contains("Rarity: Rare") {
                            Some(inflated_mid_div)
                        } else {
                            Some(base_div)
                        }
                    })
                    .collect()
            },
        );
        let (ranked, _) = score_candidates_with_policy_and_cycles(
            &cands,
            &pricing,
            0.05,
            &col,
            &batch_prices,
            &policy_cont,
            true,
        );

        let alch = ranked
            .iter()
            .find(|m| m.move_id == "magic_alchemy")
            .expect("magic_alchemy ranked");
        assert!(
            alch.ev_div <= base_div + 1e-6 && alch.net_div <= 1e-6,
            "Fix 11C Depth-1 ({base_name}): Orb of Alchemy MUST NOT exceed base price ({base_div:.4}d), got ev={:.4}d net={:.4}d",
            alch.ev_div,
            alch.net_div
        );

        let trans = ranked
            .iter()
            .find(|m| m.move_id == "magic_transmute_greater")
            .expect("magic_transmute_greater ranked");
        assert!(
            trans.ev_div <= base_div + 1e-6 && trans.net_div <= 1e-6,
            "Fix 11C Depth-2 ({base_name}): Transmute Miss MUST NOT get a > base_price ({base_div:.4}d) Alchemy recovery backstop, got ev={:.4}d net={:.4}d (outcomes={:?})",
            trans.ev_div,
            trans.net_div,
            trans.outcomes
        );
    }
}
