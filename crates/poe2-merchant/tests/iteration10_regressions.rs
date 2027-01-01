//! Iteration 10 Empirical Red Critic regression suite:
//! - **Fix 10A**: Sub-top base empirical same-base comp grounding (`< 5` same-base comps skips
//!   speculative high-cost MDP crafts) + majority-unpaid-affix comp-bracket guard
//!   (`n_floor == 0 && n_unpaid_mod_ceiling * 2 >= total_comps` -> `pure_ceiling_only = true`,
//!   capped at `0.50 * ceiling_min_div`).
//! - **Fix 10B**: `Orb of Alchemy` `Mid` outcome uses a conservative lower-median (`>= 60%`
//!   cumulative probability from top of `Mid`) representative rather than a chase outlier at the
//!   top of `Mid`.
//! - **Fix 10C**: Non-Rare (`Normal`/`Magic`) zero-double-counting GBDT guard
//!   (`<= max(Magic 0-mod, Rare(ac = rare_ref))`) + `CompBracket` `forbid_upward_floor` for all
//!   non-Rare queries + `4d` full-freshness window for `+1S` Exceptional confidence gating.

use poe2_craft_solver::{Poe2Db, SolverPrices};
use poe2_merchant::craft_advisor::moves::{
    MoveGenMode, apply_unpaid_ceiling_bracket_guard, generate_candidate_moves_with_mode_and_bases,
    ground_sub_top_base_target_div,
};
use poe2_merchant::craft_advisor::pool_eval::evaluate_alchemy_move;
use poe2_merchant::gbdt::{
    GBDT_AFFIX_COUNT_FEAT, GBDT_RARITY_RARE_FEAT, GbdtNode, GbdtTree, SlotGbdtModel,
};
use poe2_merchant::local_model::{
    CompBracketConfig, CompBracketSummary, CompPrototype, CompQueryContext, DEFAULT_BASE_TYPE_KEY,
    DecayedStat, LOCAL_MODEL_SCHEMA_VERSION, LearnedCraftArchetype, LocalFactorModel,
    ModFactorCurve, ModRollKnot, ModelOverridesFile, SlotFactorModel, exc_proto_fresh_weight,
};
use poe2_merchant::normal_bases::NormalBasePriceTable;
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

