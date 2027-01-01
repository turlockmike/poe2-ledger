//! Iteration 8 Empirical Red Critic regression suite:
//! - **Fix 8A**: Pure PoE2 `Artificer's Orb` socket-tier equivalence (`0S..=normal_max_sockets`
//!   vs `+1S` Exceptional bidirectional isolation in `CompLookupIndex`) + `Rarity: Magic`
//!   `__affix_count__` non-inflation guard.
//! - **Fix 8B**: Pure-math family-stratified wide `Mid` bucketing (`stratify_mid_bucket`)
//!   preventing Depth-2+ single-representative Jensen bias.
//! - **Fix 8C**: `"Exceptional "` prefix & `Q0` base-ES roll (`109` vs `112`) consistency on
//!   `normal_base_prices.json`-anchored Normal crafting bases + `NormalBase` miss honesty.

use poe2_craft_solver::Poe2Db;
use poe2_merchant::craft_advisor::eval::compute_normal_base_magic_scale;
use poe2_merchant::craft_advisor::pool_eval::ScoredPoolMod;
use poe2_merchant::craft_advisor::pool_eval::stratify::{
    WIDE_MID_MAX_PROMOTED_FAMILIES, stratify_mid_bucket,
};
use poe2_merchant::gbdt::{
    GBDT_AFFIX_COUNT_FEAT, GBDT_RARITY_RARE_FEAT, GbdtNode, GbdtTree, SlotGbdtModel,
};
use poe2_merchant::local_model::{
    CompPrototype, DEFAULT_BASE_TYPE_KEY, DecayedStat, LocalFactorModel, ModFactorCurve,
    ModRollKnot, ModelOverridesFile, SlotFactorModel, is_exceptional_socket_tier,
};
use poe2_merchant::normal_bases::{NormalBasePriceEntry, NormalBasePriceTable};
use poe2_merchant::v3_pricer::{V3PriceRequest, stage_a_price_item_v3};
use std::path::PathBuf;
use std::sync::Arc;

fn make_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "poe2_iter8_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(std::fs::create_dir_all(&dir).is_ok(), "create temp dir");
    dir
}