/// Fix 10A (Part 1): A sub-top base (`is_sub_top_base = true`) with `< 5` same-base comps in its
/// socket tier NEVER emits a speculative high-cost (`> 10x` base floor & `> 5d`) MDP craft.
#[test]
fn fix10a_sub_top_base_without_empirical_comps_never_emits_speculative_mdp_craft() {
    let epd = 250.0_f64;
    let mut slot = SlotFactorModel::default();
    slot.comp_base_types = vec!["Blacksteel Gauntlets".into(), "Commander Gauntlets".into()];
    slot.comp_feature_vocab = vec![
        "Rune Sockets: #".into(),
        "+# to Level of all Melee Skills".into(),
        "+# to maximum Life".into(),
    ];
    // 20 comps on top-tier Vaal Gloves 2S @ 48d, only 2 comps on sub-top Cultist Gauntlets 2S!
    for i in 0..20u64 {
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: ((45.0 + i as f64) * epd).ln() as f32,
            model_ln_ex: (45.0 * epd).ln() as f32,
            total_score: 2.5,
            sample_weight: 1.0,
            observed_epoch_s: 1_800_000_000 - i * 60,
            val_feats: vec![(0, 1.0), (1, 1.0), (2, 0.5)],
        });
    }
    for i in 0..2u64 {
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 1,
            ln_clear_ex: (40.0 * epd).ln() as f32,
            model_ln_ex: (40.0 * epd).ln() as f32,
            total_score: 2.5,
            sample_weight: 1.0,
            observed_epoch_s: 1_800_000_000 - i * 60,
            val_feats: vec![(0, 1.0), (1, 1.0), (2, 0.5)],
        });
    }

    let targets: HashSet<String> = [
        "+# to level of all melee skills".to_string(),
        "+# to maximum life".to_string(),
    ]
    .into_iter()
    .collect();

    // Sub-top base with only 2 same-base comps (`< 5`): `48.4d` vs `0.22d` base MUST be rejected (`None`).
    let rejected = ground_sub_top_base_target_div(
        &slot,
        "Commander Gauntlets",
        true,
        &targets,
        epd,
        (true, 48.4, 0.22),
    );
    assert!(
        rejected.is_none(),
        "Fix 10A: sub-top base with < 5 same-base comps MUST reject speculative 48.4d MDP target, got {rejected:?}"
    );

    // Top-tier base with 20 same-base comps remains grounded (`Some(...)`).
    let accepted_top = ground_sub_top_base_target_div(
        &slot,
        "Blacksteel Gauntlets",
        true,
        &targets,
        epd,
        (false, 48.4, 5.0),
    );
    assert!(
        accepted_top.is_some_and(|v| (40.0..=65.0).contains(&v)),
        "Fix 10A: top-tier base with 20 same-base comps must stay grounded, got {accepted_top:?}"
    );

    // End-to-end move generator check on a real sub-top `Commander Gauntlets i81 2S` (`0.22d`,
    // `base_tier_ratio = 179/197 = 0.909 < 0.95`): must NOT emit any `mdp_` move when `< 5`
    // same-base comps exist.
    let pdb = Poe2Db::load_from_str(
        r#"{
          "Gloves (STR/DEX)": {
            "prefix": [
              {"family":"MaxLife","tags":["life"],"tiers":[
                {"ilvl":1,"weight":1000,"str":"+(10—19) to maximum Life","name":"Hale"},
                {"ilvl":55,"weight":400,"str":"+(90—109) to maximum Life","name":"Athlete's"}
              ]}
            ],
            "suffix": [
              {"family":"MeleeSkills","tags":["attack"],"tiers":[
                {"ilvl":45,"weight":400,"str":"+(1—1) to Level of all Melee Skills","name":"of Combat"},
                {"ilvl":75,"weight":200,"str":"+(2—2) to Level of all Melee Skills","name":"of Mastery"}
              ]},
              {"family":"FireRes","tags":["resistance"],"tiers":[
                {"ilvl":1,"weight":1000,"str":"+(10—15)% to Fire Resistance","name":"of the Whelpling"}
              ]}
            ]
          }
        }"#,
    )
    .expect("load gloves db");

    slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.to_string(),
        DecayedStat { value: 48.0 * epd, weight: 40.0, samples: 80, last_seen_epoch_s: 0 },
    );
    slot.mods.insert("+# to maximum Life".into(), mk_curve(100.0, 0.4, 40));
    slot.mods.insert("+# to Level of all Melee Skills".into(), mk_curve(2.0, 1.0, 40));
    slot.mods.insert("Rune Sockets: #".into(), mk_curve(2.0, 0.8, 40));
    slot.archetypes.push(LearnedCraftArchetype {
        target_families: vec![
            ("prefix".into(), "MaxLife".into(), 1),
            ("suffix".into(), "MeleeSkills".into(), 1),
        ],
        market_price_div: 48.4,
        base_cost_div: 0.22,
        support: 30,
        min_sockets: 2,
    });
    let mut model = LocalFactorModel::default();
    model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
    model.slots.insert("Gloves (STR/DEX)".into(), slot);
    let ov = ModelOverridesFile::default();
    let nb = NormalBasePriceTable::default();
    let prices = SolverPrices::test_fixture();

    let commander_txt = "\
Item Class: Gloves
Rarity: Normal
Commander Gauntlets
--------
Armour: 94
Evasion Rating: 85
--------
Sockets: S S
--------
Item Level: 81";
    let parsed = poe2_craft_solver::parse_poe2_item(commander_txt, &pdb).expect("parse commander");
    let pricing = V3PriceVerdict {
        fair_div: 0.22,
        fast_div: 0.20,
        as_is_ml_div: 0.22,
        source: V3PriceSource::LocalModel,
        liquidity_note: Some("Normal base floor (Commander Gauntlets i81 2S)".into()),
        ..Default::default()
    };
    let (moves, _) = generate_candidate_moves_with_mode_and_bases(
        &parsed,
        commander_txt,
        &pdb,
        &prices,
        &pricing,
        &model,
        &ov,
        &nb,
        MoveGenMode::Full,
    );
    assert!(
        !moves.iter().any(|m| m.move_id.starts_with("mdp_")),
        "Fix 10A: unproven sub-top Commander Gauntlets 2S (< 5 comps) must NOT emit a speculative MDP move: {:?}",
        moves.iter().map(|m| &m.move_id).collect::<Vec<_>>()
    );
}

/// Fix 10A (Part 2): A bare 3-mod MDP target whose comp bracket has `n_floor == 0, n_near == 1,
/// n_ceiling == 11, n_unpaid_mod_ceiling == 10` (majority `>= 50%` unpaid extra affixes) MUST be
/// flagged `pure_ceiling_only = true` and capped at `0.50 * ceiling_min_div`.
#[test]
fn fix10a_majority_unpaid_ceiling_bracket_marks_pure_ceiling_and_caps_target() {
    let cb_majority = CompBracketSummary {
        bracket_div: 48.4,
        n_floor: 0,
        n_near: 1,
        n_ceiling: 11,
        n_unpaid_mod_ceiling: 10,
        ceiling_min_div: Some(30.0),
        ..Default::default()
    };
    let (capped, pure_ceil) = apply_unpaid_ceiling_bracket_guard(48.4, Some(&cb_majority));
    assert!(
        pure_ceil,
        "Fix 10A: n_floor=0, n_near=1, n_unpaid_mod_ceiling=10 (10/12 >= 50%) MUST set pure_ceiling_only=true"
    );
    assert!(
        (capped - 15.0).abs() < 1e-4,
        "Fix 10A: target price must cap at 0.50 * ceiling_min_div (15.0d), got {capped:.4}d"
    );

    // Genuinely grounded comp bracket (with floor comps and minority unpaid ceilings) stays untouched.
    let cb_grounded = CompBracketSummary {
        bracket_div: 25.0,
        n_floor: 3,
        n_near: 5,
        n_ceiling: 4,
        n_unpaid_mod_ceiling: 2,
        ceiling_min_div: Some(28.0),
        ..Default::default()
    };
    let (kept, not_ceil) = apply_unpaid_ceiling_bracket_guard(25.0, Some(&cb_grounded));
    assert!(!not_ceil, "Grounded bracket must not trigger pure_ceiling_only");
    assert!((kept - 25.0).abs() < 1e-6, "Grounded bracket price must stay 25.0d, got {kept:.4}d");
}