/// Fix 8A (Part 1): Pure PoE2 `Artificer's Orb` socket-tier equivalence (`0S` == `1S` on Gloves,
/// `0S` == `1S` == `2S` on Body Armour) while `+1S` Exceptional (`2S` Gloves, `3S` Body Armour)
/// stays strictly isolated in BOTH directions in `CompLookupIndex`.
#[test]
fn fix8a_socket_tier_equivalence_isolates_exceptional_and_unifies_normal_sockets() {
    // Pure game-rule helper check across slots
    assert!(!is_exceptional_socket_tier("Gloves (STR)", 0));
    assert!(!is_exceptional_socket_tier("Gloves (STR)", 1));
    assert!(is_exceptional_socket_tier("Gloves (STR)", 2));
    assert!(!is_exceptional_socket_tier("Body Armour (INT)", 0));
    assert!(!is_exceptional_socket_tier("Body Armour (INT)", 1));
    assert!(!is_exceptional_socket_tier("Body Armour (INT)", 2));
    assert!(is_exceptional_socket_tier("Body Armour (INT)", 3));

    let epd = 300.0_f64;
    let mut slot = SlotFactorModel::default();
    slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.to_string(),
        DecayedStat { value: 20.0, weight: 25.0, samples: 80, last_seen_epoch_s: 0 },
    );
    slot.base_ex_by_type.insert(
        "Massive Mitts".to_string(),
        DecayedStat { value: 20.0, weight: 25.0, samples: 40, last_seen_epoch_s: 0 },
    );
    slot.mods.insert(
        "+# to Level of all Melee Skills".to_string(),
        ModFactorCurve {
            knots: vec![ModRollKnot {
                roll: 2.0,
                log_mult: 2.5,
                weight: 18.0,
                samples: 40,
                last_seen_epoch_s: 0,
            }],
            total_samples: 40,
            last_seen_epoch_s: 0,
        },
    );
    slot.mods.insert(
        "Rune Sockets: #".to_string(),
        ModFactorCurve {
            knots: vec![ModRollKnot {
                roll: 2.0,
                log_mult: 3.4,
                weight: 18.0,
                samples: 20,
                last_seen_epoch_s: 0,
            }],
            total_samples: 20,
            last_seen_epoch_s: 0,
        },
    );
    slot.comp_base_types = vec!["Massive Mitts".to_string()];
    slot.comp_feature_vocab = vec![
        "+# to Level of all Melee Skills".to_string(),
        "Rune Sockets: #".to_string(),
    ];
    // 16 non-exceptional (0S/1S) +2 Melee comps at 0.60d..1.00d
    for i in 0..16 {
        let div = 0.60 + (i as f64) * 0.025;
        let ln_ex = (div * epd).ln() as f32;
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: ln_ex,
            model_ln_ex: ln_ex,
            total_score: 2.5,
            sample_weight: 1.0,
            observed_epoch_s: 1_798_000_000,
            val_feats: vec![(0, 2.5)],
        });
    }
    // 16 +1S Exceptional (2S) +2 Melee comps at 25.0d..40.0d
    for i in 0..16 {
        let div = 25.0 + (i as f64) * 1.0;
        let ln_ex = (div * epd).ln() as f32;
        slot.comp_prototypes.push(CompPrototype {
            base_type_id: 0,
            ln_clear_ex: ln_ex,
            model_ln_ex: ln_ex,
            total_score: 5.9,
            sample_weight: 1.0,
            observed_epoch_s: 1_798_000_000,
            val_feats: vec![(0, 2.5), (1, 3.4)],
        });
    }

    let mut model = LocalFactorModel::default();
    model.slots.insert("Gloves (STR)".to_string(), slot);
    let overrides = ModelOverridesFile::default();
    let pdb = Poe2Db::default();

    let item_0s = "\
Item Class: Gloves
Rarity: Magic
Massive Mitts of the Grandmaster
--------
Armour: 187
--------
Item Level: 82
--------
+2 to Level of all Melee Skills";
    let item_1s = "\
Item Class: Gloves
Rarity: Magic
Massive Mitts of the Grandmaster
--------
Armour: 187
--------
Sockets: S 
--------
Item Level: 82
--------
+2 to Level of all Melee Skills";
    let item_2s = "\
Item Class: Gloves
Rarity: Magic
Massive Mitts of the Grandmaster
--------
Armour: 187
--------
Sockets: S S 
--------
Item Level: 82
--------
+2 to Level of all Melee Skills";

    let p0 = poe2_craft_solver::parse_poe2_item(item_0s, &pdb).expect("parse 0S");
    let p1 = poe2_craft_solver::parse_poe2_item(item_1s, &pdb).expect("parse 1S");
    let p2 = poe2_craft_solver::parse_poe2_item(item_2s, &pdb).expect("parse 2S");

    let pred0 = model.predict_item_local(&overrides, "Gloves (STR)", "Massive Mitts", item_0s, &p0, epd);
    let pred1 = model.predict_item_local(&overrides, "Gloves (STR)", "Massive Mitts", item_1s, &p1, epd);
    let pred2 = model.predict_item_local(&overrides, "Gloves (STR)", "Massive Mitts", item_2s, &p2, epd);

    assert!(
        (pred0.price_div - pred1.price_div).abs() < 1e-6,
        "0S and 1S Gloves must price identically (0S={:.4}d vs 1S={:.4}d)",
        pred0.price_div,
        pred1.price_div
    );
    assert!(
        pred0.price_div < 2.0,
        "0S +2 Melee Gloves must match 0.60d-1.00d non-exc comps, NOT 25d-40d 2S comps (got {:.4}d)",
        pred0.price_div
    );
    let b0 = pred0.comp_bracket.as_ref().expect("0S comp bracket");
    assert!(
        b0.bracket_div < 2.0,
        "0S comp_bracket must anchor to 0.60d-1.00d non-exc comps (got {:.4}d)",
        b0.bracket_div
    );

    // Explicit non-exceptional `("Rune Sockets: #", 1.0)` passed directly via `predict_from_features`
    // must ALSO normalize identically to `0S`!
    let feats_0s = vec![("+# to Level of all Melee Skills".to_string(), 2.0)];
    let feats_1s = vec![
        ("+# to Level of all Melee Skills".to_string(), 2.0),
        ("Rune Sockets: #".to_string(), 1.0),
    ];
    let direct_0s = model.predict_from_features_scalar(&overrides, "Gloves (STR)", "Massive Mitts", "", &feats_0s, epd);
    let direct_1s = model.predict_from_features_scalar(&overrides, "Gloves (STR)", "Massive Mitts", "", &feats_1s, epd);
    assert!(
        (direct_0s - direct_1s).abs() < 1e-6,
        "Direct Rune Sockets: 1 on Gloves must normalize identically to 0S ({direct_0s:.4}d vs {direct_1s:.4}d)"
    );

    // 2S Exceptional Gloves must stay strictly isolated to the 25d..40d Exceptional tier!
    let b2 = pred2.comp_bracket.as_ref().expect("2S comp bracket");
    assert!(
        b2.bracket_div >= 20.0 && pred2.price_div >= 15.0,
        "2S Exceptional Gloves must stay strictly isolated to 25d-40d tier (price={:.4}d, bracket={:.4}d)",
        pred2.price_div,
        b2.bracket_div
    );
}