/// Fix 10B: `Orb of Alchemy` `Mid` outcome MUST pick a conservative lower-median (`>= 60%`
/// cumulative probability from top of `Mid`) representative rather than a high-value chase mod
/// sitting at the top of `Mid`.
#[test]
fn fix10b_alchemy_mid_picks_conservative_lower_median_not_top_of_mid_chase_mod() {
    let pdb = Poe2Db::load_from_str(
        r#"{
          "Ring": {
            "prefix": [
              {"family":"AddedCold","tags":["attack"],"tiers":[
                {"ilvl":75,"weight":50,"str":"Adds (30—35) to (55—65) Cold Damage to Attacks","name":"Carbonising"}
              ]},
              {"family":"AddedLight","tags":["attack"],"tiers":[
                {"ilvl":60,"weight":150,"str":"Adds (1—2) to (40—48) Lightning damage to Attacks","name":"Arcing"}
              ]},
              {"family":"MaxLife","tags":["life"],"tiers":[
                {"ilvl":45,"weight":400,"str":"+(40—49) to maximum Life","name":"Sanguine"}
              ]},
              {"family":"MaxMana","tags":["mana"],"tiers":[
                {"ilvl":35,"weight":600,"str":"+(40—49) to maximum Mana","name":"Azure"}
              ]},
              {"family":"Evasion","tags":["defences"],"tiers":[
                {"ilvl":20,"weight":700,"str":"+(20—29) to Evasion Rating","name":"Agile"}
              ]},
              {"family":"Accuracy","tags":["attack"],"tiers":[
                {"ilvl":1,"weight":400,"str":"+(10—19) to Accuracy Rating","name":"of Calm"}
              ]}
            ],
            "suffix": [
              {"family":"ChaosRes","tags":["resistance"],"tiers":[
                {"ilvl":70,"weight":50,"str":"+(20—25)% to Chaos Resistance","name":"of Bameth"}
              ]},
              {"family":"FireRes","tags":["resistance"],"tiers":[
                {"ilvl":50,"weight":150,"str":"+(30—35)% to Fire Resistance","name":"of the Furnace"}
              ]},
              {"family":"ColdRes","tags":["resistance"],"tiers":[
                {"ilvl":30,"weight":500,"str":"+(16—20)% to Cold Resistance","name":"of the Penguin"}
              ]},
              {"family":"LightRes","tags":["resistance"],"tiers":[
                {"ilvl":20,"weight":600,"str":"+(12—15)% to Lightning Resistance","name":"of the Squall"}
              ]},
              {"family":"LightRadius","tags":["light"],"tiers":[
                {"ilvl":1,"weight":500,"str":"(5—10)% increased Light Radius","name":"of Shining"}
              ]}
            ]
          }
        }"#,
    )
    .expect("load ring db");

    let ring_txt = "\
Item Class: Rings
Rarity: Normal
Prismatic Ring
--------
Item Level: 81
--------
+10% to all Elemental Resistances (implicit)";
    let parsed = poe2_craft_solver::parse_poe2_item(ring_txt, &pdb).expect("parse ring");
    let mut slot = SlotFactorModel::default();
    // Top bucket: AddedCold (huge mult 15x). Mid bucket spans AddedLight (5x, small w=150) down to
    // MaxLife (2.0x, w=400), MaxMana (1.3x, w=600), Evasion (1.15x, w=700). Miss: Accuracy (0.6x).
    slot.mods.insert("Adds # to # Cold Damage to Attacks".into(), mk_curve(47.0, 2.7, 30));
    slot.mods.insert("Adds # to # Lightning damage to Attacks".into(), mk_curve(24.0, 1.6, 30));
    slot.mods.insert("+# to maximum Life".into(), mk_curve(44.0, 0.7, 30));
    slot.mods.insert("+# to maximum Mana".into(), mk_curve(44.0, 0.25, 30));
    slot.mods.insert("+# to Evasion Rating".into(), mk_curve(24.0, 0.14, 30));
    slot.mods.insert("+# to Accuracy Rating".into(), mk_curve(14.0, -0.5, 30));
    slot.mods.insert("+#% to Chaos Resistance".into(), mk_curve(22.0, 2.5, 30));
    slot.mods.insert("+#% to Fire Resistance".into(), mk_curve(32.0, 1.5, 30));
    slot.mods.insert("+#% to Cold Resistance".into(), mk_curve(18.0, 0.3, 30));
    slot.mods.insert("+#% to Lightning Resistance".into(), mk_curve(13.0, 0.15, 30));
    slot.mods.insert("#% increased Light Radius".into(), mk_curve(7.0, -0.5, 30));

    let mut model = LocalFactorModel::default();
    model.slots.insert("Ring".into(), slot);
    let ov = ModelOverridesFile::default();

    let ev = evaluate_alchemy_move(&parsed, ring_txt, None, "Alchemy", &pdb, &model, &ov, 0.01)
        .expect("alchemy eval");
    let mid_out = ev
        .outcomes
        .iter()
        .find(|o| o.label.starts_with("Mid"))
        .expect("Mid outcome present");
    let mid_txt = mid_out.synthesized_text.as_deref().unwrap_or("");
    assert!(
        !mid_txt.contains("Lightning damage to Attacks"),
        "Fix 10B: Alchemy Mid MUST NOT pick top-of-Mid chase mod 'Lightning damage to Attacks': {mid_txt}"
    );
    assert!(
        !mid_txt.contains("Fire Resistance"),
        "Fix 10B: Alchemy Mid MUST NOT pick top-of-Mid chase suffix 'Fire Resistance': {mid_txt}"
    );

    // Value-tie regression: when T1 and T4/T5 mods tie in raw 1-step `est_value_div` (e.g.
    // sub-1c Rings where `LocalFactorModel` gives flat 1.0x to multiple prefixes), the `>= 60%`
    // lower-median selector MUST rank T1 first (best) and pick ordinary T4/T5 filler at `>= 60%`,
    // NEVER inverting T1 into the 60% tail!
    let tie_pdb = Poe2Db::load_from_str(
        r#"{
          "Ring": {
            "prefix": [
              {"family":"Accuracy","tags":["attack"],"tiers":[
                {"ilvl":1,"weight":400,"str":"+(10—20) to Accuracy Rating","name":"of Calm"},
                {"ilvl":20,"weight":400,"str":"+(50—70) to Accuracy Rating","name":"of Precision"},
                {"ilvl":40,"weight":400,"str":"+(120—150) to Accuracy Rating","name":"of Readiness"},
                {"ilvl":75,"weight":200,"str":"+(380—416) to Accuracy Rating","name":"of the Ranger"}
              ]},
              {"family":"MaxMana","tags":["mana"],"tiers":[
                {"ilvl":1,"weight":500,"str":"+(10—15) to maximum Mana","name":"Beryl"},
                {"ilvl":25,"weight":500,"str":"+(30—40) to maximum Mana","name":"Cobalt"},
                {"ilvl":50,"weight":500,"str":"+(60—75) to maximum Mana","name":"Cerulean"}
              ]}
            ],
            "suffix": [
              {"family":"LightRadius","tags":["light"],"tiers":[
                {"ilvl":1,"weight":500,"str":"(5—10)% increased Light Radius","name":"of Shining"},
                {"ilvl":30,"weight":500,"str":"(11—15)% increased Light Radius","name":"of Gleaming"}
              ]},
              {"family":"ColdRes","tags":["resistance"],"tiers":[
                {"ilvl":1,"weight":500,"str":"+(6—10)% to Cold Resistance","name":"of the Inuit"},
                {"ilvl":30,"weight":500,"str":"+(16—20)% to Cold Resistance","name":"of the Penguin"}
              ]}
            ]
          }
        }"#,
    )
    .expect("load tie ring db");
    let empty_model = LocalFactorModel::default();
    let tie_parsed = poe2_craft_solver::parse_poe2_item(ring_txt, &tie_pdb).expect("parse tie ring");
    let tie_ev = evaluate_alchemy_move(&tie_parsed, ring_txt, None, "Alchemy", &tie_pdb, &empty_model, &ov, 0.01)
        .expect("tie alchemy eval");
    if let Some(tie_mid) = tie_ev.outcomes.iter().find(|o| o.label.starts_with("Mid")) {
        let txt = tie_mid.synthesized_text.as_deref().unwrap_or("");
        assert!(
            !txt.contains("+398 to Accuracy Rating"),
            "Fix 10B tie-breaker: value-tied Alchemy Mid must pick ordinary lower-tier filler, NEVER T1 '+398 to Accuracy Rating': {txt}"
        );
    }
}