/// Fix 8A (Part 2): On `Rarity: Magic`, having 1 or 2 junk affixes must NEVER receive a positive
/// `__affix_count__` GBDT bonus over a clean `0-mod` Magic base.
#[test]
fn fix8a_magic_affix_count_never_inflates_junk_magic_over_zero_mod() {
    let epd = 300.0_f64;
    let base_log = (10.0 * epd).ln();
    // Construct a GBDT tree with a strong positive split on `__affix_count__ > 0.5` (+1.0 log = 2.72x!)
    let mut gbdt = SlotGbdtModel::default();
    gbdt.base_score = base_log;
    gbdt.learning_rate = 1.0;
    gbdt.feature_names = vec![
        GBDT_AFFIX_COUNT_FEAT.to_string(),
        "Item Rarity: Magic".to_string(),
        GBDT_RARITY_RARE_FEAT.to_string(),
    ];
    gbdt.trees = vec![GbdtTree {
        nodes: vec![
            GbdtNode { feature_idx: 0, threshold: 0.5, left: 1, right: 2, value: 0.0 },
            GbdtNode { feature_idx: -1, threshold: 0.0, left: 0, right: 0, value: 0.0 },
            GbdtNode { feature_idx: -1, threshold: 0.0, left: 0, right: 0, value: 1.0 },
        ],
    }];
    gbdt.train_samples = 100;
    gbdt.train_mae_log = 0.25;
    gbdt.min_train_log_ex = 1.0;
    gbdt.max_train_log_ex = 12.0;
    gbdt.rare_ref_affix_count = 6.0;

    let mut slot = SlotFactorModel::default();
    slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.to_string(),
        DecayedStat { value: 10.0 * epd, weight: 25.0, samples: 100, last_seen_epoch_s: 0 },
    );
    slot.gbdt = Some(gbdt);
    let mut model = LocalFactorModel::default();
    model.slots.insert("Helmet (INT)".to_string(), slot);
    let overrides = ModelOverridesFile::default();

    let m0 = vec![
        ("Item Rarity: Magic".to_string(), 1.0),
        (GBDT_AFFIX_COUNT_FEAT.to_string(), 0.0),
    ];
    let m1 = vec![
        ("Item Rarity: Magic".to_string(), 1.0),
        (GBDT_AFFIX_COUNT_FEAT.to_string(), 1.0),
        ("+#% to Fire Resistance".to_string(), 33.0),
    ];
    let m2 = vec![
        ("Item Rarity: Magic".to_string(), 1.0),
        (GBDT_AFFIX_COUNT_FEAT.to_string(), 2.0),
        ("+#% to Fire Resistance".to_string(), 33.0),
        ("+# to maximum Life".to_string(), 109.0),
    ];

    let p0 = model.predict_from_features_scalar(&overrides, "Helmet (INT)", "Ancestral Tiara", "", &m0, epd);
    let p1 = model.predict_from_features_scalar(&overrides, "Helmet (INT)", "Ancestral Tiara", "", &m1, epd);
    let p2 = model.predict_from_features_scalar(&overrides, "Helmet (INT)", "Ancestral Tiara", "", &m2, epd);

    assert!(
        p1 <= p0 + 1e-6,
        "1-mod junk Magic ({p1:.4}d) must never exceed 0-mod Magic ({p0:.4}d) via __affix_count__"
    );
    assert!(
        p2 <= p0 + 1e-6,
        "2-mod junk Magic ({p2:.4}d) must never exceed 0-mod Magic ({p0:.4}d) via __affix_count__"
    );
}

/// Fix 8B: Synthetic 10-family wide `Mid` pool (1 strong-continuation family at 8% + 9 junk
/// families at 5% each = 53% total) must give the strong family ONLY its exact 8% weight, NEVER
/// 45%+, and represent the remaining tail families conservatively via median-to-lower-half.
#[test]
fn fix8b_wide_mid_bucket_stratifies_by_family_with_exact_weights_and_conservative_tail() {
    let mk = |fam: &str, text: &str, val: f64, tier: u8| ScoredPoolMod {
        text: text.to_string(),
        family: fam.to_string(),
        side: "prefix",
        tier,
        ilvl: 75,
        weight: 1000.0,
        weight_known: true,
        est_value_div: val,
        is_lord: false,
        is_desecrated: false,
        replaces: None,
        catalyst_mask: 0,
    };

    let mut dist: Vec<(ScoredPoolMod, f64)> = vec![
        (mk("FlatES", "+85 to maximum Energy Shield", 1.12, 2), 0.08),
    ];
    for i in 1..=9 {
        let val = 1.00 + (9 - i) as f64 * 0.01;
        dist.push((
            mk(&format!("JunkFam{i}"), &format!("+{i}0 to Junk Stat {i}"), val, 4),
            0.05,
        ));
    }
    let mid_idxs: Vec<usize> = (0..dist.len()).collect();
    let expected_total_p: f64 = dist.iter().map(|(_, p)| *p).sum();

    let stratified = stratify_mid_bucket(&dist, &mid_idxs);
    // 4 promoted families + 1 residual `Mid (other)` bucket
    assert_eq!(
        stratified.len(),
        WIDE_MID_MAX_PROMOTED_FAMILIES + 1,
        "expected 4 promoted + 1 residual Mid (other), got {:?}",
        stratified.iter().map(|e| (&e.label, e.prob)).collect::<Vec<_>>()
    );

    let sum_p: f64 = stratified.iter().map(|e| e.prob).sum();
    assert!(
        (sum_p - expected_total_p).abs() < 1e-12,
        "stratified probabilities must preserve exact mass: got {sum_p}, want {expected_total_p}"
    );

    let flat_es = stratified
        .iter()
        .find(|e| e.rep.family == "FlatES")
        .expect("strong family promoted");
    assert!(
        (flat_es.prob - 0.08).abs() < 1e-12,
        "FlatES must receive ONLY its exact 8% weight, NEVER 45%+, got {:.4}",
        flat_es.prob
    );

    let tail = stratified
        .iter()
        .find(|e| e.label.starts_with("Mid (other)"))
        .expect("residual Mid (other) bucket");
    assert!(
        (tail.prob - 0.30).abs() < 1e-12,
        "residual 6 tail families at 5% each must carry exact 30% mass, got {:.4}",
        tail.prob
    );
    // Remaining 6 tail families have values 1.05, 1.04, 1.03, 1.02, 1.01, 1.00;
    // median-to-lower-half (>= 60% cum prob from top) MUST pick <= 1.02 (never the 1.05 top outlier!).
    assert!(
        tail.rep.est_value_div <= 1.02 + 1e-9,
        "residual Mid (other) must pick median-to-lower-half rep (<= 1.02), got {:.4} ({})",
        tail.rep.est_value_div,
        tail.rep.text
    );

    // Narrow Mid bucket (p_mid <= 0.12) stays a single unstratified outcome
    let narrow_dist = vec![
        (mk("FamA", "+40 ES", 1.05, 3), 0.06),
        (mk("FamB", "+50 Life", 1.02, 4), 0.05),
    ];
    let narrow = stratify_mid_bucket(&narrow_dist, &[0, 1]);
    assert_eq!(narrow.len(), 1, "narrow Mid (<= 12%) stays single outcome");
    assert!((narrow[0].prob - 0.11).abs() < 1e-12);
}