/// Fix 10C (Part 1): On a `2S` `Tawhoan Tower Shield` where `ac <= 2` Normal/Magic bases trade at
/// `0.60d–1.00d` while Rare 2S shields with `+33% Fire Res` trade at `0.25d`, a `Magic 1-mod/2-mod`
/// filler roll (`+33% Fire Res`) MUST NOT double-count the Magic base floor + Rare Fire Res lift
/// in GBDT, and MUST NOT treat `Normal`/`Magic` comps as upward `Floor` comps in `CompBracket`
/// (`n_floor == 0`), while genuine chase mods (`Rare(ac=6) > Magic 0-mod`) stay preserved.
#[test]
fn fix10c_magic_filler_mod_cannot_double_count_base_floor_or_extrapolate_comp_bracket() {
    let now_s = 1_800_000_000u64;
    let epd = 250.0_f64;

    // GBDT with 3 simple additive trees:
    //   Tree 0: ac <= 2.5 -> +ln(0.50*epd), else +ln(0.14*epd)   (base_score = 0.0, lr = 1.0)
    //   Tree 1: FireRes >= 30 -> +0.60, else 0.0                 (Rare Fire Res ~0.255d < 0.50d!)
    //   Tree 2: ChaosRes >= 20 -> +2.15, else 0.0                (Rare Chaos Res ~1.20d > 0.50d!)
    let mut gbdt = SlotGbdtModel::default();
    gbdt.feature_names = vec![
        GBDT_AFFIX_COUNT_FEAT.into(),
        "+#% to Fire Resistance".into(),
        "+#% to Chaos Resistance".into(),
        "Item Rarity: Magic".into(),
        "Item Rarity: Normal".into(),
        GBDT_RARITY_RARE_FEAT.into(),
        "Rune Sockets: #".into(),
    ];
    gbdt.base_score = 0.0;
    gbdt.learning_rate = 1.0;
    gbdt.rare_ref_affix_count = 6.0;
    gbdt.train_samples = 120;
    gbdt.min_train_log_ex = -2.0;
    gbdt.max_train_log_ex = 14.0;
    gbdt.trees = vec![
        GbdtTree {
            nodes: vec![
                GbdtNode { feature_idx: 0, threshold: 2.5, left: 1, right: 2, value: 0.0 },
                GbdtNode { feature_idx: -1, threshold: 0.0, left: 0, right: 0, value: (0.50 * epd).ln() },
                GbdtNode { feature_idx: -1, threshold: 0.0, left: 0, right: 0, value: (0.14 * epd).ln() },
            ],
        },
        GbdtTree {
            nodes: vec![
                GbdtNode { feature_idx: 1, threshold: 29.5, left: 1, right: 2, value: 0.0 },
                GbdtNode { feature_idx: -1, threshold: 0.0, left: 0, right: 0, value: 0.0 },
                GbdtNode { feature_idx: -1, threshold: 0.0, left: 0, right: 0, value: 0.60 },
            ],
        },
        GbdtTree {
            nodes: vec![
                GbdtNode { feature_idx: 2, threshold: 19.5, left: 1, right: 2, value: 0.0 },
                GbdtNode { feature_idx: -1, threshold: 0.0, left: 0, right: 0, value: 0.0 },
                GbdtNode { feature_idx: -1, threshold: 0.0, left: 0, right: 0, value: 2.15 },
            ],
        },
    ];

    let mut slot = SlotFactorModel::default();
    slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.into(),
        DecayedStat { value: 0.02 * epd, weight: 40.0, samples: 120, last_seen_epoch_s: now_s },
    );
    slot.base_ex_by_type.insert(
        "Tawhoan Tower Shield".into(),
        DecayedStat { value: 0.02 * epd, weight: 40.0, samples: 120, last_seen_epoch_s: now_s },
    );
    slot.mods.insert("Rune Sockets: #".into(), mk_curve(2.0, 1.8, 80));
    slot.mods.insert("+#% to Fire Resistance".into(), mk_curve(33.0, 0.7, 40));
    slot.mods.insert("+#% to Chaos Resistance".into(), mk_curve(25.0, 1.8, 40));
    slot.gbdt = Some(gbdt);
    slot.comp_base_types = vec!["Tawhoan Tower Shield".into()];
    slot.comp_feature_vocab = vec![
        "Rune Sockets: #".into(),
        "Item Rarity: Magic".into(),
        "+#% to Fire Resistance".into(),
        "+#% to Chaos Resistance".into(),
    ];
    // 10 Magic 2S Tawhoan prototypes listed at 1.00d (model_ln_ex = 0.40d) + 25 Rare 2S @ 0.25d
    for i in 0..10u64 {
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: (1.00 * epd).ln() as f32,
            model_ln_ex: (0.40 * epd).ln() as f32,
            total_score: 1.8,
            sample_weight: 1.0,
            observed_epoch_s: now_s - i * 60,
            val_feats: vec![(0, 1.8), (1, 0.0)],
        });
    }
    for i in 0..25u64 {
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: (0.25 * epd).ln() as f32,
            model_ln_ex: (0.25 * epd).ln() as f32,
            total_score: 2.5,
            sample_weight: 1.0,
            observed_epoch_s: now_s - i * 60,
            val_feats: vec![(0, 1.8), (2, 0.7)],
        });
    }

    // Direct CompBracket check: Magic 1-mod +33% Fire Res must NEVER classify Magic base listings
    // as upward Floor comps (`n_floor == 0`) or extrapolate > 1.00d.
    let (_, cb) = slot
        .predict_comp_bracket_with_context(
            "Tawhoan Tower Shield",
            (0.75 * epd).ln(),
            &[("Rune Sockets: #", 1.8), ("+#% to Fire Resistance", 0.7)],
            epd,
            (CompBracketConfig::default(), Some(now_s)),
            CompQueryContext {
                is_non_rare: true,
                is_exc_sockets: Some(true),
                explicit_affix_count: Some(1),
            },
        )
        .expect("magic comp bracket");
    assert_eq!(
        cb.n_floor, 0,
        "Fix 10C: non-Rare query must NEVER use Normal/Magic base listings as upward Floor comps: {cb:?}"
    );
    assert!(
        cb.bracket_div <= 1.001,
        "Fix 10C: Magic CompBracket must NOT extrapolate above 1.00d observed Magic comps (got {:.4}d): {cb:?}",
        cb.bracket_div
    );

    // Full Hybrid model check: Magic 1-mod +33% Fire Res must NOT jump far above Magic 0-mod,
    // while genuine chase Magic 1-mod +25% Chaos Res (`Rare(ac=6) ~1.20d > 0.50d`) stays higher.
    let mut model = LocalFactorModel::default();
    model.schema_version = LOCAL_MODEL_SCHEMA_VERSION;
    model.slots.insert("Tower Shield".into(), slot);
    let ov = ModelOverridesFile::default();
    let pdb = Poe2Db::empty();

    let magic_0mod = "\
Item Class: Shields
Rarity: Magic
Tawhoan Tower Shield
--------
Armour: 300
--------
Sockets: S S
--------
Item Level: 81";
    let magic_fire = "\
Item Class: Shields
Rarity: Magic
Tawhoan Tower Shield of the Furnace
--------
Armour: 300
--------
Sockets: S S
--------
Item Level: 81
--------
+33% to Fire Resistance";
    let magic_chaos = "\
Item Class: Shields
Rarity: Magic
Tawhoan Tower Shield of Bameth
--------
Armour: 300
--------
Sockets: S S
--------
Item Level: 81
--------
+25% to Chaos Resistance";

    let p0 = poe2_craft_solver::parse_poe2_item(magic_0mod, &pdb).expect("parse 0mod");
    let pf = poe2_craft_solver::parse_poe2_item(magic_fire, &pdb).expect("parse fire");
    let pc = poe2_craft_solver::parse_poe2_item(magic_chaos, &pdb).expect("parse chaos");
    let v0 = model.predict_item_local(&ov, "Tower Shield", "Tawhoan Tower Shield", magic_0mod, &p0, epd);
    let vf = model.predict_item_local(&ov, "Tower Shield", "Tawhoan Tower Shield", magic_fire, &pf, epd);
    let vc = model.predict_item_local(&ov, "Tower Shield", "Tawhoan Tower Shield", magic_chaos, &pc, epd);

    assert!(
        vf.price_div <= v0.price_div * 1.15,
        "Fix 10C: Magic 1-mod +33% Fire Res ({:.4}d) must NOT jump >15% above Magic 0-mod ({:.4}d) via double-counting",
        vf.price_div,
        v0.price_div
    );
    assert!(
        vc.price_div > vf.price_div * 1.20,
        "Fix 10C: genuine chase Magic 1-mod +25% Chaos Res ({:.4}d) must remain clearly above filler Fire Res ({:.4}d)",
        vc.price_div,
        vf.price_div
    );
}