/// Fix 8C: `"Exceptional Ancestral Tiara"` (`ES: 109`) and `"Ancestral Tiara"` (`ES: 112`)
/// must produce identical `fair_div`, identical Q20+Iron-projected `as_is_ml_div`, and identical
/// `compute_normal_base_magic_scale` even when the slot's GBDT has a sharp split at `ES <= 110.0`.
#[test]
fn fix8c_exceptional_prefix_and_base_es_109_vs_112_share_consistent_normal_base_scale() {
    let dir = make_temp_dir("exc_tiara");
    let epd = 300.0_f64;

    // Write `normal_base_prices.json` with Ancestral Tiara 2S i81+ = 9.40d
    let table = NormalBasePriceTable {
        schema_version: 1,
        league: "Conquerors of Wraeclast".to_string(),
        generated_at_utc: "2027-01-01T00:00:00Z".to_string(),
        chaos_per_div: 20.0,
        slot_breakpoints: std::collections::HashMap::new(),
        entries: vec![NormalBasePriceEntry {
            base_type: "Ancestral Tiara".to_string(),
            slot_key: "Helmet (INT)".to_string(),
            ilvl_min: 81,
            exceptional: true,
            normal_max_sockets: 1,
            sockets: 2,
            sockets_min: Some(2),
            max_quality: 20,
            total_listed: 500,
            sample_count: 84,
            min_div: Some(8.6),
            p10_div: Some(9.0),
            p25_div: Some(9.4),
            median_div: Some(9.4),
            p75_div: Some(10.0),
            fresh_24h_median_div: Some(9.4),
            source: "poe2way".to_string(),
            fetched_at_utc: "2027-01-01T00:00:00Z".to_string(),
        }],
    };
    let table_path = dir.join("normal_base_prices.json");
    std::fs::write(&table_path, serde_json::to_string(&table).expect("serialize table"))
        .expect("write table");

    // Build Helmet (INT) model with a steep GBDT split right at `Energy Shield: # <= 110.0`
    // (`ES 109` -> ~9.6d raw, `ES >= 112` & `178` -> ~16.0d raw).
    let mut gbdt = SlotGbdtModel::default();
    gbdt.base_score = (9.6 * epd).ln();
    gbdt.learning_rate = 1.0;
    gbdt.feature_names = vec!["Energy Shield: #".to_string()];
    gbdt.trees = vec![GbdtTree {
        nodes: vec![
            GbdtNode { feature_idx: 0, threshold: 110.0, left: 1, right: 2, value: 0.0 },
            GbdtNode { feature_idx: -1, threshold: 0.0, left: 0, right: 0, value: 0.0 },
            GbdtNode { feature_idx: -1, threshold: 0.0, left: 0, right: 0, value: 0.51 },
        ],
    }];
    gbdt.train_samples = 120;
    gbdt.train_mae_log = 0.25;
    gbdt.min_train_log_ex = 1.0;
    gbdt.max_train_log_ex = 12.0;
    gbdt.rare_ref_affix_count = 6.0;
    let mut slot = SlotFactorModel::default();
    slot.base_ex_by_type.insert(
        DEFAULT_BASE_TYPE_KEY.to_string(),
        DecayedStat { value: 12.0 * epd, weight: 25.0, samples: 120, last_seen_epoch_s: 0 },
    );
    slot.gbdt = Some(gbdt);
    let mut model = LocalFactorModel::default();
    model.slots.insert("Helmet (INT)".to_string(), slot);
    let model_arc = Arc::new(model);
    let ov_arc = Arc::new(ModelOverridesFile::default());

    let txt_norm_112 = "\
Item Class: Helmets
Rarity: Normal
Ancestral Tiara
--------
Energy Shield: 112
--------
Sockets: S S 
--------
Item Level: 81";
    let txt_exc_109 = "\
Item Class: Helmets
Rarity: Normal
Exceptional Ancestral Tiara
--------
Energy Shield: 109
--------
Sockets: S S 
--------
Item Level: 81";

    let mk_req = |txt: &str| {
        let mut r = V3PriceRequest::new(txt, "Conquerors of Wraeclast", dir.clone(), 20.0, epd);
        r.allow_live_comps = false;
        r.offline = true;
        r.preloaded_model = Some(Arc::clone(&model_arc));
        r.preloaded_overrides = Some(Arc::clone(&ov_arc));
        r
    };

    let res_112 = stage_a_price_item_v3(&mk_req(txt_norm_112)).expect("stage A 112");
    let res_109 = stage_a_price_item_v3(&mk_req(txt_exc_109)).expect("stage A 109");

    let v112 = &res_112.preliminary_verdict;
    let v109 = &res_109.preliminary_verdict;
    assert!((v112.fair_div - 9.40).abs() < 1e-4);
    assert!((v109.fair_div - 9.40).abs() < 1e-4);
    assert!(
        (v112.as_is_ml_div - v109.as_is_ml_div).abs() < 1e-4,
        "Exceptional ES 109 ({:.4}d) and Ancestral ES 112 ({:.4}d) must share identical Q20+Iron-projected as_is_ml_div",
        v109.as_is_ml_div,
        v112.as_is_ml_div
    );
    let s112 = compute_normal_base_magic_scale(v112);
    let s109 = compute_normal_base_magic_scale(v109);
    assert!(
        (s112 - s109).abs() < 1e-6 && s109 < 0.70,
        "normal_magic_scale must match identically and calibrate below 0.70 (112={:.4}, 109={:.4})",
        s112,
        s109
    );

    let _ = std::fs::remove_dir_all(&dir);
}