/// Fix 10C (Part 2): Tightened `<= 4d` full-freshness window gates thin `+1S` Exceptional slots
/// that have only 19 fresh (`<= 4d`) comps + 1 aged (`4.2d`) + 25 stale (`6.9d`) comps (`< 20.0`),
/// while keeping slots with `>= 20` genuinely fresh (`<= 4d`) comps ungated.
#[test]
fn fix10c_exc_socket_freshness_4d_window_gates_stale_thin_slots() {
    let now_s = 1_800_000_000u64;
    let day = 86_400u64;

    // 19 comps <= 3d + 1 comp at 4.2d + 25 comps at 6.9d (matching Body Armour DEX/INT 3S)
    let mut thin_eff = 0.0_f64;
    for i in 0..19u64 {
        thin_eff += exc_proto_fresh_weight(now_s - i * 3600, now_s);
    }
    thin_eff += exc_proto_fresh_weight(now_s - (42 * day) / 10, now_s);
    for _ in 0..25 {
        thin_eff += exc_proto_fresh_weight(now_s - (69 * day) / 10, now_s);
    }
    assert!(
        thin_eff < 20.0,
        "Fix 10C: 19 fresh + 1 at 4.2d + 25 at 6.9d must yield effective fresh count < 20.0 (got {thin_eff:.3})"
    );

    let healthy_eff: f64 = (0..20u64)
        .map(|i| exc_proto_fresh_weight(now_s - (i % 4) * day, now_s))
        .sum();
    assert!(
        (healthy_eff - 20.0).abs() < 1e-9,
        "Fix 10C: 20 genuinely fresh (<= 4d) comps must stay at full 20.0 weight (got {healthy_eff:.3})"
    );
}
