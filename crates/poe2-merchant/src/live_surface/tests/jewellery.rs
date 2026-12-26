//! Live surface unit & regression tests for Jewellery and Belt slots
//! (Ring, Amulet, Belt).

#![forbid(unsafe_code)]

#[allow(unused_imports)]
use super::super::parse::*;
#[allow(unused_imports)]
use super::super::queries::*;
#[allow(unused_imports)]
use super::super::rate_limit::*;
#[allow(unused_imports)]
use super::super::slot_eval::*;
#[allow(unused_imports)]
use super::super::types::*;
#[allow(unused_imports)]
use super::super::*;
#[allow(unused_imports)]
use super::{make_focus_listing, make_glove_listing, make_listing, wave_b2_temp_dir};
#[allow(unused_imports)]
use crate::live_comps::{Trade2RateLimitState, save_trade2_rate_limit};
#[allow(unused_imports)]
use poe2_craft_solver::lookup_base;
#[allow(unused_imports)]
use poe2_craft_solver::state::*;
#[allow(unused_imports)]
use std::collections::{HashMap, HashSet};
#[allow(unused_imports)]
use std::fs;
#[allow(unused_imports)]
use std::time::{Duration, Instant};

#[test]
fn amulet_surface_stratifies_plus3_skills_and_spirit_monotonically() {
    assert!(is_live_surface_supported("Amulet"));
    assert!(is_live_surface_supported("amulet"));
    assert!(is_live_surface_supported("amulets"));

    // 1. Verify query specs: 17 Amulet queries (incl. +4 Breach, +3 Proj Spirit, & +2 Minion Spirit strata), accessory.amulet, securable, price asc, <= 4 stat filters
    let specs = amulet_query_specs();
    assert_eq!(specs.len(), 17);
    let tags: Vec<&str> = specs.iter().map(|s| s.tag).collect();
    assert_eq!(
        tags,
        vec![
            "a_minion4_spirit",
            "a_minion4",
            "a_spell4_spirit",
            "a_spell4",
            "a_spell3_spirit",
            "a_spell3",
            "a_melee4_spirit",
            "a_melee3_spirit",
            "a_melee3",
            "a_minion3_spirit",
            "a_minion2_spirit",
            "a_minion3",
            "a_proj3_spirit",
            "a_proj3",
            "a_gold_rarity_spirit",
            "a_rarity_spirit_chaos",
            "a_spirit45",
        ]
    );
    let allowed_ids: HashSet<&str> = [
        "explicit.stat_124131830",
        "fractured.stat_124131830",
        "explicit.stat_9187492",
        "fractured.stat_9187492",
        "explicit.stat_2162097452",
        "fractured.stat_2162097452",
        "explicit.stat_1202301673",
        "fractured.stat_1202301673",
        "explicit.stat_3981240776",
        "desecrated.stat_3981240776",
        "fractured.stat_3981240776",
        "explicit.stat_3917489142",
        "pseudo.pseudo_total_chaos_resistance",
    ]
    .into_iter()
    .collect();
    for spec in &specs {
        assert!(
            (20..=25).contains(&spec.max_fetch),
            "amulet query {} max_fetch={}",
            spec.tag,
            spec.max_fetch
        );
        assert_eq!(spec.body["query"]["status"]["option"], "securable");
        assert_eq!(spec.body["sort"]["price"], "asc");
        assert_eq!(
            spec.body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "accessory.amulet"
        );
        let mut n_stat_filters = 0usize;
        if let Some(groups) = spec.body["query"]["stats"].as_array() {
            for g in groups {
                if let Some(fs) = g["filters"].as_array() {
                    n_stat_filters += fs.len();
                    for f in fs {
                        let id = f["id"].as_str().unwrap_or("");
                        assert!(
                            allowed_ids.contains(id),
                            "amulet query {} used unverified stat id '{}'",
                            spec.tag,
                            id
                        );
                    }
                }
            }
        }
        assert!(
            n_stat_filters > 0 && n_stat_filters <= 4,
            "amulet query {} has {} stat filters (must be 1..=4)",
            spec.tag,
            n_stat_filters
        );
    }

    // 2. Verify Trade2 JSON parsing on a Solar Amulet (+15 implicit Spirit + 35 explicit Spirit + +3 Spell + 58% max ES)
    let solar_entry = serde_json::json!({
        "id": "amu_solar_1",
        "item": {
            "name": "Brimstone Locket",
            "baseType": "Solar Amulet",
            "ilvl": 82,
            "corrupted": false,
            "implicitMods": [
                { "description": "+15 to [Spirit|Spirit]", "domain": "implicit" }
            ],
            "explicitMods": [
                { "description": "+35 to [Spirit|Spirit]", "domain": "explicit" },
                { "description": "58% increased maximum [EnergyShield|Energy Shield]", "domain": "explicit" },
                { "description": "+3 to Level of all Spell Skills", "domain": "fractured", "flags": { "fractured": true } },
                { "description": "+24% to [Resistances|Chaos Resistance]", "domain": "explicit" },
                { "description": "18% increased Cast Speed", "domain": "explicit" }
            ]
        },
        "listing": { "indexed": "2026-12-19T16:00:00Z", "price": { "amount": 32.0, "currency": "divine" } }
    });
    let parsed_solar = parse_trade2_surface_entry(&solar_entry, 21.0, 286.0, "a_spell3_spirit")
        .expect("should parse Solar Amulet");
    assert_eq!(parsed_solar.spirit, 50.0, "15 implicit + 35 explicit = 50 Spirit");
    assert_eq!(parsed_solar.proj_es, 50.0, "proj_es carries continuous Spirit axis");
    assert_eq!(parsed_solar.spell_skills, 3);
    assert!(parsed_solar.fractured);
    assert_eq!(parsed_solar.chaos_res, 24.0);
    assert_eq!(parsed_solar.cast_speed, 18.0);
    assert!(
        parsed_solar.eff_res_score > 160.0,
        "58*1.45 + 24*1.75 + 18*2.20 = 165.7, got {}",
        parsed_solar.eff_res_score
    );

    let proj_entry = serde_json::json!({
        "id": "amu_proj_1",
        "item": {
            "name": "Gale Choker",
            "baseType": "Stellar Amulet",
            "ilvl": 80,
            "corrupted": false,
            "implicitMods": ["+7 to all Attributes"],
            "explicitMods": [
                "+3 to Level of all Projectile Skills",
                "+48 to Spirit",
                "+42% to Cold Resistance"
            ]
        },
        "listing": { "indexed": "2026-12-19T16:00:00Z", "price": { "amount": 19.0, "currency": "divine" } }
    });
    let parsed_proj = parse_trade2_surface_entry(&proj_entry, 21.0, 286.0, "a_proj3")
        .expect("should parse +3 Projectile Skills Amulet");
    assert_eq!(parsed_proj.proj_skills, 3);
    assert_eq!(parsed_proj.spirit, 48.0);
    assert_eq!(parsed_proj.proj_es, 48.0);
    assert_eq!(parsed_proj.int_attr, 17.5);
    assert_eq!(parsed_proj.ele_res, 42.0);

    // 3. Build realistic in-memory Amulet surface covering +3 Spell, +3 Melee, +3 Minion, +3 Proj, and 0-skill Spirit
    let mk_amu = |id: &str,
                  minion: u8,
                  spell: u8,
                  melee: u8,
                  proj: u8,
                  spirit: f64,
                  pct_max_es: f64,
                  ele_res: f64,
                  price: f64,
                  src: &str| {
        let eff = compute_amulet_suffix_score(pct_max_es, ele_res, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        SurfaceListing {
            id: id.into(),
            name: format!("Amulet {id}"),
            base_type: if spirit >= 50.0 {
                "Solar Amulet".into()
            } else {
                "Amber Amulet".into()
            },
            ilvl: 82,
            sockets: 0,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: 0.0,
            proj_es: spirit,
            ele_res,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: minion,
            spell_skills: spell,
            melee_skills: melee,
            proj_skills: proj,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit,
            quality: 0,
            eff_res_score: eff,
            fractured: false,
            crafted: false,
            desecrated: false,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.1}d"),
            indexed_utc: String::new(),
            key_stats: format!("+{spirit:.0} Spirit · +{spell}Sp +{melee}Me +{minion}Mn +{proj}Pr"),
            source_query: src.into(),
            ..Default::default()
        }
    };

    let listings = vec![
        // +3 Spell (0..12 Spirit -> 5..8d, 38..60 Spirit -> 22..48d + snipe & troll outliers)
        mk_amu("sp_lo1", 0, 3, 0, 0, 0.0, 0.0, 35.0, 5.0, "a_spell3"),
        mk_amu("sp_lo2", 0, 3, 0, 0, 0.0, 30.0, 40.0, 6.2, "a_spell3"),
        mk_amu("sp_lo3", 0, 3, 0, 0, 0.0, 45.0, 40.0, 7.5, "a_spell3"),
        mk_amu("sp_lo4", 0, 3, 0, 0, 12.0, 40.0, 42.0, 9.5, "a_spell3"),
        mk_amu("sp_hi_snipe", 0, 3, 0, 0, 50.0, 50.0, 40.0, 1.0, "a_spell3_spirit"),
        mk_amu("sp_hi1", 0, 3, 0, 0, 38.0, 20.0, 35.0, 18.0, "a_spell3_spirit"),
        mk_amu("sp_hi2", 0, 3, 0, 0, 46.0, 30.0, 40.0, 24.0, "a_spell3_spirit"),
        mk_amu("sp_hi3", 0, 3, 0, 0, 50.0, 35.0, 42.0, 29.0, "a_spell3_spirit"),
        mk_amu("sp_hi4", 0, 3, 0, 0, 54.0, 58.0, 45.0, 40.0, "a_spell3_spirit"),
        mk_amu("sp_hi5", 0, 3, 0, 0, 60.0, 62.0, 45.0, 52.0, "a_spell3_spirit"),
        mk_amu("sp_hi_troll", 0, 3, 0, 0, 50.0, 50.0, 40.0, 400.0, "a_spell3_spirit"),
        // +3 Melee
        mk_amu("me1", 0, 0, 3, 0, 0.0, 0.0, 35.0, 4.0, "a_melee3"),
        mk_amu("me2", 0, 0, 3, 0, 0.0, 30.0, 40.0, 5.2, "a_melee3"),
        mk_amu("me3", 0, 0, 3, 0, 35.0, 30.0, 40.0, 13.0, "a_melee3"),
        mk_amu("me4", 0, 0, 3, 0, 50.0, 40.0, 42.0, 20.0, "a_melee3"),
        // +3 Minion
        mk_amu("mn1", 3, 0, 0, 0, 0.0, 0.0, 35.0, 5.5, "a_minion3"),
        mk_amu("mn2", 3, 0, 0, 0, 0.0, 35.0, 40.0, 7.0, "a_minion3"),
        mk_amu("mn3", 3, 0, 0, 0, 45.0, 40.0, 40.0, 24.0, "a_minion3"),
        mk_amu("mn4", 3, 0, 0, 0, 55.0, 50.0, 45.0, 34.0, "a_minion3"),
        // +3 Proj
        mk_amu("pr1", 0, 0, 0, 3, 0.0, 0.0, 35.0, 4.5, "a_proj3"),
        mk_amu("pr2", 0, 0, 0, 3, 0.0, 35.0, 40.0, 6.0, "a_proj3"),
        mk_amu("pr3", 0, 0, 0, 3, 45.0, 40.0, 40.0, 19.0, "a_proj3"),
        mk_amu("pr4", 0, 0, 0, 3, 55.0, 50.0, 45.0, 27.0, "a_proj3"),
        // 0-Skill Spirit 45..62 (fractured/Spirit bases -> 2.5..6.5d)
        mk_amu("s0_1", 0, 0, 0, 0, 45.0, 0.0, 20.0, 2.5, "a_spirit45"),
        mk_amu("s0_2", 0, 0, 0, 0, 48.0, 0.0, 30.0, 3.2, "a_spirit45"),
        mk_amu("s0_3", 0, 0, 0, 0, 50.0, 0.0, 35.0, 3.8, "a_spirit45"),
        mk_amu("s0_4", 0, 0, 0, 0, 55.0, 30.0, 40.0, 5.0, "a_spirit45"),
        mk_amu("s0_5", 0, 0, 0, 0, 62.0, 45.0, 40.0, 6.5, "a_spirit45"),
    ];

    let val = LiveSurfaceValuator::from_listings("Amulet", listings);

    // covers_item: true for all SLOT_AMULET, false for other slots
    let meta_amu = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        ..ItemMeta::default()
    };
    let mut meta_solar = meta_amu;
    meta_solar.extra_bonus[5] = 15.0; // Solar Amulet +15 Spirit implicit
    assert!(val.covers_item(&meta_amu), "must cover standard Amulet");
    assert!(val.covers_item(&meta_solar), "must cover Solar Amulet");
    assert!(
        !val.covers_item(&ItemMeta {
            slot_id: SLOT_BOOTS,
            sockets: 2,
            ..ItemMeta::default()
        }),
        "must reject non-Amulet slot"
    );

    // strata_summaries lists all 5 strata cleanly
    let summaries = val.strata_summaries();
    let labels: Vec<&str> = summaries.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(
        labels,
        vec![
            "+3 Minion",
            "+3 Spell",
            "+3 Melee",
            "+3 Proj",
            "0 Skill (Spirit)",
        ]
    );

    // 4. Evaluate states & verify strict monotonicity:
    //    +3 Spell + 50 Spirit > +3 Spell + 0 Spirit > 50 Spirit base > 0 Spirit junk
    let st_spell3_sp50 = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 2, 75, 35, 0), // + 15 implicit Solar = 50 Spirit!
        pack_mod(0, FAM_PCT_ES, 2, 70, 45, 0),
        pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, FLG_FRAC),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
    ]);
    let st_spell3_sp50_no_es = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 2, 75, 35, 0),
        pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, FLG_FRAC),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
    ]);
    let st_spell3_sp0 = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 2, 70, 45, 0),
        pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
    ]);
    let st_spell2_sp0 = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 2, 70, 45, 0),
        pack_mod(1, FAM_SPELL_LVL, 2, 55, 2, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
    ]);
    let st_spirit50_base = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 1, 80, 50, FLG_FRAC),
        pack_mod(1, FAM_GOOD_RES, 3, 50, 32, 0),
    ]);
    let st_junk = CraftState::from_slice(&[
        pack_mod(1, FAM_GOOD_RES, 4, 30, 20, 0),
    ]);

    let (_, v_sp3_50) = val.eval_state(&st_spell3_sp50, &meta_solar);
    let (_, v_sp3_50_no_es) = val.eval_state(&st_spell3_sp50_no_es, &meta_solar);
    let (_, v_sp3_0) = val.eval_state(&st_spell3_sp0, &meta_amu);
    let (_, v_spirit50) = val.eval_state(&st_spirit50_base, &meta_amu);
    let (_, v_junk) = val.eval_state(&st_junk, &meta_amu);

    assert!(
        v_sp3_50 > v_sp3_0 + 15.0,
        "+3 Spell + 50 Spirit ({v_sp3_50:.2}d) must strongly exceed +3 Spell + 0 Spirit ({v_sp3_0:.2}d)"
    );
    assert!(
        v_sp3_50 > v_sp3_50_no_es + 2.0,
        "+3 Spell + 50 Spirit + 45% Max ES ({v_sp3_50:.2}d) must exceed 0% ES ({v_sp3_50_no_es:.2}d)"
    );
    assert!(
        v_sp3_0 > v_spirit50 + 1.5,
        "+3 Spell + 0 Spirit ({v_sp3_0:.2}d) must exceed 50 Spirit 0-skill base ({v_spirit50:.2}d)"
    );
    assert!(
        v_spirit50 > v_junk * 5.0 && v_spirit50 >= 2.5,
        "50 Spirit fractured base ({v_spirit50:.2}d) must strongly exceed 0 Spirit junk ({v_junk:.2}d)"
    );
    assert!(
        val.eval_state_checked(&st_spell2_sp0, &meta_amu).is_none(),
        "unobserved +2 Spell tier (0 live comps) MUST return None (GBDT fallback), never invent 0.35*m3!"
    );

    // Verify +3 Proj, +3 Melee, and +3 Minion also scale monotonically with Spirit
    let st_proj3_0 = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 2, 70, 40, 0),
        pack_mod(1, FAM_PROJ_LVL, 1, 75, 3, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
    ]);
    let st_proj3_50 = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 1, 80, 50, 0),
        pack_mod(0, FAM_PCT_ES, 2, 70, 40, 0),
        pack_mod(1, FAM_PROJ_LVL, 1, 75, 3, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
    ]);
    let st_proj3_50_bare = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 1, 80, 50, 0),
        pack_mod(1, FAM_PROJ_LVL, 1, 75, 3, 0),
    ]);
    let (_, v_pr0) = val.eval_state(&st_proj3_0, &meta_amu);
    let (_, v_pr50) = val.eval_state(&st_proj3_50, &meta_amu);
    let (_, v_pr50_bare) = val.eval_state(&st_proj3_50_bare, &meta_amu);
    assert!(
        v_pr50 > v_pr0 + 10.0,
        "+3 Proj + 50 Spirit ({v_pr50:.2}d) must exceed +3 Proj + 0 Spirit ({v_pr0:.2}d)"
    );
    assert!(
        v_pr50 > v_pr50_bare + 5.0 && v_pr50_bare > v_pr0,
        "finished +3 Proj + 50 Spirit ({v_pr50:.2}d) > bare +3 Proj + 50 Spirit ({v_pr50_bare:.2}d) > +3 Proj + 0 Spirit ({v_pr0:.2}d)"
    );

    let st_melee3_0 = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 2, 70, 35, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 3, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
    ]);
    let st_melee3_50 = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 1, 80, 50, 0),
        pack_mod(0, FAM_PCT_ES, 2, 70, 35, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 3, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
    ]);
    let (_, v_me0) = val.eval_state(&st_melee3_0, &meta_amu);
    let (_, v_me50) = val.eval_state(&st_melee3_50, &meta_amu);
    assert!(
        v_me50 > v_me0 + 8.0,
        "+3 Melee + 50 Spirit ({v_me50:.2}d) must exceed +3 Melee + 0 Spirit ({v_me0:.2}d)"
    );

    let st_minion3_0 = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 2, 70, 40, 0),
        pack_mod(1, FAM_MINION, 1, 75, 3, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
    ]);
    let st_minion3_50 = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 1, 80, 50, 0),
        pack_mod(0, FAM_PCT_ES, 2, 70, 40, 0),
        pack_mod(1, FAM_MINION, 1, 75, 3, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
    ]);
    let (_, v_mn0) = val.eval_state(&st_minion3_0, &meta_amu);
    let (_, v_mn50) = val.eval_state(&st_minion3_50, &meta_amu);
    assert!(
        v_mn50 > v_mn0 + 10.0,
        "+3 Minion + 50 Spirit ({v_mn50:.2}d) must exceed +3 Minion + 0 Spirit ({v_mn0:.2}d)"
    );

    // 5. Verify matching_comps returns stratum-appropriate listings
    let spell_comps = val.matching_comps(&st_spell3_sp50, &meta_solar, 3);
    assert!(!spell_comps.is_empty(), "must return +3 Spell comps");
    assert!(
        spell_comps.iter().all(|c| c.spell_skills == 3),
        "all +3 Spell matching_comps must carry spell_skills == 3"
    );
    assert!(
        spell_comps.iter().any(|c| c.proj_es >= 35.0),
        "closest comps for +3 Spell + 50 Spirit must include high-Spirit comps"
    );
    let spirit_comps = val.matching_comps(&st_spirit50_base, &meta_amu, 3);
    assert!(!spirit_comps.is_empty(), "must return 0-skill Spirit comps");
    assert!(
        spirit_comps
            .iter()
            .all(|c| c.spell_skills == 0 && c.minion_skills == 0 && c.proj_es >= 45.0),
        "all 50 Spirit base comps must be 0-skill with >=45 Spirit"
    );
}


#[test]
fn wave3b_ring_zero_floor_anchor_prevents_0d_collapse_and_endgame_ring_signals_fallback() {
    let mk_ring = |id: &str, base: &str, life: f64, res: f64, price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Ring {id}"),
        base_type: base.into(),
        ilvl: 82,
        sockets: 0,
        ms: 0,
        has_horror: false,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: 0.0,
        proj_es: life,
        ele_res: res,
        chaos_res: 0.0,
        int_attr: 0.0,
        rarity: 0.0,
        minion_skills: 0,
        spell_skills: 0,
        melee_skills: 0,
        proj_skills: 0,
        cast_speed: 0.0,
        atk_speed: 0.0,
        es_recharge: 0.0,
        crit_score: 0.0,
        more_spell_dmg: 0.0,
        flat_atk_dmg: 0.0,
        spirit: 0.0,
        quality: 0,
        eff_res_score: res,
        fractured: false,
        crafted: false,
        desecrated: false,
        corrupted: false,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.2}d"),
        indexed_utc: String::new(),
        key_stats: "+40% to Fire Resistance".into(),
        source_query: "rg_res_chaos".into(),
        ..Default::default()
    };
    // Standard Rings with proj_es = 0.0 (no Life/ES) must NOT be crushed to 0.00d by 150.0 Boots ES anchor!
    let val = LiveSurfaceValuator::from_listings(
        "Ring",
        vec![
            mk_ring("r1", "Topaz Ring", 0.0, 120.0, 0.25),
            mk_ring("r2", "Ruby Ring", 0.0, 130.0, 0.30),
            mk_ring("r3", "Sapphire Ring", 0.0, 140.0, 0.35),
            mk_ring("r4", "Prismatic Ring", 0.0, 145.0, 0.40),
        ],
    );
    let meta = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        ..ItemMeta::default()
    };
    let st_in_dist = CraftState::from_slice(&[
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 22, 0),
    ]);
    let (_, fair) = val
        .eval_state_checked(&st_in_dist, &meta)
        .expect("in-distribution 0-Life Resist Ring must evaluate live");
    assert!(
        fair >= 0.20,
        "0-Life Resist Ring must NOT collapse to 0.00d from Boots 150 ES anchor, got {fair:.3}d"
    );

    // 50% Catalyst Breach Ring or high-attack OOD Ring must signal None (fallback to GBDT!)
    let meta_cat50 = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        actual_quality: 50,
        quality: 50,
        ..ItemMeta::default()
    };
    assert!(
        val.eval_state_checked(&st_in_dist, &meta_cat50).is_none(),
        "50% Catalyst Breach Ring must signal fallback (None)"
    );
}


#[test]
fn jewellery_and_belt_minion_rarity_modeling_and_ood_fallback_never_crush_to_zero() {
    let count_stat_filters = |body: &serde_json::Value| -> usize {
        body["query"]["stats"]
            .as_array()
            .map(|groups| {
                groups
                    .iter()
                    .map(|g| g["filters"].as_array().map_or(0, |f| f.len()))
                    .sum()
            })
            .unwrap_or(0)
    };

    // 1. All Amulet, Belt, Ring query specs obey <= 4 unauth stat filter cap and include
    //    High-Rarity Amulet, Minion Belt, and Minion Crit / Gold Rarity Ring lanes.
    for spec in amulet_query_specs()
        .iter()
        .chain(belt_query_specs().iter())
        .chain(ring_query_specs().iter())
    {
        let n = count_stat_filters(&spec.body);
        assert!(
            n <= 4,
            "Query '{}' exceeds GGG unauth 4-filter cap (got {n})",
            spec.tag
        );
    }
    assert!(amulet_query_specs().iter().any(|s| s.tag == "a_gold_rarity_spirit"));
    assert!(belt_query_specs().iter().any(|s| s.tag == "bl_minion_splash"));
    assert!(belt_query_specs().iter().any(|s| s.tag == "bl_minion_life_aoe"));
    assert!(ring_query_specs().iter().any(|s| s.tag == "rg_minion_crit"));
    assert!(ring_query_specs().iter().any(|s| s.tag == "rg_minion_crit_res"));
    assert!(ring_query_specs().iter().any(|s| s.tag == "rg_gold_rarity_chaos"));

    // 2. Trade2 listing parser extracts Melee Splash (WITHOUT false has_horror!), Minion Life/AoE/Offering,
    //    Minion Crit Chance/Dmg, Minion All Ele Res, and Gold Amulet implicit + explicit Rarity.
    let minion_belt_json = serde_json::json!({
        "id": "mb1",
        "item": {
            "name": "Anarchy Lock",
            "baseType": "Wide Belt",
            "ilvl": 80,
            "corrupted": false,
            "implicitMods": ["28% increased Flask Charges gained", "Has 2 Charm Slots"],
            "explicitMods": [
                "Minions have 24% increased maximum Life",
                "Offering Skills have 40% increased Duration",
                "Minions have 19% increased Area of Effect"
            ],
            "craftedMods": ["Minions' Strikes have Melee Splash"]
        },
        "listing": { "indexed": "2026-12-22T00:00:00Z", "price": { "amount": 2.0, "currency": "divine" } }
    });
    let sl_belt = parse_trade2_surface_entry(&minion_belt_json, 28.0, 250.0, "bl_minion_splash")
        .expect("parse minion belt");
    assert!(!sl_belt.has_horror, "Melee Splash Belt MUST NOT set has_horror");
    assert!(sl_belt.has_minion_belt_mod(), "Minion Belt must enter Minion Belt stratum");
    assert!(sl_belt.more_spell_dmg >= 120.0, "full Minion score extracted, got {}", sl_belt.more_spell_dmg);
    assert!(sl_belt.proj_es >= 150.0, "proj_es includes Charm Slots + Minion score, got {}", sl_belt.proj_es);

    let minion_ring_json = serde_json::json!({
        "id": "mr1",
        "item": {
            "name": "Miracle Gyre",
            "baseType": "Prismatic Ring",
            "ilvl": 79,
            "corrupted": false,
            "implicitMods": ["+10% to all Elemental Resistances"],
            "explicitMods": [
                "+131 to maximum Mana",
                "+58 to maximum Life",
                "Adds 16 to 25 Cold damage to Attacks",
                "Minions have 34% increased Critical Hit Chance",
                "Minions have 21% increased Critical Damage Bonus"
            ],
            "desecratedMods": ["+13% to Cold and Chaos Resistances"]
        },
        "listing": { "indexed": "2026-12-22T00:00:00Z", "price": { "amount": 5.0, "currency": "divine" } }
    });
    let sl_ring = parse_trade2_surface_entry(&minion_ring_json, 28.0, 250.0, "rg_minion_crit")
        .expect("parse minion ring");
    assert!(sl_ring.has_minion_ring_mod(), "Minion Crit Ring must enter Minion Ring stratum");
    assert!(sl_ring.more_spell_dmg >= 120.0, "Minion Crit score extracted, got {}", sl_ring.more_spell_dmg);

    let gold_amu_json = serde_json::json!({
        "id": "ga1",
        "item": {
            "name": "Phoenix Medallion",
            "baseType": "Gold Amulet",
            "ilvl": 80,
            "corrupted": false,
            "implicitMods": ["13% increased Rarity of Items found"],
            "explicitMods": [
                "18% increased Rarity of Items found",
                "+42 to Spirit",
                "+38% to Fire Resistance",
                "11% increased Rarity of Items found",
                "+20% to Chaos Resistance"
            ]
        },
        "listing": { "indexed": "2026-12-22T00:00:00Z", "price": { "amount": 4.0, "currency": "divine" } }
    });
    let sl_amu = parse_trade2_surface_entry(&gold_amu_json, 28.0, 250.0, "a_gold_rarity_spirit")
        .expect("parse gold rarity amulet");
    assert_eq!(sl_amu.rarity, 42.0, "Gold Amulet implicit + P + S = 42% Rarity");
    assert_eq!(sl_amu.spirit, 42.0);
    assert_eq!(sl_amu.chaos_res, 20.0);

    // 3. Stale pre-warm surface (ONLY 1-ex spirit45 / bl_i82_base / cheap resist rings) MUST
    //    return `None` (clean GBDT fallback) instead of crushing our 4 real items to 0.00d / 0.17d!
    let pdb = poe2_craft_solver::Poe2Db::default();
    let phoenix_txt = concat!(
        "Item Class: Amulets\nRarity: Rare\nPhoenix Medallion\nGold Amulet\n--------\n",
        "Item Level: 80\n--------\n",
        "{ Implicit Modifier }\n13(12-20)% increased Rarity of Items found\n--------\n",
        "{ Prefix Modifier \"Hoarder's\" (Tier: 1) }\n18(16-19)% increased Rarity of Items found\n",
        "{ Prefix Modifier \"Girded\" (Tier: 2) }\n39(39-44)% increased Armour\n",
        "{ Prefix Modifier \"Viscountess'\" (Tier: 3) }\n+42(38-42) to Spirit\n",
        "{ Suffix Modifier \"of Magma\" (Tier: 2) }\n+38(36-40)% to Fire Resistance\n",
        "{ Suffix Modifier \"of Raiding\" (Tier: 2) }\n11(11-14)% increased Rarity of Items found\n",
        "{ Suffix Modifier \"of Exile\" (Tier: 2) }\n+20(20-23)% to Chaos Resistance\n",
    );
    let anarchy_txt = concat!(
        "Item Class: Belts\nRarity: Rare\nAnarchy Lock\nWide Belt\n--------\n",
        "Item Level: 80\n--------\n",
        "{ Implicit Modifier }\n28(20-30)% increased Flask Charges gained\n",
        "{ Implicit Modifier — Charm }\nHas 2(1-2) Charm Slots\n--------\n",
        "{ Prefix Modifier \"Renewing\" (Tier: 4) }\n22(17-22)% increased Flask Life Recovery rate\n",
        "{ Prefix Modifier \"Cerulean\" (Tier: 5) }\n+63(55-64) to maximum Mana\n",
        "{ Prefix Modifier \"Bolstering\" (Tier: 1) }\nMinions have 24(23-26)% increased maximum Life\n",
        "{ Suffix Modifier \"of Ceremony\" (Tier: 1) }\nOffering Skills have 40(36-45)% increased Duration\n",
        "{ Suffix Modifier \"of Storming\" (Tier: 1) }\nMinions have 19(17-20)% increased Area of Effect\n",
        "{ Crafted Suffix Modifier \"of Ravaging\" (Tier: 1) }\nMinions' Strikes have Melee Splash — Unscalable Value\n",
    );
    let miracle_txt = concat!(
        "Item Class: Rings\nRarity: Rare\nMiracle Gyre\nPrismatic Ring\n--------\n",
        "Quality (Minion Modifiers): +20% (augmented)\n--------\nItem Level: 79\n--------\n",
        "{ Implicit Modifier }\n+10(7-10)% to all Elemental Resistances\n--------\n",
        "{ Prefix Modifier \"Mazarine\" (Tier: 3) }\n+131(125-149) to maximum Mana\n",
        "{ Prefix Modifier \"Stalwart\" (Tier: 5) }\n+58(40-59) to maximum Life\n",
        "{ Prefix Modifier \"Polar\" (Tier: 2) }\nAdds 16(16-20) to 25(25-31) Cold damage to Attacks\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) }\nMinions have 34(29-36)% increased Critical Hit Chance\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) }\nMinions have 21(21-25)% increased Critical Damage Bonus\n",
        "{ Desecrated Suffix Modifier \"of Kurgal\" (Tier: 1) }\n+13(13-17)% to Cold and Chaos Resistances\n",
    );
    let loath_txt = concat!(
        "Item Class: Rings\nRarity: Rare\nLoath Turn\nGold Ring\n--------\n",
        "Quality (Minion Modifiers): +18% (augmented)\n--------\nItem Level: 78\n--------\n",
        "{ Implicit Modifier }\n12(6-15)% increased Rarity of Items found\n--------\n",
        "{ Prefix Modifier \"Hoarder's\" (Tier: 1) }\n18(16-19)% increased Rarity of Items found\n",
        "{ Prefix Modifier \"Tempered\" (Tier: 2) }\nAdds 15(10-15) to 19(18-26) Physical Damage to Attacks\n",
        "{ Prefix Modifier \"Chalybeous\" (Tier: 4) }\n+107(105-124) to maximum Mana\n",
        "{ Suffix Modifier \"of Adaptation\" (Tier: 1) }\nMinions have +25(23-25)% to all Elemental Resistances\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) }\nMinions have 25(21-25)% increased Critical Damage Bonus\n",
        "{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 1) }\n+17(13-17)% to Lightning and Chaos Resistances\n",
    );

    let (st_ph, meta_ph) =
        poe2_craft_solver::state_from_parsed(&poe2_craft_solver::parse_poe2_item(phoenix_txt, &pdb).unwrap());
    let (st_an, meta_an) =
        poe2_craft_solver::state_from_parsed(&poe2_craft_solver::parse_poe2_item(anarchy_txt, &pdb).unwrap());
    let (st_mi, meta_mi) =
        poe2_craft_solver::state_from_parsed(&poe2_craft_solver::parse_poe2_item(miracle_txt, &pdb).unwrap());
    let (st_lo, meta_lo) =
        poe2_craft_solver::state_from_parsed(&poe2_craft_solver::parse_poe2_item(loath_txt, &pdb).unwrap());

    let stale_amu = LiveSurfaceValuator::from_listings(
        "Amulet",
        (0..5)
            .map(|i| SurfaceListing {
                id: format!("sp{i}"),
                name: "Junk Spirit".into(),
                base_type: "Solar Amulet".into(),
                ilvl: 80,
                sockets: 0,
                ms: 0,
                has_horror: false,
                has_cbf: false,
                has_chill_imm: false,
                has_cb_imm: false,
                has_grenade: false,
                listed_es: 0.0,
                proj_es: 45.0,
                ele_res: 20.0,
                chaos_res: 0.0,
                int_attr: 0.0,
                rarity: 0.0,
                minion_skills: 0,
                spell_skills: 0,
                melee_skills: 0,
                proj_skills: 0,
                cast_speed: 0.0,
                atk_speed: 0.0,
                es_recharge: 0.0,
                crit_score: 0.0,
                more_spell_dmg: 0.0,
                flat_atk_dmg: 0.0,
                spirit: 45.0,
                quality: 0,
                eff_res_score: 20.0,
                fractured: false,
                crafted: false,
                desecrated: false,
                corrupted: false,
                price_amount: 1.0,
                price_currency: "exalted".into(),
                price_div: 0.003,
                price_label: "1ex".into(),
                indexed_utc: String::new(),
                key_stats: "+45 Spirit".into(),
                source_query: "a_spirit45".into(),
                ..Default::default()
            })
            .collect(),
    );
    assert_eq!(
        stale_amu.eval_state_checked(&st_ph, &meta_ph),
        None,
        "Phoenix Medallion (42% Rarity + 42 Spirit) must return None on stale 1-ex spirit45 surface (never 0.00d!)"
    );

    let stale_belt = LiveSurfaceValuator::from_listings(
        "Belt",
        (0..5)
            .map(|i| SurfaceListing {
                id: format!("bl{i}"),
                name: "White Base".into(),
                base_type: "Wide Belt".into(),
                ilvl: 82,
                sockets: 0,
                ms: 0,
                has_horror: false,
                has_cbf: false,
                has_chill_imm: false,
                has_cb_imm: false,
                has_grenade: false,
                listed_es: 0.0,
                proj_es: 80.0,
                ele_res: 0.0,
                chaos_res: 0.0,
                int_attr: 0.0,
                rarity: 0.0,
                minion_skills: 0,
                spell_skills: 0,
                melee_skills: 0,
                proj_skills: 0,
                cast_speed: 0.0,
                atk_speed: 0.0,
                es_recharge: 0.0,
                crit_score: 0.0,
                more_spell_dmg: 0.0,
                flat_atk_dmg: 0.0,
                spirit: 0.0,
                quality: 0,
                eff_res_score: 0.0,
                fractured: false,
                crafted: false,
                desecrated: false,
                corrupted: false,
                price_amount: 1.0,
                price_currency: "exalted".into(),
                price_div: 0.003,
                price_label: "1ex".into(),
                indexed_utc: String::new(),
                key_stats: "Wide Belt".into(),
                source_query: "bl_i82_base".into(),
                ..Default::default()
            })
            .collect(),
    );
    assert_eq!(
        stale_belt.eval_state_checked(&st_an, &meta_an),
        None,
        "Anarchy Lock (Minion Belt) must return None on stale non-minion belt surface (never 0.00d!)"
    );

    let stale_ring = LiveSurfaceValuator::from_listings(
        "Ring",
        (0..5)
            .map(|i| SurfaceListing {
                id: format!("rg{i}"),
                name: "Res Ring".into(),
                base_type: "Gold Ring".into(),
                ilvl: 79,
                sockets: 0,
                ms: 0,
                has_horror: false,
                has_cbf: false,
                has_chill_imm: false,
                has_cb_imm: false,
                has_grenade: false,
                listed_es: 0.0,
                proj_es: 50.0,
                ele_res: 90.0,
                chaos_res: 18.0,
                int_attr: 0.0,
                rarity: 0.0,
                minion_skills: 0,
                spell_skills: 0,
                melee_skills: 0,
                proj_skills: 0,
                cast_speed: 0.0,
                atk_speed: 0.0,
                es_recharge: 0.0,
                crit_score: 0.0,
                more_spell_dmg: 0.0,
                flat_atk_dmg: 0.0,
                spirit: 0.0,
                quality: 0,
                eff_res_score: 123.0,
                fractured: false,
                crafted: false,
                desecrated: false,
                corrupted: false,
                price_amount: 10.0,
                price_currency: "chaos".into(),
                price_div: 0.35,
                price_label: "10c".into(),
                indexed_utc: String::new(),
                key_stats: "+90% Ele Res +18% Chaos".into(),
                source_query: "rg_res_chaos".into(),
                ..Default::default()
            })
            .collect(),
    );
    assert_eq!(
        stale_ring.eval_state_checked(&st_mi, &meta_mi),
        None,
        "Miracle Gyre (Minion Crit Ring) must return None on stale non-minion ring surface (never 0.17d!)"
    );
    assert_eq!(
        stale_ring.eval_state_checked(&st_lo, &meta_lo),
        None,
        "Loath Turn (Minion Res+Crit Gold Ring) must return None on stale non-minion ring surface (never 0.23d!)"
    );

    // 4. Once warmed with the new archetype queries, each slot prices accurately off live comps!
    let warm_amu = LiveSurfaceValuator::from_listings(
        "Amulet",
        (0..4)
            .map(|i| {
                let mut l = sl_amu.clone();
                l.id = format!("ga{i}");
                l.price_div = 3.0 + (i as f64) * 0.5;
                l
            })
            .collect(),
    );
    let (_, ph_fair) = warm_amu
        .eval_state_checked(&st_ph, &meta_ph)
        .expect("Phoenix Medallion prices cleanly on warmed Gold Rarity+Spirit surface");
    assert!(ph_fair >= 2.5, "Phoenix Medallion fair={ph_fair}d");

    let warm_belt = LiveSurfaceValuator::from_listings(
        "Belt",
        (0..4)
            .map(|i| {
                let mut l = sl_belt.clone();
                l.id = format!("mb{i}");
                l.price_div = 1.5 + (i as f64) * 0.3;
                l
            })
            .collect(),
    );
    let (_, an_fair) = warm_belt
        .eval_state_checked(&st_an, &meta_an)
        .expect("Anarchy Lock prices cleanly on warmed Minion Belt surface");
    assert!(an_fair >= 1.2, "Anarchy Lock fair={an_fair}d");

    let warm_ring = LiveSurfaceValuator::from_listings(
        "Ring",
        (0..4)
            .map(|i| {
                let mut l = sl_ring.clone();
                l.id = format!("mr{i}");
                l.price_div = 4.0 + (i as f64) * 0.5;
                l
            })
            .collect(),
    );
    let (_, mi_fair) = warm_ring
        .eval_state_checked(&st_mi, &meta_mi)
        .expect("Miracle Gyre prices cleanly on warmed Minion Crit Ring surface");
    assert!(mi_fair >= 3.0, "Miracle Gyre fair={mi_fair}d");
}


#[test]
fn minion_ring_miracle_gyre_never_prefers_swift_alloy_over_sell_as_is() {
    let pdb = poe2_craft_solver::Poe2Db::load_from_str(
        r#"{
          "Ring": {
            "prefix": [
              {
                "family": "IncreasedMana",
                "tags": ["mana"],
                "tiers": [
                  {"ilvl": 68, "weight": 1000, "str": "+(125-149) to maximum Mana"}
                ]
              },
              {
                "family": "IncreasedLife",
                "tags": ["life"],
                "tiers": [
                  {"ilvl": 44, "weight": 1000, "str": "+(40-59) to maximum Life"}
                ]
              },
              {
                "family": "AddedColdDamage",
                "tags": ["damage", "elemental", "cold", "attack"],
                "tiers": [
                  {"ilvl": 68, "weight": 1000, "str": "Adds (16-20) to (25-31) Cold damage to Attacks"}
                ]
              }
            ],
            "suffix": [
              {
                "family": "MinionCriticalStrikeChance",
                "tags": ["minion", "critical"],
                "tiers": [
                  {"ilvl": 70, "weight": 600, "str": "Minions have (29-36)% increased Critical Hit Chance"}
                ]
              },
              {
                "family": "MinionCriticalStrikeMultiplier",
                "tags": ["minion", "critical"],
                "tiers": [
                  {"ilvl": 70, "weight": 600, "str": "Minions have (18-22)% increased Critical Damage Bonus"}
                ]
              },
              {
                "family": "ColdAndChaosResistance",
                "tags": ["elemental", "cold", "chaos", "resistance"],
                "tiers": [
                  {"ilvl": 65, "weight": 500, "str": "+(12-15)% to Cold and Chaos Resistances"}
                ]
              },
              {
                "family": "IncreasedAttackSpeed",
                "tags": ["attack", "speed"],
                "tiers": [
                  {"ilvl": 60, "weight": 800, "str": "(7-9)% increased Attack Speed"}
                ]
              }
            ],
            "perfect_essence": [
              {
                "gen": "Suffix",
                "ilvl": 65,
                "name": "Swift Alloy",
                "family": "IncreasedAttackSpeed",
                "is_alloy": true,
                "tags": ["attack", "speed"],
                "str": "(7-9)% increased Attack Speed"
              }
            ]
          }
        }"#,
    )
    .expect("valid synthetic Ring poe2db");

    let mk_minion_ring = |id: &str, m_crit_c: u32, m_crit_d: u32, res_line: &str, price: f64| {
        let mut explicit = vec![
            "+110 to maximum Mana".to_string(),
            "+50 to maximum Life".to_string(),
            format!("Minions have {m_crit_c}% increased Critical Hit Chance"),
        ];
        if m_crit_d > 0 {
            explicit.push(format!("Minions have {m_crit_d}% increased Critical Damage Bonus"));
        }
        if !res_line.is_empty() {
            explicit.push(res_line.to_string());
        }
        let j = serde_json::json!({
            "id": id,
            "item": {
                "name": format!("Minion Ring {id}"),
                "baseType": "Prismatic Ring",
                "ilvl": 79,
                "corrupted": false,
                "implicitMods": ["+10% to all Elemental Resistances"],
                "explicitMods": explicit
            },
            "listing": { "indexed": "2026-12-23T00:00:00Z", "price": { "amount": price, "currency": "divine" } }
        });
        parse_trade2_surface_entry(&j, 28.0, 250.0, "rg_minion_crit").expect("parse comp")
    };

    let listings = vec![
        mk_minion_ring("mc1", 28, 0, "+12% to Cold Resistance", 1.2),
        mk_minion_ring("mc2", 30, 14, "+15% to Fire Resistance", 2.8),
        mk_minion_ring("mc3", 32, 18, "+12% to Chaos Resistance", 4.5),
        mk_minion_ring("mc4", 34, 20, "+14% to Cold and Chaos Resistances", 6.5),
        mk_minion_ring("mc5", 35, 21, "+15% to Cold and Chaos Resistances", 8.0),
    ];
    let valuator = LiveSurfaceValuator::from_listings("Ring", listings);

    // Verify compute_ring_suffix_score does NOT reward player atk_speed or flat_atk_dmg on Minion Rings
    let s_with_atk = compute_ring_suffix_score(
        40.0, 13.0, 0.0, 0.0, 25.0, 58.0, 131.0, 0.0, 8.0, 0.0, 130.0,
    );
    let s_no_atk = compute_ring_suffix_score(
        40.0, 13.0, 0.0, 0.0, 0.0, 58.0, 131.0, 0.0, 0.0, 0.0, 130.0,
    );
    assert!(
        (s_with_atk - s_no_atk).abs() < 1e-9,
        "Minion Ring suffix score must ignore player atk_speed/flat_atk_dmg (with={s_with_atk}, without={s_no_atk})"
    );

    let miracle_gyre = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Miracle Gyre\n",
        "Prismatic Ring\n",
        "--------\n",
        "Quality (Minion Modifiers): +20% (augmented)\n",
        "--------\n",
        "Item Level: 79\n",
        "--------\n",
        "{ Implicit Modifier }\n",
        "+10(7-10)% to all Elemental Resistances\n",
        "--------\n",
        "{ Prefix Modifier \"Mazarine\" (Tier: 3) }\n",
        "+131(125-149) to maximum Mana\n",
        "{ Prefix Modifier \"Stalwart\" (Tier: 5) }\n",
        "+58(40-59) to maximum Life\n",
        "{ Prefix Modifier \"Polar\" (Tier: 2) }\n",
        "Adds 16(16-20) to 25(25-31) Cold damage to Attacks\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) }\n",
        "Minions have 34(29-36)% increased Critical Hit Chance\n",
        "{ Suffix Modifier \"of Destruction\" (Tier: 1) }\n",
        "Minions have 21(18-22)% increased Critical Damage Bonus\n",
        "{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 1) }\n",
        "+13(12-15)% to Cold and Chaos Resistances\n",
    );

    // Verify Miracle Gyre stays anchored on the Minion Ring surface (not OOD/None)
    let parsed = poe2_craft_solver::parse_poe2_item(miracle_gyre, &pdb)
        .expect("parse Miracle Gyre");
    let (st, meta) = poe2_craft_solver::state_from_parsed(&parsed);
    let anchored = valuator.eval_state_checked(&st, &meta);
    assert!(
        anchored.is_some(),
        "Double-T1 Minion Crit Ring Miracle Gyre must stay anchored on Minion Ring surface (widened OOD guard)"
    );

    // Solve Miracle Gyre: Swift Alloy must NEVER beat Sell As-Is!
    let prices = poe2_craft_solver::SolverPrices::test_fixture()
        .with_price("Swift Alloy", 1.0);
    let mut engine = poe2_craft_solver::CraftSolverEngine::from_parts(None, pdb, prices);
    let report = engine
        .solve_item_with_valuator(miracle_gyre, 2, &valuator)
        .expect("solve Miracle Gyre");

    if let Some(swift_mv) = report
        .ranked_lines
        .iter()
        .find(|m| m.action.contains("Swift Alloy") || m.short_name.contains("Swift Alloy"))
    {
        assert!(
            swift_mv.ev_d <= report.current_value_d + 1e-6,
            "Swift Alloy (ev={:.2}d, gain={:+.2}d) must NEVER beat Sell As-Is ({:.2}d) on Miracle Gyre!",
            swift_mv.ev_d,
            swift_mv.gain_d,
            report.current_value_d
        );
    }
    let top = report.ranked_lines.first().expect("must have #1 move");
    assert!(
        !top.action.contains("Swift Alloy") && !top.short_name.contains("Swift Alloy"),
        "#1 move on Miracle Gyre must NEVER be Swift Alloy, got: {} (ev={:.2}d vs as-is={:.2}d)",
        top.action,
        top.ev_d,
        report.current_value_d
    );
}


#[test]
fn wave_b2_ring_minion_breach_q40_rithva_liege_and_amethyst_life_es() {
    // 1. Ring query specs include new Minion Crit+Rarity, Breach Q40, Rithva, Amethyst specs (<=4 filters each)
    let specs = ring_query_specs();
    for tag in [
        "rg_minion_crit_rarity",
        "rg_minion_breach_q40",
        "rg_rithva_reseff",
        "rg_amethyst_life_es",
    ] {
        assert!(
            specs.iter().any(|s| s.tag == tag),
            "ring_query_specs must include '{tag}'"
        );
    }
    for s in &specs {
        let cnt: usize = s.body["query"]["stats"]
            .as_array()
            .map(|gs| gs.iter().map(|g| g["filters"].as_array().map_or(0, |f| f.len())).sum())
            .unwrap_or(0);
        assert!(cnt <= 4, "Ring query '{}' exceeds 4-filter cap (got {cnt})", s.tag);
    }

    // 2. Parser extracts +20% Max Quality, Quality (Minion Modifiers), Rithva ResEff, Minion Crit/Dmg, indexed_utc_secs
    let breach_q40_json = serde_json::json!({
        "id": "rbq1",
        "item": {
            "name": "Storm Loop",
            "baseType": "Prismatic Ring",
            "ilvl": 81,
            "corrupted": false,
            "properties": [
                { "name": "Quality (Minion Modifiers)", "values": [["+40%", 1]] }
            ],
            "implicitMods": ["+10% to all Elemental Resistances"],
            "explicitMods": [
                "Minions have 36% increased Critical Hit Chance",
                "Minions have 26% increased Critical Damage Bonus",
                "16% increased Rarity of Items found"
            ],
            "craftedMods": ["+20% to Maximum Quality"],
            "desecratedMods": ["Minions deal 22% increased Damage if you've Hit Recently"]
        },
        "listing": { "indexed": "2026-12-23T08:00:00Z", "price": { "amount": 18.0, "currency": "divine" } }
    });
    let sl_bq = parse_trade2_surface_entry(&breach_q40_json, 28.0, 250.0, "rg_minion_breach_q40")
        .expect("parse Breach Q40 Minion Ring");
    assert!(sl_bq.has_max_quality_20);
    assert!(sl_bq.quality_is_minion);
    assert_eq!(sl_bq.quality, 40);
    assert!(sl_bq.minion_score >= 150.0, "minion_score={}", sl_bq.minion_score);
    assert!(sl_bq.indexed_utc_secs.is_some());

    let rithva_json = serde_json::json!({
        "id": "rr1",
        "item": {
            "name": "Chimeric Twirl",
            "baseType": "Amethyst Ring",
            "ilvl": 82,
            "corrupted": false,
            "implicitMods": ["+13% to Chaos Resistance"],
            "explicitMods": ["+95 to maximum Life", "+52 to maximum Energy Shield", "+40% to Fire Resistance"],
            "fracturedMods": ["8% increased Reservation Efficiency of Skills"]
        },
        "listing": { "indexed": "2026-12-23T08:00:00Z", "price": { "amount": 12.0, "currency": "divine" } }
    });
    let sl_ri = parse_trade2_surface_entry(&rithva_json, 28.0, 250.0, "rg_rithva_reseff")
        .expect("parse Rithva Ring");
    assert!(sl_ri.rithva_reseff >= 8.0);
    assert!(sl_ri.has_rithva_mod());
    assert_eq!(sl_ri.max_life, 95.0);
    assert_eq!(sl_ri.flat_es, 52.0);
    assert_eq!(sl_ri.chaos_res, 13.0);

    // 3. Dynamic rollout `extract_state_stats` recognizes Essence of the Breach, Omen of the Liege, & Rithva!
    let meta_ring = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        actual_quality: 20,
        quality: 20,
        ..ItemMeta::default()
    };
    let base_st = CraftState::from_slice(&[
        pack_mod(1, FAM_CRIT_CHANCE, 1, 70, 6, 0), // 30% Minion Crit Chance (0.2x)
        pack_mod(1, FAM_CRIT_MULTI, 1, 70, 5, 0),  // 25% Minion Crit Multi (0.2x)
    ]);
    let s_base = LiveSurfaceValuator::extract_state_stats(&base_st, &meta_ring);
    assert!(
        s_base.minion_score >= 120.0,
        "rollout Minion Crit tokens on Ring must dynamically compute minion_score, got {}",
        s_base.minion_score
    );

    let with_liege = CraftState::from_slice(&[
        pack_mod(0, FAM_BOW_PROJ_DMG, 1, 65, 7, FLG_DESEC), // 20% Minion Dmg if Hit Recently (0.35x)
        pack_mod(1, FAM_CRIT_CHANCE, 1, 70, 6, 0),
        pack_mod(1, FAM_CRIT_MULTI, 1, 70, 5, 0),
    ]);
    let s_liege = LiveSurfaceValuator::extract_state_stats(&with_liege, &meta_ring);
    assert!(
        s_liege.minion_score > s_base.minion_score + 20.0,
        "Omen of the Liege rollout must increase minion_score: {} vs {}",
        s_liege.minion_score,
        s_base.minion_score
    );

    let with_breach_ess = CraftState::from_slice(&[
        pack_mod(0, FAM_CRAFTED_CHASE, 1, 1, 20, FLG_CRAFTED), // +20% to Maximum Quality
        pack_mod(1, FAM_CRIT_CHANCE, 1, 70, 6, 0),
        pack_mod(1, FAM_CRIT_MULTI, 1, 70, 5, 0),
    ]);
    let s_breach = LiveSurfaceValuator::extract_state_stats(&with_breach_ess, &meta_ring);
    assert!(s_breach.has_max_quality_20);
    assert_eq!(s_breach.eff_quality, 40);
    assert!(
        s_breach.minion_score > s_base.minion_score + 15.0,
        "Essence of the Breach rollout must scale Q40 minion_score: {} vs {}",
        s_breach.minion_score,
        s_base.minion_score
    );

    let with_rithva = CraftState::from_slice(&[
        pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC), // Rithva Reservation Efficiency
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
    ]);
    let s_rithva = LiveSurfaceValuator::extract_state_stats(&with_rithva, &meta_ring);
    assert!(s_rithva.rithva_reseff >= 7.0);

    // 4. `05_ring` (Amethyst Ring + T1 Life + T1 ES + High Ele Res) NEVER collapses to 0.02d vs 4ex Gold Rings!
    let gold_junk: Vec<SurfaceListing> = (0..6)
        .map(|i| SurfaceListing {
            id: format!("g{i}"),
            name: format!("Gold Junk {i}"),
            base_type: "Gold Ring".into(),
            ilvl: 78,
            rarity: 35.0,
            ele_res: 65.0,
            max_life: 0.0,
            flat_es: 0.0,
            proj_es: 56.0,
            eff_res_score: 130.0,
            price_div: 0.016,
            price_label: "4ex".into(),
            source_query: "rg_rarity_res".into(),
            ..Default::default()
        })
        .collect();
    let val_gold_only = LiveSurfaceValuator::from_listings("Ring", gold_junk.clone());
    let mut meta_amethyst = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        ..ItemMeta::default()
    };
    meta_amethyst.extra_bonus[10] = 13.0; // Amethyst Ring +13% Chaos Res implicit
    let st_05_ring = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 80, 105, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 80, 56, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 43, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 41, 0),
    ]);
    assert!(
        val_gold_only.eval_state_checked(&st_05_ring, &meta_amethyst).is_none(),
        "05_ring (Amethyst T1 Life + T1 ES + High Ele Res) must NOT collapse to 0.02d on 4ex Gold-Ring-only surface"
    );

    // With Amethyst Life+ES comps present alongside 4ex Gold Rings, 05_ring prices cleanly at Amethyst value!
    let mut mixed_rings = gold_junk;
    for i in 0..4 {
        mixed_rings.push(SurfaceListing {
            id: format!("am{i}"),
            name: format!("Amethyst Life ES {i}"),
            base_type: "Amethyst Ring".into(),
            ilvl: 82,
            max_life: 95.0 + (i as f64) * 4.0,
            flat_es: 48.0 + (i as f64) * 3.0,
            ele_res: 80.0,
            chaos_res: 13.0,
            proj_es: 120.0 + (i as f64) * 5.0,
            eff_res_score: 140.0 + (i as f64) * 4.0,
            price_div: 3.5 + (i as f64) * 0.5,
            price_label: format!("{:.1}d", 3.5 + (i as f64) * 0.5),
            source_query: "rg_amethyst_life_es".into(),
            ..Default::default()
        });
    }
    let val_mixed = LiveSurfaceValuator::from_listings("Ring", mixed_rings);
    let (_, am_fair) = val_mixed
        .eval_state_checked(&st_05_ring, &meta_amethyst)
        .expect("05_ring evaluates cleanly when Amethyst Life+ES comps exist");
    assert!(
        am_fair >= 2.8,
        "05_ring must price near Amethyst Life+ES comps (~3.5-5d), not dragged down by 4ex Gold Rings: got {am_fair:.2}d"
    );
}


#[test]
fn wave_b2_belt_chaos_res_separation_void_flux_positive_ev_and_sevira() {
    // 1. Belt query specs include Sevira RingBonuses and obey <=4 stat filter cap
    let specs = belt_query_specs();
    assert!(specs.iter().any(|s| s.tag == "bl_sevira_ring"));
    for s in &specs {
        let cnt: usize = s.body["query"]["stats"]
            .as_array()
            .map(|gs| gs.iter().map(|g| g["filters"].as_array().map_or(0, |f| f.len())).sum())
            .unwrap_or(0);
        assert!(cnt <= 4, "Belt query '{}' exceeds 4-filter cap (got {cnt})", s.tag);
    }

    // 2. Void Flux (`43% Fire Res` -> `25% Chaos Res`) produces clear POSITIVE delta on Belt surface!
    let mut belt_listings = Vec::new();
    // 0% Chaos Res Life+EleRes belts (`bl_life_res`): ~0.25-0.35d
    for i in 0..5 {
        belt_listings.push(SurfaceListing {
            id: format!("no_ch_{i}"),
            name: format!("Ele Belt {i}"),
            base_type: "Heavy Belt".into(),
            ilvl: 82,
            max_life: 135.0,
            charm_slots: 2,
            ele_res: 115.0 + (i as f64) * 4.0,
            chaos_res: 0.0,
            proj_es: 215.0,
            eff_res_score: 180.0,
            price_div: 0.25 + (i as f64) * 0.03,
            source_query: "bl_life_res".into(),
            ..Default::default()
        });
    }
    // T1 Chaos Res + Life + EleRes belts (`bl_life_res_chaos`): ~2.0-2.6d
    for i in 0..5 {
        belt_listings.push(SurfaceListing {
            id: format!("with_ch_{i}"),
            name: format!("Chaos Belt {i}"),
            base_type: "Heavy Belt".into(),
            ilvl: 82,
            max_life: 135.0,
            charm_slots: 2,
            ele_res: 78.0 + (i as f64) * 3.0,
            chaos_res: 22.0 + (i as f64),
            proj_es: 215.0,
            eff_res_score: 195.0,
            price_div: 2.0 + (i as f64) * 0.15,
            source_query: "bl_life_res_chaos".into(),
            ..Default::default()
        });
    }
    let val = LiveSurfaceValuator::from_listings("Belt", belt_listings);
    let meta = ItemMeta {
        slot_id: SLOT_BELT,
        ilvl: 82,
        charm_slots: 2,
        ..ItemMeta::default()
    };
    // Before Void Flux: 135 Life + 3x Ele Res (0% Chaos)
    let st_before = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 80, 135, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 39, 0),
    ]);
    // After Void Flux: 135 Life + 2x Ele Res + T1 25% Chaos Res
    let st_after = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 80, 135, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 25, 0),
    ]);
    let (_, before_fair) = val.eval_state_checked(&st_before, &meta).expect("before Belt");
    let (_, after_fair) = val.eval_state_checked(&st_after, &meta).expect("after Belt");
    assert!(
        after_fair - before_fair >= 1.2,
        "Void Flux (Ele -> T1 Chaos Res) on Belt must yield strong positive EV (not -0.07d!): before={before_fair:.2}d, after={after_fair:.2}d"
    );

    // 3. Sevira Bloodmark Belt parsing & stratification
    let sevira_json = serde_json::json!({
        "id": "sev1",
        "item": {
            "name": "Vampire Buckle",
            "baseType": "Utility Belt",
            "ilvl": 82,
            "corrupted": false,
            "explicitMods": ["+120 to maximum Life", "+40% to Fire Resistance"],
            "fracturedMods": ["18% increased bonuses gained from left Equipped Ring"]
        },
        "listing": { "indexed": "2026-12-23T06:00:00Z", "price": { "amount": 9.0, "currency": "divine" } }
    });
    let sl_sev = parse_trade2_surface_entry(&sevira_json, 28.0, 250.0, "bl_sevira_ring")
        .expect("parse Sevira Belt");
    assert!(sl_sev.has_sevira);
    assert!(sl_sev.has_sevira_belt_mod());
}


#[test]
fn wave_d_storm_loop_dual_t1_minion_crit_rarity_ring_differentiation() {
    use poe2_craft_solver::state::{FAM_DEAD_P, FAM_DEAD_S};
    // 1. ring_query_specs must include high-tier dual-T1 minion crit query and stay <= 4 stat filters
    let specs = ring_query_specs();
    let t1_spec = specs
        .iter()
        .find(|s| s.tag == "rg_minion_t1_crit")
        .expect("ring_query_specs must include rg_minion_t1_crit");
    let stat_count: usize = t1_spec.body["query"]["stats"]
        .as_array()
        .map(|groups| {
            groups
                .iter()
                .map(|g| g["filters"].as_array().map_or(0, Vec::len))
                .sum()
        })
        .unwrap_or(0);
    assert!(
        stat_count <= 4,
        "rg_minion_t1_crit must stay <= 4 unauth stat filters, got {stat_count}"
    );

    // 2. Construct Storm Loop (Emerald Ring, i80):
    //    T1 Minion Crit Chance 44% (stored 0.2x = 9), T1 Minion Crit Dmg 30% (stored 0.2x = 6),
    //    T1 Rarity 17%, Desec Amanamu Minion Dmg 16% (stored 0.35x = 6)
    let st_storm_loop = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_RARITY, 1, 47, 17, 0),
        pack_mod(0, FAM_BOW_PROJ_DMG, 1, 65, 6, FLG_DESEC),
        pack_mod(0, FAM_DEAD_P, 1, 70, 0, 0),
        pack_mod(1, FAM_CRIT_CHANCE, 1, 76, 9, 0),
        pack_mod(1, FAM_CRIT_MULTI, 1, 78, 6, 0),
        pack_mod(1, FAM_DEAD_S, 1, 72, 0, 0),
    ]);
    let meta_storm = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 80,
        ..ItemMeta::default()
    };

    // 3. Surface with ONLY T3/low-tier 1c..10c minion rings (zero dual-T1 crit comps) -> MUST return None (OOD -> Ring GBDT), NEVER 5c!
    let low_tier_listings: Vec<SurfaceListing> = (0..6)
        .map(|i| SurfaceListing {
            id: format!("low_m_{i}"),
            base_type: "Sapphire Ring".into(),
            ilvl: 78,
            minion_score: 145.0 + (i as f64) * 8.0,
            rarity: 14.0,
            proj_es: 155.0 + (i as f64) * 6.0,
            eff_res_score: 185.0 + (i as f64) * 6.0,
            price_div: 0.12 + (i as f64) * 0.03,
            source_query: "rg_minion_crit_rarity".into(),
            key_stats: "i78 · Minions have 27% increased Critical Hit Chance · Minions have 20% increased Critical Damage Bonus · 14% increased Rarity".into(),
            ..Default::default()
        })
        .collect();
    let val_low_only = LiveSurfaceValuator::from_listings("Ring", low_tier_listings.clone());
    assert!(
        val_low_only
            .eval_state_checked(&st_storm_loop, &meta_storm)
            .is_none(),
        "Storm Loop (dual-T1 Minion Crit + Rarity + Minion Dmg) MUST return None when Ring surface has < 3 dual-T1 crit comps (never collapse to 5c!)"
    );

    // 4. Surface WITH dual-T1 Minion Crit + Rarity comps at 42..55d alongside the 5c T3 rings -> MUST price in the 40d+ tier!
    let mut mixed_listings = low_tier_listings;
    for (i, price) in [42.0, 45.0, 48.0, 52.0].iter().enumerate() {
        mixed_listings.push(SurfaceListing {
            id: format!("t1_m_{i}"),
            base_type: "Emerald Ring".into(),
            ilvl: 80,
            minion_score: 205.0,
            minion_crit_chance: 42.0 + (i as f64),
            minion_crit_damage: 28.0 + (i as f64) * 0.5,
            minion_dmg: 0.0,
            rarity: 17.0,
            proj_es: 210.0,
            eff_res_score: 230.0,
            price_div: *price,
            source_query: "rg_minion_t1_crit".into(),
            key_stats: "i80 · Minions have 43% increased Critical Hit Chance · Minions have 29% increased Critical Damage Bonus · Minions deal 18% increased Damage if you've Hit Recently".into(),
            ..Default::default()
        });
    }
    let val_mixed = LiveSurfaceValuator::from_listings("Ring", mixed_listings);
    let (_, fair_mixed) = val_mixed
        .eval_state_checked(&st_storm_loop, &meta_storm)
        .expect("Storm Loop should evaluate on populated dual-T1 Ring surface");
    assert!(
        fair_mixed >= 35.0,
        "Storm Loop against 42..52d dual-T1 comps must price >= 35d (not dragged down by 5c T3 rings!), got {fair_mixed:.2}d"
    );
}


#[test]
fn wave_g2_breach_ring_q60_amulet_catalyst_str_gloves_and_fetch_budget() {
    use crate::live_comps::{Trade2RateLimitState, load_trade2_rate_limit, save_trade2_rate_limit};
    use crate::live_surface::rate_limit::{
        UNAUTH_FETCH_MAX_PER_WINDOW, UNAUTH_FETCH_SOFT_PACE_MS, UNAUTH_FETCH_SOFT_THRESHOLD,
        wait_for_fetch_rate_limit_with_max,
    };
    use crate::live_surface::types::now_epoch_millis;
    use poe2_craft_solver::state::{
        FAM_ATK_SPEED, FAM_CRAFTED_CHASE, FAM_DEAD_P, FAM_FLAT_ATK, FAM_GOOD_CHAOS_RES,
        FAM_GOOD_INT, FAM_GOOD_LIFE, FAM_GOOD_RES_T1, FAM_HORROR, FAM_MELEE_LVL, SLOT_AMULET,
        SLOT_GLOVES,
    };

    // 1. Fix 3a: parse.rs decouples `has_max_quality_20` from native Breach Ring
    let native_breach_json = serde_json::json!({
        "id": "br_native",
        "listing": { "price": { "amount": 2.0, "currency": "divine" } },
        "item": {
            "baseType": "Breach Ring",
            "ilvl": 82,
            "implicitMods": ["Maximum Quality is 40%"],
            "explicitMods": ["+90 to maximum Life", "+40% to Fire Resistance"]
        }
    });
    let sl_native = parse_trade2_surface_entry(&native_breach_json, 25.0, 250.0, "rg_breach_res")
        .expect("parse native Breach Ring");
    assert!(
        !sl_native.has_max_quality_20,
        "Native Breach Ring without Essence of the Breach must have has_max_quality_20 == false"
    );

    let crafted_breach_json = serde_json::json!({
        "id": "br_q60",
        "listing": { "price": { "amount": 15.0, "currency": "divine" } },
        "item": {
            "baseType": "Breach Ring",
            "ilvl": 82,
            "implicitMods": ["Maximum Quality is 40%"],
            "craftedMods": ["+20% to Maximum Quality"],
            "explicitMods": ["+90 to maximum Life", "+40% to Fire Resistance"]
        }
    });
    let sl_q60 = parse_trade2_surface_entry(&crafted_breach_json, 25.0, 250.0, "rg_breach_q60")
        .expect("parse Q60 Breach Ring");
    assert!(
        sl_q60.has_max_quality_20,
        "Breach Ring with crafted +20% to Maximum Quality must set has_max_quality_20 == true"
    );

    // 2. Fix 3b + 8a: `rg_breach_q60`, `gstr_melee2_horror_2s`, and `gstr_melee2_2s` (horror=false) <= 4 filters
    let count_filters = |spec: &crate::live_surface::queries::SurfaceQuerySpec| -> usize {
        spec.body["query"]["stats"]
            .as_array()
            .map(|groups| {
                groups
                    .iter()
                    .map(|g| g["filters"].as_array().map_or(0, Vec::len))
                    .sum()
            })
            .unwrap_or(0)
    };
    let q60_spec = ring_query_specs()
        .into_iter()
        .find(|s| s.tag == "rg_breach_q60")
        .expect("ring_query_specs must include rg_breach_q60");
    assert!(count_filters(&q60_spec) <= 4);

    let gstr_specs = gloves_str_query_specs();
    let gstr_mh = gstr_specs
        .iter()
        .find(|s| s.tag == "gstr_melee2_horror_2s")
        .expect("gloves_str_query_specs must include gstr_melee2_horror_2s");
    assert!(count_filters(gstr_mh) <= 4);
    let gstr_m2 = gstr_specs
        .iter()
        .find(|s| s.tag == "gstr_melee2_2s")
        .expect("gloves_str_query_specs must include gstr_melee2_2s");
    assert!(count_filters(gstr_m2) <= 4);
    assert!(
        gstr_m2.body.to_string().contains("\"type\":\"not\""),
        "gstr_melee2_2s must exclude Horror"
    );

    // 3. Fix 3c + Fix 11: Q60 Breach Ring OOD guard + full Catalyst stat scaling on Ring & Amulet
    let st_breach_base = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 70, 100, 0),
        pack_mod(0, FAM_FLAT_ATK, 1, 75, 40, 0),
        pack_mod(0, FAM_DEAD_P, 5, 20, 0, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 72, 42, 0),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 23, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 72, 10, 0),
    ]);
    let dead_idx = (0..(st_breach_base.len as usize))
        .find(|&i| poe2_craft_solver::state::mod_fam(st_breach_base.mods[i]) == FAM_DEAD_P)
        .expect("dead prefix index");
    let st_breach_q60 = st_breach_base.with_replaced(
        dead_idx,
        pack_mod(0, FAM_CRAFTED_CHASE, 1, 72, 20, FLG_CRAFTED),
    );
    let meta_breach = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        is_breach_ring: true,
        actual_quality: 40,
        quality: 40,
        ..ItemMeta::default()
    };
    let s_base = LiveSurfaceValuator::extract_state_stats(&st_breach_base, &meta_breach);
    let s_q60 = LiveSurfaceValuator::extract_state_stats(&st_breach_q60, &meta_breach);
    assert_eq!(s_base.eff_quality, 40);
    assert_eq!(s_q60.eff_quality, 60);
    assert!(s_q60.max_life > s_base.max_life * 1.12);
    assert!(s_q60.chaos_res > s_base.chaos_res * 1.12);
    assert!(s_q60.eff_res > s_base.eff_res * 1.10);

    // Native-only Breach Ring comps (zero Q50+/Breach-crafted comps) -> MUST OOD fallback (None) for Q60
    let native_only_comps: Vec<SurfaceListing> = (0..6)
        .map(|i| SurfaceListing {
            id: format!("br_n_{i}"),
            base_type: "Breach Ring".into(),
            ilvl: 82,
            quality: 40,
            has_max_quality_20: false,
            max_life: 90.0,
            ele_res: 80.0,
            proj_es: 60.0,
            eff_res_score: 120.0,
            price_div: 2.0 + (i as f64) * 0.2,
            source_query: "rg_breach_res".into(),
            ..Default::default()
        })
        .collect();
    let val_native = LiveSurfaceValuator::from_listings("Ring", native_only_comps);
    assert!(
        val_native
            .eval_state_checked(&st_breach_q60, &meta_breach)
            .is_none(),
        "60%-cap Breach Ring MUST return None when surface has < 3 Q50+/Breach-crafted comps"
    );

    // Fix 11: Amulet with Essence of the Breach scales Catalyst stats 20% -> 40%
    let st_am_base = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 70, 100, 0),
        pack_mod(1, FAM_GOOD_INT, 1, 70, 30, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 72, 40, 0),
    ]);
    let st_am_q40 = st_am_base.with_added(pack_mod(0, FAM_CRAFTED_CHASE, 1, 72, 20, FLG_CRAFTED));
    let meta_am = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        actual_quality: 20,
        quality: 20,
        ..ItemMeta::default()
    };
    let sa_base = LiveSurfaceValuator::extract_state_stats(&st_am_base, &meta_am);
    let sa_q40 = LiveSurfaceValuator::extract_state_stats(&st_am_q40, &meta_am);
    assert_eq!(sa_base.eff_quality, 20);
    assert_eq!(sa_q40.eff_quality, 40);
    assert!(sa_q40.max_life > sa_base.max_life * 1.14);
    assert!(sa_q40.ele_res > sa_base.ele_res * 1.14);

    // 4. Fix 8b: Gloves (STR) low-AR Horror falls through cleanly when direct stratum returns None
    let mut gstr_comps = Vec::new();
    for i in 0..4 {
        // High-AR direct stratum (2S +2 Melee + Horror, AR 600..690)
        gstr_comps.push(SurfaceListing {
            id: format!("gmh_{i}"),
            base_type: "Titan Mitts".into(),
            ilvl: 82,
            sockets: 2,
            melee_skills: 2,
            has_horror: true,
            proj_es: 600.0 + (i as f64) * 30.0,
            eff_res_score: 80.0,
            price_div: 25.0 + (i as f64) * 2.0,
            source_query: "gstr_melee2_horror_2s".into(),
            ..Default::default()
        });
        // Broader 2S Horror stratum covering AR 260..420
        gstr_comps.push(SurfaceListing {
            id: format!("gh_{i}"),
            base_type: "Titan Mitts".into(),
            ilvl: 82,
            sockets: 2,
            melee_skills: 0,
            has_horror: true,
            proj_es: 260.0 + (i as f64) * 45.0,
            eff_res_score: 70.0,
            price_div: 6.0 + (i as f64),
            source_query: "gstr_horror_2s".into(),
            ..Default::default()
        });
    }
    let val_gstr = LiveSurfaceValuator::from_listings("Gloves (STR)", gstr_comps);
    let st_low_ar_gstr = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 70, 90, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let meta_gstr = ItemMeta {
        slot_id: SLOT_GLOVES,
        ilvl: 82,
        sockets: 2,
        base_ar: 240,
        ..ItemMeta::default()
    };
    let gstr_est = val_gstr.eval_state_checked(&st_low_ar_gstr, &meta_gstr);
    assert!(
        gstr_est.is_some_and(|(_, fair)| fair >= 5.0),
        "Low-AR Gloves (STR) with +2 Melee + Horror must fall through cleanly instead of returning None, got {gstr_est:?}"
    );

    // 5. Fix 7: Rolling 300s unauth fetch budget prunes old entries, soft-spaces >= 12, and caps at 18
    let tmp = std::env::temp_dir().join(format!(
        "poe2_fetch_budget_test_{}_{}.json",
        std::process::id(),
        now_epoch_millis()
    ));
    let now_ms = now_epoch_millis();
    // Seed 2 expired timestamps (> 300s old) + 12 recent timestamps
    let mut seed = vec![now_ms.saturating_sub(400_000), now_ms.saturating_sub(350_000)];
    for i in 0..UNAUTH_FETCH_SOFT_THRESHOLD {
        seed.push(now_ms.saturating_sub(250_000 - (i as u64) * 10_000));
    }
    save_trade2_rate_limit(
        &tmp,
        &Trade2RateLimitState {
            next_allowed_epoch_ms: 0,
            retry_after_epoch_ms: 0,
            recent_fetch_epochs_ms: seed,
            ..Default::default()
        },
    );
    let waited = wait_for_fetch_rate_limit_with_max(&tmp, 100, 5_000)
        .expect("10 recent fetches with oldest > 12s ago should succeed immediately");
    assert_eq!(waited, 0);
    let after = load_trade2_rate_limit(&tmp);
    assert_eq!(
        after.recent_fetch_epochs_ms.len(),
        UNAUTH_FETCH_SOFT_THRESHOLD + 1,
        "expired >305s entries must be pruned and new fetch recorded"
    );
    assert!(
        after.next_allowed_epoch_ms >= now_ms + UNAUTH_FETCH_SOFT_PACE_MS - 100,
        "above soft threshold (>=10), next_allowed_epoch_ms must gently space by >= 12s"
    );

    // Now fill to hard cap (14 recent fetches within last 60s) -> must reject when max_wait < remaining
    let full_seed: Vec<u64> = (0..UNAUTH_FETCH_MAX_PER_WINDOW)
        .map(|i| now_ms.saturating_sub(60_000 - (i as u64) * 2_000))
        .collect();
    save_trade2_rate_limit(
        &tmp,
        &Trade2RateLimitState {
            next_allowed_epoch_ms: 0,
            retry_after_epoch_ms: 0,
            recent_fetch_epochs_ms: full_seed,
            ..Default::default()
        },
    );
    let err = wait_for_fetch_rate_limit_with_max(&tmp, 100, 5_000)
        .expect_err("14 fetches within 60s must reject when max_wait=5s");
    assert!(
        err.to_string().contains("unauth fetch budget full"),
        "unexpected err: {err}"
    );
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::remove_file(tmp.with_extension("lock"));
}


#[test]
fn ring_minion_onslaught_eye_q20_projection_4mod_breach_surface_and_hate_grasp_isolation() {
    // 1. Verify `ring_query_specs` includes the high-end 3-4 Minion-mod Breach query (<= 4 filters)
    let specs = ring_query_specs();
    let dmg_spd_crit = specs
        .iter()
        .find(|s| s.tag == "rg_minion_dmg_spd_crit")
        .expect("ring_query_specs must include rg_minion_dmg_spd_crit");
    let stat_count: usize = dmg_spd_crit.body["query"]["stats"]
        .as_array()
        .map(|gs| gs.iter().map(|g| g["filters"].as_array().map_or(0, Vec::len)).sum())
        .unwrap_or(0);
    assert!(
        stat_count <= 4,
        "rg_minion_dmg_spd_crit must stay <= 4 unauth stat filters, got {stat_count}"
    );
    let body_str = dmg_spd_crit.body.to_string();
    assert!(body_str.contains(STAT_MINION_DMG_EXP));
    assert!(body_str.contains(STAT_MINION_SPEED_EXP));
    assert!(body_str.contains(STAT_MINION_CRIT_CHANCE_EXP));
    assert_eq!(
        dmg_spd_crit.body["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
        "nonunique"
    );
    assert_eq!(
        dmg_spd_crit.body["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
        "false"
    );

    // 2. Verify Trade2 parser extracts `minion_speed` and `minion_life` + legacy serde compatibility
    let mk_4mod_comp = |id: &str, dmg: u32, spd: u32, cc: u32, life: u32, q: u32, price: f64| {
        let j = serde_json::json!({
            "id": id,
            "item": {
                "name": format!("Breach Minion {id}"),
                "baseType": "Gold Ring",
                "ilvl": 80,
                "corrupted": false,
                "properties": [
                    { "name": "Quality (Minion Modifiers)", "values": [[format!("+{q}%"), 1]] }
                ],
                "implicitMods": ["12% increased Rarity of Items found"],
                "explicitMods": [
                    format!("Minions deal {dmg}% increased Damage"),
                    format!("Minions have {life}% increased maximum Life"),
                    format!("Minions have {spd}% increased Attack and Cast Speed"),
                    format!("Minions have {cc}% increased Critical Hit Chance"),
                    "+14% to Lightning and Chaos Resistances"
                ]
            },
            "listing": {
                "indexed": "2026-12-24T05:00:00Z",
                "price": { "amount": price, "currency": "divine" }
            }
        });
        parse_trade2_surface_entry(&j, 26.0, 250.0, "rg_minion_dmg_spd_crit")
            .expect("parse 4-mod Breach Minion Ring comp")
    };

    let sample_comp = mk_4mod_comp("m4_chk", 28, 9, 43, 21, 20, 45.0);
    assert_eq!(sample_comp.minion_dmg, 28.0);
    assert_eq!(sample_comp.minion_speed, 9.0);
    assert_eq!(sample_comp.minion_crit_chance, 43.0);
    assert_eq!(sample_comp.minion_life, 21.0);
    assert_eq!(sample_comp.minion_mod_count(), 4);
    assert!(sample_comp.has_minion_ring_mod());

    // Backwards compatibility: legacy JSON missing `minion_speed` / `minion_life` deserializes cleanly
    let legacy_json = serde_json::json!({
        "id": "legacy_m",
        "name": "Legacy Minion Ring",
        "base_type": "Gold Ring",
        "ilvl": 80,
        "sockets": 0,
        "ms": 0,
        "has_horror": false,
        "has_cbf": false,
        "has_chill_imm": false,
        "has_cb_imm": false,
        "listed_es": 0.0,
        "proj_es": 180.0,
        "ele_res": 14.0,
        "chaos_res": 14.0,
        "int_attr": 0.0,
        "rarity": 12.0,
        "eff_res_score": 210.0,
        "fractured": false,
        "crafted": false,
        "desecrated": false,
        "corrupted": false,
        "price_amount": 40.0,
        "price_currency": "divine",
        "price_div": 40.0,
        "price_label": "40d",
        "indexed_utc": "2026-12-24T05:00:00Z",
        "key_stats": "i80 · Minions deal 28% increased Damage · Minions have 9% increased Attack and Cast Speed · Minions have 43% increased Critical Hit Chance · Minions have 21% increased maximum Life"
    });
    let legacy: SurfaceListing =
        serde_json::from_value(legacy_json).expect("legacy SurfaceListing JSON must deserialize");
    assert_eq!(legacy.minion_speed, 0.0);
    assert_eq!(legacy.minion_life, 0.0);
    assert_eq!(legacy.effective_minion_speed(), 9.0);
    assert_eq!(legacy.effective_minion_life(), 21.0);
    assert_eq!(legacy.minion_mod_count(), 4);

    // 3. Parse `Onslaught Eye` (Q0 Gold Ring i80) and verify Q20 Skeletal Catalyst projection:
    //    24% mDmg -> 28%, 8% mSpd -> 9%, 36% mCC -> 43%, 18% mLife -> 21%
    let pdb = poe2_craft_solver::Poe2Db::load_from_str(
        r#"{
          "Ring": {
            "prefix": [
              {
                "family": "ColdDamagePercentage",
                "tags": ["damage", "elemental", "cold"],
                "tiers": [
                  {"ilvl": 75, "weight": 800, "str": "(31-36)% increased Cold Damage"}
                ]
              },
              {
                "family": "IncreasedMana",
                "tags": ["mana"],
                "tiers": [
                  {"ilvl": 44, "weight": 1000, "str": "+(60-80) to maximum Mana"}
                ]
              }
            ],
            "suffix": [
              {
                "family": "LightningAndChaosResistance",
                "tags": ["elemental", "lightning", "chaos", "resistance"],
                "tiers": [
                  {"ilvl": 65, "weight": 500, "str": "+(12-15)% to Lightning and Chaos Resistances"}
                ]
              }
            ]
          }
        }"#,
    )
    .expect("valid synthetic Ring poe2db");

    let onslaught_eye_txt = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Onslaught Eye\n",
        "Gold Ring\n",
        "--------\n",
        "Item Level: 80\n",
        "--------\n",
        "{ Implicit Modifier }\n",
        "12(6-15)% increased Rarity of Items found\n",
        "--------\n",
        "{ Prefix Modifier \"of Breach\" (Tier: 3) }\n",
        "Minions deal 24(22-24)% increased Damage\n",
        "{ Prefix Modifier \"of Vitality\" (Tier: 4) }\n",
        "Minions have 18(15-18)% increased maximum Life\n",
        "{ Fractured Prefix Modifier \"Glaciated\" (Tier: 1) }\n",
        "35(31-36)% increased Cold Damage (fractured)\n",
        "{ Suffix Modifier \"of Celerity\" (Tier: 2) }\n",
        "Minions have 8(7-8)% increased Attack and Cast Speed\n",
        "{ Suffix Modifier \"of Precision\" (Tier: 3) }\n",
        "Minions have 36(29-36)% increased Critical Hit Chance\n",
        "{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 1) }\n",
        "+14(12-15)% to Lightning and Chaos Resistances\n",
        "--------\n",
        "Fractured Item\n",
    );
    let parsed_oe = poe2_craft_solver::parse_poe2_item(onslaught_eye_txt, &pdb)
        .expect("parse Onslaught Eye");
    let (st_oe, meta_oe) = poe2_craft_solver::state_from_parsed(&parsed_oe);
    assert_eq!(meta_oe.actual_quality, 0, "Onslaught Eye is un-catalyzed Q0");

    let stats_oe = LiveSurfaceValuator::extract_state_stats(&st_oe, &meta_oe);
    assert_eq!(stats_oe.minion_mod_count, 4);
    assert_eq!(stats_oe.minion_dmg, 28.0, "Q0 24% * 1.20 floored -> 28%");
    assert_eq!(stats_oe.minion_speed, 9.0, "Q0 8% * 1.20 floored -> 9%");
    assert_eq!(stats_oe.minion_crit_chance, 43.0, "Q0 36% * 1.20 floored -> 43%");
    assert_eq!(stats_oe.minion_life, 21.0, "Q0 18% * 1.20 floored -> 21%");
    assert!(
        stats_oe.minion_score >= 260.0,
        "4-Minion Q20 projected minion_score must exceed 260, got {:.1}",
        stats_oe.minion_score
    );

    // 4. Build synthetic Ring surface with:
    //    - 5c (0.19d) generic Gold Rings
    //    - 3.5d..6.0d 2-mod Dual Minion Crit rings (`Hate Grasp` comps)
    //    - 30d..80d Q20 4-Minion-mod Breach Ring comps (`Onslaught Eye` comps)
    let mut base_listings: Vec<SurfaceListing> = Vec::new();
    for i in 0..6 {
        base_listings.push(SurfaceListing {
            id: format!("gen_{i}"),
            name: format!("Generic Gold {i}"),
            base_type: "Gold Ring".into(),
            ilvl: 80,
            rarity: 12.0,
            ele_res: 35.0,
            chaos_res: 14.0,
            proj_es: 30.0,
            eff_res_score: 80.0,
            price_amount: 5.0,
            price_currency: "chaos".into(),
            price_div: 0.19,
            price_label: "5c".into(),
            indexed_utc: "2026-12-24T05:00:00Z".into(),
            source_query: "rg_gold_rarity_chaos".into(),
            key_stats: "i80 · +14% to Lightning and Chaos Resistances · 12% Rarity".into(),
            ..Default::default()
        });
    }
    let mk_dual_crit_comp = |id: &str, cc: u32, cd: u32, price: f64| {
        let j = serde_json::json!({
            "id": id,
            "item": {
                "name": format!("Dual Crit {id}"),
                "baseType": "Ruby Ring",
                "ilvl": 80,
                "corrupted": false,
                "properties": [
                    { "name": "Quality (Minion Modifiers)", "values": [["+20%", 1]] }
                ],
                "explicitMods": [
                    "+65 to maximum Mana",
                    "Adds 1 to 10 Lightning damage to Attacks",
                    format!("Minions have {cc}% increased Critical Hit Chance"),
                    format!("Minions have {cd}% increased Critical Damage Bonus"),
                    "+10 to Dexterity"
                ]
            },
            "listing": {
                "indexed": "2026-12-24T05:00:00Z",
                "price": { "amount": price, "currency": "divine" }
            }
        });
        parse_trade2_surface_entry(&j, 26.0, 250.0, "rg_minion_t1_crit")
            .expect("parse dual crit comp")
    };
    base_listings.push(mk_dual_crit_comp("dc1", 46, 30, 3.5));
    base_listings.push(mk_dual_crit_comp("dc2", 48, 32, 4.2));
    base_listings.push(mk_dual_crit_comp("dc3", 50, 33, 5.0));
    base_listings.push(mk_dual_crit_comp("dc4", 52, 34, 6.0));

    // Without 3-4 Minion-mod Speed+Dmg comps, Onslaught Eye MUST return None (clean OOD fallback, NEVER 0.19d or 4d!)
    let val_no_4mod = LiveSurfaceValuator::from_listings("Ring", base_listings.clone());
    assert!(
        val_no_4mod.eval_state_checked(&st_oe, &meta_oe).is_none(),
        "Onslaught Eye must OOD-fallback when Ring surface lacks >= 3 high-end Minion Speed+Dmg comps"
    );

    // Add 30d..80d 4-Minion-mod comps (Q20 catalyzed)
    let mut full_listings = base_listings;
    full_listings.push(mk_4mod_comp("m4_1", 26, 8, 40, 19, 20, 30.0));
    full_listings.push(mk_4mod_comp("m4_2", 28, 9, 43, 21, 20, 45.0));
    full_listings.push(mk_4mod_comp("m4_3", 30, 10, 45, 22, 20, 62.0));
    full_listings.push(mk_4mod_comp("m4_4", 31, 10, 48, 24, 20, 80.0));

    let val_full = LiveSurfaceValuator::from_listings("Ring", full_listings);
    let (oe_fast, oe_fair) = val_full
        .eval_state_checked(&st_oe, &meta_oe)
        .expect("Onslaught Eye must anchor cleanly on populated 4-Minion Ring surface");
    assert!(
        (25.0..=90.0).contains(&oe_fair) && oe_fast >= 25.0,
        "Onslaught Eye (4-Minion-mod Q0 -> Q20 28/9/43/21) must price in 25d-90d band (NEVER 0.19d!), got fast={oe_fast:.2}d fair={oe_fair:.2}d"
    );
    let oe_comps = val_full.matching_comps(&st_oe, &meta_oe, 4);
    assert!(
        !oe_comps.is_empty() && oe_comps.iter().all(|c| c.price_div >= 25.0),
        "Onslaught Eye matching_comps must surface the 30d-80d 4-Minion comps, got {:?}",
        oe_comps
            .iter()
            .map(|c| (&c.id, c.price_div))
            .collect::<Vec<_>>()
    );

    // 5. Verify `Hate Grasp` (2-mod Dual Minion Crit ONLY, dead prefixes) does NOT get overvalued!
    let hate_grasp_txt = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Hate Grasp\n",
        "Ruby Ring\n",
        "--------\n",
        "Item Level: 80\n",
        "--------\n",
        "{ Implicit Modifier }\n",
        "+25(20-30)% to Fire Resistance\n",
        "--------\n",
        "{ Prefix Modifier \"Beryl\" (Tier: 6) }\n",
        "+68(60-80) to maximum Mana\n",
        "{ Prefix Modifier \"Buzzing\" (Tier: 7) }\n",
        "Adds 1 to 10 Lightning damage to Attacks\n",
        "{ Suffix Modifier \"of Precision\" (Tier: 2) }\n",
        "Minions have 41(37-44)% increased Critical Hit Chance\n",
        "{ Suffix Modifier \"of Ruin\" (Tier: 2) }\n",
        "Minions have 27(26-30)% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of the Mongoose\" (Tier: 6) }\n",
        "+10 to Dexterity\n",
    );
    let parsed_hg = poe2_craft_solver::parse_poe2_item(hate_grasp_txt, &pdb)
        .expect("parse Hate Grasp");
    let (st_hg, meta_hg) = poe2_craft_solver::state_from_parsed(&parsed_hg);
    let stats_hg = LiveSurfaceValuator::extract_state_stats(&st_hg, &meta_hg);
    assert_eq!(stats_hg.minion_mod_count, 2);
    assert_eq!(stats_hg.minion_speed, 0.0);
    assert_eq!(stats_hg.minion_dmg, 0.0);
    assert_eq!(stats_hg.minion_life, 0.0);
    let (hg_fast, hg_fair) = val_full
        .eval_state_checked(&st_hg, &meta_hg)
        .expect("Hate Grasp must anchor on 2-mod Dual Crit comps");
    assert!(
        (3.0..=8.0).contains(&hg_fair) && hg_fast <= 8.0,
        "Hate Grasp (dual Minion Crit only, dead prefixes) must stay in 3d-8d band and NOT get inflated by 4-Minion comps, got fast={hg_fast:.2}d fair={hg_fair:.2}d"
    );
}


#[test]
fn ring_query_specs_cover_all_breach_minion_2mod_and_3mod_pairs_under_filter_cap() {
    let specs = ring_query_specs();
    for tag in [
        "rg_minion_dmg_spd_crit",
        "rg_minion_dmg_spd",
        "rg_minion_dmg_crit",
        "rg_minion_spd_crit",
    ] {
        let spec = specs
            .iter()
            .find(|s| s.tag == tag)
            .unwrap_or_else(|| panic!("ring_query_specs must include '{tag}'"));
        let stat_count: usize = spec.body["query"]["stats"]
            .as_array()
            .map(|groups| {
                groups
                    .iter()
                    .map(|g| g["filters"].as_array().map_or(0, Vec::len))
                    .sum()
            })
            .unwrap_or(0);
        assert!(
            (2..=4).contains(&stat_count),
            "'{tag}' must have 2..=4 stat filters (unauth Trade2 cap), got {stat_count}"
        );
    }
}


#[test]
fn ring_conditional_amanamu_minion_dmg_never_masquerades_as_native_breach_minion_dmg() {
    // Regression: `Minions deal X% increased Damage if you've Hit Recently` (5.4c `Omen of the
    // Liege` Amanamu Desecrated Prefix) is conditional and sells for ~5c on Trade2. It must NOT
    // populate `minion_dmg` or inflate `minion_mod_count` like native Breach `Minions deal X%
    // increased Damage` (which caused fake +7d Liege spikes on i66 Ruby Rings and polluted
    // `Ghoul Knuckle`'s comps with 5c rings).
    let cond_json = serde_json::json!({
        "id": "cond_amanamu_1",
        "item": {
            "name": "Cheap Liege Ring",
            "baseType": "Ruby Ring",
            "ilvl": 80,
            "corrupted": false,
            "explicitMods": [
                "Minions have 11% increased Attack and Cast Speed",
                "Minions have 35% increased Critical Hit Chance"
            ],
            "desecratedMods": [
                "Minions deal 29% increased Damage if you've Hit Recently"
            ]
        },
        "listing": { "indexed": "2026-12-24T06:00:00Z", "price": { "amount": 5.0, "currency": "chaos" } }
    });
    let sl = parse_trade2_surface_entry(&cond_json, 25.0, 290.0, "rg_minion_spd_crit")
        .expect("parse conditional Amanamu ring");
    assert_eq!(
        sl.minion_dmg, 0.0,
        "conditional `if you've Hit Recently` must NOT populate native Breach `minion_dmg`"
    );
    assert_eq!(sl.minion_speed, 11.0);
    assert_eq!(sl.minion_crit_chance, 35.0);
    assert_eq!(sl.minion_mod_count(), 2);

    // Simulated `Omen of the Liege` Desecrated Prefix rollout must increase `minion_score` modestly
    // without inflating `minion_dmg` or `minion_mod_count`!
    let meta_ring = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 80,
        actual_quality: 20,
        quality: 20,
        ..ItemMeta::default()
    };
    let with_liege = CraftState::from_slice(&[
        pack_mod(0, FAM_BOW_PROJ_DMG, 1, 65, 7, FLG_DESEC),
        pack_mod(1, FAM_CRIT_CHANCE, 1, 70, 6, 0),
        pack_mod(1, FAM_CRIT_MULTI, 1, 70, 5, 0),
    ]);
    let s_liege = LiveSurfaceValuator::extract_state_stats(&with_liege, &meta_ring);
    assert_eq!(
        s_liege.minion_dmg, 0.0,
        "Desecrated Amanamu rollout must NOT inflate native Breach `minion_dmg`"
    );
    assert_eq!(
        s_liege.minion_mod_count, 2,
        "Desecrated Amanamu rollout must NOT inflate `minion_mod_count` to 3"
    );
}


#[test]
fn carrion_band_minion_ring_no_life_outlier_cliff_and_breach_line() {
    // Regression for live `Carrion Band` (`Ruby Ring i66`, `34% mCC / 24% mCD`, `T6 +74 EV`,
    // `T4 +28% Fire Res`):
    // 1. Cheap Q0 dual-crit comps (`5ex..1c`, life=0) anchor `Carrion Band` as-is (`< 0.5d`).
    // 2. A single `10d` Life+Dual-Crit outlier (`Lazuli Ring`, q=20, life=66, mCC=42, mCD=30) MUST
    //    NOT hijack `eval_ring_stratum` when `Greater Exalt` rolls `+80 Life` (no `9.35d Sell As-Is`
    //    cliff, and `Catalysing Exalt (20x Flesh)` must NEVER beat `Greater Exalt` / `Essence of the Breach`!).
    // 3. Real Q40 `Essence of the Breach` comps (`2d..10d`) keep `Greater Exalt -> Essence of the Breach`
    //    and `Sinistral Crystallisation + Essence of the Breach` genuinely valuable (`~3d..5d`).
    let mut listings: Vec<SurfaceListing> = Vec::new();
    // 16 real cheap Q0 dual-crit comps (life = 0, 0.017d..0.045d)
    for i in 0..16 {
        let mcc = 30.0 + (i % 7) as f64;
        let mcd = 21.0 + (i % 5) as f64;
        let ms = mcc * 2.2 + mcd * 2.8;
        listings.push(SurfaceListing {
            id: format!("cheap_crit_{i}"),
            name: format!("Cheap Crit {i}"),
            base_type: if i % 2 == 0 {
                "Pearl Ring".into()
            } else {
                "Emerald Ring".into()
            },
            ilvl: 75,
            quality: 0,
            minion_crit_chance: mcc,
            minion_crit_damage: mcd,
            minion_score: ms,
            ele_res: 24.0 + (i % 3) as f64 * 10.0,
            proj_es: ms * 0.9,
            eff_res_score: ms + 25.0,
            price_div: 0.017 + (i as f64) * 0.002,
            source_query: "rg_minion_crit".into(),
            key_stats: format!(
                "i75 · Minions have {mcc:.0}% increased Critical Hit Chance · Minions have {mcd:.0}% increased Critical Damage Bonus"
            ),
            ..Default::default()
        });
    }
    // 1 isolated 10d outlier with +66 Life at Q20 (exact live Lazuli Ring comp)
    listings.push(SurfaceListing {
        id: "lazuli_life_outlier".into(),
        name: "Outlier Loop".into(),
        base_type: "Lazuli Ring".into(),
        ilvl: 80,
        quality: 20,
        max_life: 66.0,
        minion_crit_chance: 42.0,
        minion_crit_damage: 30.0,
        minion_score: 42.0 * 2.2 + 30.0 * 2.8,
        ele_res: 30.0,
        proj_es: 66.0 * 0.5 + (42.0 * 2.2 + 30.0 * 2.8) * 0.9,
        eff_res_score: 66.0 * 0.35 + (42.0 * 2.2 + 30.0 * 2.8) + 30.0,
        price_div: 10.0,
        source_query: "rg_minion_t1_crit".into(),
        key_stats: "i80 · +66 to maximum Life · Minions have 42% increased Critical Hit Chance · Minions have 30% increased Critical Damage Bonus".into(),
        ..Default::default()
    });
    // 6 genuine Q40 `Essence of the Breach` comps (2d..10d)
    for (i, (price, mcc, mcd, life)) in [
        (2.0, 37.0, 42.0, 0.0),
        (3.0, 41.0, 29.0, 0.0),
        (7.0, 42.0, 30.0, 0.0),
        (8.0, 49.0, 30.0, 0.0),
        (9.0, 49.0, 40.0, 18.0),
        (10.0, 50.0, 26.0, 0.0),
    ]
    .into_iter()
    .enumerate()
    {
        let ms = mcc * 2.2 + mcd * 2.8;
        listings.push(SurfaceListing {
            id: format!("q40_breach_{i}"),
            name: format!("Breach Crit {i}"),
            base_type: "Emerald Ring".into(),
            ilvl: 80,
            quality: 40,
            has_max_quality_20: true,
            max_life: life,
            minion_crit_chance: mcc,
            minion_crit_damage: mcd,
            minion_score: ms,
            ele_res: 25.0,
            proj_es: life * 0.5 + ms * 0.9,
            eff_res_score: life * 0.35 + ms + 25.0,
            price_div: price,
            source_query: "rg_minion_t1_crit".into(),
            key_stats: format!(
                "i80 · +20% to Maximum Quality · Minions have {mcc:.0}% increased Critical Hit Chance · Minions have {mcd:.0}% increased Critical Damage Bonus"
            ),
            ..Default::default()
        });
    }

    let val = LiveSurfaceValuator::from_listings("Ring", listings);

    let ring_db_json = r#"{
      "_meta": {"version": "carrion-band-test-1.0"},
      "Ring": {
        "prefix": [
          {"family": "IncreasedLife", "tiers": [
            {"ilvl": 60, "weight": 1000, "weight_known": true, "tags": ["life"], "str": "+(80—89) to maximum Life", "name": "Vigorous"},
            {"ilvl": 44, "weight": 1000, "weight_known": true, "tags": ["life"], "str": "+(60—69) to maximum Life", "name": "Stout"}
          ]},
          {"family": "IncreasedMana", "tiers": [
            {"ilvl": 54, "weight": 1000, "weight_known": true, "tags": ["mana"], "str": "+(95—114) to maximum Mana", "name": "Mazarine"}
          ]},
          {"family": "BaseEvasion", "tiers": [
            {"ilvl": 35, "weight": 1000, "weight_known": true, "tags": ["defences"], "str": "+(52—79) to Evasion Rating", "name": "Fleet"}
          ]},
          {"family": "ColdDamage", "tiers": [
            {"ilvl": 40, "weight": 1000, "weight_known": true, "tags": ["damage","elemental","cold"], "str": "(24—28)% increased Cold Damage", "name": "Snowy"}
          ]},
          {"family": "ItemFoundRarityIncreasePrefix", "tiers": [
            {"ilvl": 47, "weight": 500, "weight_known": true, "tags": ["drop"], "str": "(16—19)% increased Rarity of Items found", "name": "Hoarder's"}
          ]}
        ],
        "suffix": [
          {"family": "MinionCriticalStrikeChance", "tiers": [
            {"ilvl": 64, "weight": 500, "weight_known": true, "tags": ["minion","critical"], "str": "Minions have (29—36)% increased Critical Hit Chance", "name": "of Puncturing"}
          ]},
          {"family": "MinionCriticalStrikeMultiplier", "tiers": [
            {"ilvl": 64, "weight": 500, "weight_known": true, "tags": ["minion","critical"], "str": "Minions have (21—25)% increased Critical Damage Bonus", "name": "of Devastation"}
          ]},
          {"family": "FireResistance", "tiers": [
            {"ilvl": 40, "weight": 1000, "weight_known": true, "tags": ["elemental","fire","resistance"], "str": "+(26—30)% to Fire Resistance", "name": "of the Furnace"}
          ]}
        ],
        "essence": [],
        "perfect_essence": [
          {"name": "Essence of the Breach", "gen": "prefix", "family": "MaximumQuality", "ilvl": 1, "str": "+20% to Maximum Quality"}
        ],
        "desecrated_prefix": [
          {"family": "AmanamuMinionDamage", "lord": "Amanamu", "ilvl": 65, "weight": 500, "weight_known": false, "str": "Minions deal (15—25)% increased Damage if you've Hit Recently"}
        ],
        "desecrated_suffix": [],
        "bloodmark": []
      }
    }"#;
    let pdb = poe2_craft_solver::Poe2Db::load_from_str(ring_db_json).expect("parse ring db");
    let mut pr = poe2_craft_solver::SolverPrices::test_fixture();
    pr.insert("Essence of the Breach", 4.1);

    let carrion_p1s3 = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Carrion Band\n",
        "Ruby Ring\n",
        "--------\n",
        "Item Level: 66\n",
        "--------\n",
        "{ Implicit Modifier }\n",
        "+25(20-30)% to Fire Resistance\n",
        "--------\n",
        "{ Prefix Modifier \"Fleet\" (Tier: 6) }\n",
        "+74(52-79) to Evasion Rating\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) }\n",
        "Minions have 34(29-36)% increased Critical Hit Chance\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) }\n",
        "Minions have 24(21-25)% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of the Furnace\" (Tier: 4) }\n",
        "+28(26-30)% to Fire Resistance\n",
    );
    let carrion_p2s3 = concat!(
        "Item Class: Rings\n",
        "Rarity: Rare\n",
        "Carrion Band\n",
        "Ruby Ring\n",
        "--------\n",
        "Item Level: 66\n",
        "--------\n",
        "{ Implicit Modifier }\n",
        "+25(20-30)% to Fire Resistance\n",
        "--------\n",
        "{ Prefix Modifier \"Fleet\" (Tier: 6) }\n",
        "+74(52-79) to Evasion Rating\n",
        "{ Prefix Modifier \"Snowy\" (Tier: 3) }\n",
        "25(24-28)% increased Cold Damage\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) }\n",
        "Minions have 34(29-36)% increased Critical Hit Chance\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) }\n",
        "Minions have 24(21-25)% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of the Furnace\" (Tier: 4) }\n",
        "+28(26-30)% to Fire Resistance\n",
    );

    let parsed_p1 = poe2_craft_solver::parse_poe2_item(carrion_p1s3, &pdb).expect("parse p1s3");
    let (st_p1, meta_p1) = poe2_craft_solver::state_from_parsed(&parsed_p1);

    // 1. As-is Q0 -> Q20 value stays grounded on cheap 5ex..1c dual-crit comps
    let (_, v_root) = val
        .eval_state_checked(&st_p1, &meta_p1)
        .expect("root Carrion Band evaluates on surface");
    assert!(
        v_root < 0.50,
        "Carrion Band as-is must anchor on cheap dual-crit comps (<0.50d), got {v_root:.3}d"
    );

    // 2. Adding +85 Life WITHOUT Essence of the Breach must NOT jump to the 10d Lazuli outlier!
    let st_with_life = st_p1.with_added(pack_mod(
        0,
        poe2_craft_solver::state::FAM_GOOD_LIFE,
        1,
        60,
        85,
        0,
    ));
    let (_, v_life) = val
        .eval_state_checked(&st_with_life, &meta_p1)
        .expect("Carrion Band +85 Life evaluates on surface");
    assert!(
        v_life < 1.50,
        "Carrion Band +85 Life (NO Essence of the Breach) must NOT spike to 9.35d outlier, got {v_life:.2}d"
    );

    // 3. Adding Essence of the Breach (+20% Max Quality -> Q40 47/33) retains genuine Q40 value!
    let st_with_breach = st_p1.with_replaced(
        0,
        pack_mod(
            0,
            poe2_craft_solver::state::FAM_CRAFTED_CHASE,
            1,
            1,
            20,
            poe2_craft_solver::state::FLG_CRAFTED,
        ),
    );
    let (_, v_breach) = val
        .eval_state_checked(&st_with_breach, &meta_p1)
        .expect("Carrion Band + Essence of the Breach evaluates on Q40 comps");
    assert!(
        v_breach >= 3.0,
        "Carrion Band + Essence of the Breach (Q40 47/33) must retain genuine Q40 value (>=3.0d), got {v_breach:.2}d"
    );

    // 4. Full depth-3 solve on BOTH P1/S3 and P2/S3:
    //    - Must emit Sinistral Crystallisation + Essence of the Breach legally
    //    - Must NEVER rank Catalysing Exalt #1
    //    - Must stay fast (< 500ms in release) and realistic (EV 2.5d..8.0d)
    let mut eng = poe2_craft_solver::CraftSolverEngine::from_parts(None, pdb, pr);
    for (tag, txt) in [("P1/S3", carrion_p1s3), ("P2/S3", carrion_p2s3)] {
        let t0 = Instant::now();
        let rep = eng
            .solve_item_with_valuator(txt, 3, &val)
            .expect("solve Carrion Band");
        let elapsed = t0.elapsed();
        let top = rep.ranked_lines.first().expect("non-empty ranked_lines");
        assert!(
            !top.kind.starts_with("CATALYSE"),
            "[{tag}] Carrion Band MUST NOT rank Catalysing Exalt #1, got {} (EV {:.2}d)",
            top.short_name,
            top.ev_d
        );
        assert!(
            (1.5..=8.5).contains(&top.ev_d),
            "[{tag}] Carrion Band top EV must reflect real Q40 Breach line net of 40x Necrotic Catalyst finishing cost (1.5d..8.5d), got {:.2}d ({})",
            top.ev_d,
            top.short_name
        );
        assert!(
            rep.ranked_lines
                .iter()
                .any(|m| m.action.to_ascii_lowercase().contains("essence of the breach")),
            "[{tag}] Carrion Band must emit legal Sinistral Crystallisation + Essence of the Breach"
        );
        #[cfg(not(debug_assertions))]
        assert!(
            elapsed < Duration::from_millis(500),
            "PERF REGRESSION [{tag}]: depth-3 Carrion Band solve took {:?} (budget < 500ms)",
            elapsed
        );
        #[cfg(debug_assertions)]
        let _ = elapsed;
    }
}


#[test]
fn amulet_plus4_breach_breakpoint_and_focus_1_0_1_eldra_surface() {
    use poe2_craft_solver::state::{
        CraftState, FAM_CRAFTED_CHASE, FAM_DEAD_P, FAM_ELDRA_S, FAM_FLAT_ES, FAM_GOOD_SPIRIT,
        FAM_MINION, FAM_PCT_ES, FLG_CRAFTED, FLG_FRAC, ItemMeta, SLOT_AMULET, SLOT_FOCUS, pack_mod,
    };

    // 1. Query specs include the new +4 Amulet strata and 1.0.1 Eldra Focus stratum
    let am_tags: Vec<&str> = crate::live_surface::queries::amulet_query_specs()
        .iter()
        .map(|s| s.tag)
        .collect();
    for req in ["a_minion4_spirit", "a_minion4", "a_spell4_spirit", "a_spell4"] {
        assert!(am_tags.contains(&req), "Amulet queries missing {req}");
    }
    let f_tags: Vec<&str> = crate::live_surface::queries::focus_query_specs()
        .iter()
        .map(|s| s.tag)
        .collect();
    assert!(
        f_tags.contains(&"f_eldra_es300"),
        "Focus queries missing f_eldra_es300"
    );

    // 2. Amulet +3 Minion + 38 Spirit + Essence of the Breach (+20% Max Quality) projects to +4 Minion
    //    and prices against the +4 Minion + Spirit stratum (17d..20d), NOT the +3 stratum (5d..7d)!
    let mut am_listings = Vec::new();
    for i in 0..5 {
        am_listings.push(SurfaceListing {
            id: format!("m3_{i}"),
            base_type: "Stellar Amulet".into(),
            ilvl: 81,
            minion_skills: 3,
            spirit: 38.0 + (i as f64),
            proj_es: 38.0 + (i as f64),
            eff_res_score: 20.0,
            price_div: 5.0 + (i as f64) * 0.5,
            source_query: "a_minion3_spirit".into(),
            ..Default::default()
        });
        am_listings.push(SurfaceListing {
            id: format!("m4_{i}"),
            base_type: "Bloodstone Amulet".into(),
            ilvl: 81,
            quality: 34,
            minion_skills: 4,
            has_max_quality_20: true,
            spirit: 38.0 + (i as f64),
            proj_es: 38.0 + (i as f64),
            eff_res_score: 20.0,
            price_div: 17.0 + (i as f64) * 0.75,
            source_query: "a_minion4_spirit".into(),
            ..Default::default()
        });
    }
    let am_val = LiveSurfaceValuator::from_listings("Amulet", am_listings);
    let am_meta = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 81,
        actual_quality: 0,
        ..Default::default()
    };
    let st_m3 = CraftState::empty()
        .with_added(pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 38, 0))
        .with_added(pack_mod(0, FAM_DEAD_P, 5, 40, 0, 0))
        .with_added(pack_mod(1, FAM_MINION, 1, 75, 3, 0));
    let st_m3_breach = st_m3.with_added(pack_mod(
        0,
        FAM_CRAFTED_CHASE,
        1,
        1,
        20,
        FLG_CRAFTED | FLG_FRAC,
    ));

    let (_, fair_m3) = am_val.eval_state_checked(&st_m3, &am_meta).expect("+3 eval");
    let (_, fair_m4) = am_val
        .eval_state_checked(&st_m3_breach, &am_meta)
        .expect("+3 + Breach -> +4 eval");
    assert!(
        fair_m3 <= 7.5 && fair_m4 >= 13.0 && fair_m4 >= fair_m3 * 2.5,
        "Amulet +3 Minion + Breach must jump from +3 (~4-7d, got {fair_m3:.2}d) to +4 (~14-20d fair, got {fair_m4:.2}d)"
    );
    // Bloodvial of Rithva on Amulet does NOT grant Ring-only Reservation Efficiency -> zero phantom bonus!
    let st_m3_rithva = st_m3.with_added(pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC));
    let (_, fair_m3_rithva) = am_val
        .eval_state_checked(&st_m3_rithva, &am_meta)
        .expect("+3 + Rithva eval");
    assert!(
        (fair_m3_rithva - fair_m3).abs() < 0.05,
        "Amulet Rithva Bloodmark must not award Ring-only Reservation Efficiency bonus ({fair_m3:.2}d vs {fair_m3_rithva:.2}d)"
    );

    // 3. Focus 1.0.1 Bloodvial of Eldra parser + stratum elevation (`f_eldra_es300` -> 2.5d..4d vs 1c plain!)
    let eldra_json = serde_json::json!({
        "id": "f_eldra_1",
        "listing": { "price": { "amount": 3.0, "currency": "divine" } },
        "item": {
            "baseType": "Tasalian Focus",
            "ilvl": 82,
            "fractured": true,
            "extended": { "es": 380 },
            "fracturedMods": ["Hits against you have 88% reduced Critical Damage Bonus"],
            "explicitMods": ["+88 to maximum Energy Shield", "95% increased Energy Shield"]
        }
    });
    let parsed_f = crate::live_surface::parse::parse_trade2_surface_entry(
        &eldra_json,
        23.35,
        292.4,
        "f_eldra_es300",
    )
    .expect("parse Eldra Focus");
    assert!(parsed_f.has_eldra_focus, "Focus parser must set has_eldra_focus");

    let mut f_listings = Vec::new();
    for i in 0..5 {
        f_listings.push(SurfaceListing {
            id: format!("plain_{i}"),
            base_type: "Tasalian Focus".into(),
            ilvl: 81,
            proj_es: 390.0 + (i as f64) * 5.0,
            eff_res_score: 25.0,
            price_div: 0.04,
            source_query: "f_es400_noskill".into(),
            ..Default::default()
        });
        f_listings.push(SurfaceListing {
            id: format!("eldra_{i}"),
            base_type: "Tasalian Focus".into(),
            ilvl: 82,
            proj_es: 360.0 + (i as f64) * 15.0,
            eff_res_score: 25.0,
            has_eldra_focus: true,
            price_div: 2.5 + (i as f64) * 0.4,
            source_query: "f_eldra_es300".into(),
            ..Default::default()
        });
    }
    let f_val = LiveSurfaceValuator::from_listings("Focus", f_listings);
    let f_meta = ItemMeta {
        slot_id: SLOT_FOCUS,
        ilvl: 82,
        base_es: 112,
        actual_quality: 20,
        quality: 20,
        ..Default::default()
    };
    let st_f_plain = CraftState::empty()
        .with_added(pack_mod(0, FAM_FLAT_ES, 2, 65, 65, 0))
        .with_added(pack_mod(0, FAM_PCT_ES, 2, 65, 70, 0));
    let st_f_eldra = st_f_plain.with_added(pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC));

    let (_, fair_plain) = f_val
        .eval_state_checked(&st_f_plain, &f_meta)
        .expect("plain focus eval");
    let (_, fair_eldra) = f_val
        .eval_state_checked(&st_f_eldra, &f_meta)
        .expect("eldra focus eval");
    assert!(
        fair_plain < 0.25 && fair_eldra >= 2.2,
        "1.0.1 Eldra Focus must elevate from plain 1c ({fair_plain:.2}d) to Eldra stratum (>=2.2d, got {fair_eldra:.2}d)"
    );
}

#[test]
fn amulet_minion_partial_merge_cohort_hygiene_bimodal_spirit_and_dead_caster_mods() {
    let now_s = 1_798_131_338i64;

    // 1. `merge_surface_with_previous` MUST replace a tag's stale listings whenever fresh listings
    //    were fetched for that tag — even if the tag was interrupted on chunk 2 (`!completed_tags`)!
    let prev = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Amulet".into(),
        slot_id: SLOT_AMULET,
        fetched_at_utc: "2026-12-23T00:00:00Z".into(),
        fetched_at_epoch_s: (now_s - 86_400) as u64,
        chaos_per_div: 23.35,
        ex_per_div: 292.0,
        queries: vec![
            SurfaceQueryMeta {
                tag: "a_minion3_spirit".into(),
                total_matches: 3500,
                fetched_count: 25,
                search_id: "old_m3sp".into(),
                fetched_at_epoch_s: (now_s - 86_400) as u64,
            },
            SurfaceQueryMeta {
                tag: "a_minion4_spirit".into(),
                total_matches: 1300,
                fetched_count: 25,
                search_id: "old_m4sp".into(),
                fetched_at_epoch_s: (now_s - 86_400) as u64,
            },
        ],
        listings: vec![
            SurfaceListing {
                id: "stale_m3_12d".into(),
                source_query: "a_minion3_spirit".into(),
                minion_skills: 3,
                spirit: 36.0,
                proj_es: 36.0,
                price_div: 12.0,
                ..Default::default()
            },
            SurfaceListing {
                id: "keep_m4_19d".into(),
                source_query: "a_minion4_spirit".into(),
                minion_skills: 4,
                spirit: 38.0,
                proj_es: 38.0,
                price_div: 19.0,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let partial_fresh = vec![SurfaceListing {
        id: "fresh_m3_5d".into(),
        source_query: "a_minion3_spirit".into(),
        minion_skills: 3,
        spirit: 37.0,
        proj_es: 37.0,
        price_div: 5.0,
        indexed_utc_secs: Some(now_s - 3_600),
        ..Default::default()
    }];
    let partial_q = vec![SurfaceQueryMeta {
        tag: "a_minion3_spirit".into(),
        total_matches: 3504,
        fetched_count: 1,
        search_id: "new_m3sp".into(),
        fetched_at_epoch_s: 0,
    }];
    let completed = HashSet::new(); // interrupted on chunk 2 -> NOT in completed_tags!
    let (merged_l, _) =
        merge_surface_with_previous(&partial_fresh, &partial_q, Some(&prev), &completed);
    assert!(
        merged_l.iter().any(|l| l.id == "fresh_m3_5d"),
        "fresh partial listing must be kept"
    );
    assert!(
        !merged_l.iter().any(|l| l.id == "stale_m3_12d"),
        "partial fresh fetch for a_minion3_spirit MUST replace stale previous listings for that tag!"
    );
    assert!(
        merged_l.iter().any(|l| l.id == "keep_m4_19d"),
        "untouched tags from prev must still be preserved"
    );

    // 2. Defense-in-depth in `from_surface`: even an already-on-disk contaminated surface
    //    (10 fresh timestamped 4-7d listings followed by 20 stale timestamp-less 10-13d ghosts,
    //    plus bimodal 0-Spirit vs 35+ Spirit cohorts in both +3 and +4 Minion) MUST:
    //    (a) purge the stale 10-13d ghosts cleanly,
    //    (b) price +3 Minion + 36-38 Spirit (`Armageddon Braid` / `Viper Locket`) near 5-7d (NEVER 10-16d!),
    //    (c) treat dead player Spell Damage & Cast Speed on +3 Minion Amulets as 0.00d impact,
    //    (d) price +4 Minion + 36 Spirit (`Armageddon Braid` post-Breach) at >= 17.5d gross (NEVER crushed below 17d!).
    let mut listings = Vec::new();
    // 15x `a_minion3` (0 Spirit -> 0.14d)
    for i in 0..15 {
        listings.push(SurfaceListing {
            id: format!("m3_0_{i}"),
            base_type: "Jade Amulet".into(),
            ilvl: 81,
            minion_skills: 3,
            spirit: 0.0,
            proj_es: 0.0,
            int_attr: 15.0 + (i % 3) as f64 * 8.0,
            eff_res_score: 40.0 + (i % 4) as f64 * 10.0,
            price_div: 0.14,
            source_query: "a_minion3".into(),
            ..Default::default()
        });
    }
    // 10x FRESH timestamped `a_minion3_spirit` (35..42 Spirit -> 4..7d)
    for (i, &(sp, price, int_v)) in [
        (37.0, 4.0, 0.0),
        (38.0, 4.0, 28.0),
        (39.0, 5.0, 12.0),
        (37.0, 5.0, 23.0),
        (42.0, 6.0, 0.0),
        (36.0, 6.0, 52.0),
        (37.0, 6.0, 0.0),
        (38.0, 6.0, 13.0),
        (35.0, 6.0, 0.0),
        (35.0, 7.0, 41.0),
    ]
    .iter()
    .enumerate()
    {
        listings.push(SurfaceListing {
            id: format!("m3sp_fresh_{i}"),
            base_type: "Lapis Amulet".into(),
            ilvl: 81,
            minion_skills: 3,
            spirit: sp,
            proj_es: sp,
            int_attr: int_v,
            eff_res_score: int_v + 15.0,
            price_div: price,
            indexed_utc_secs: Some(now_s - 100_000),
            source_query: "a_minion3_spirit".into(),
            ..Default::default()
        });
    }
    // 20x STALE legacy timestamp-less ghosts appended behind fresh `a_minion3_spirit` (10..13d, with ele_res + rarity!)
    for i in 0..20 {
        listings.push(SurfaceListing {
            id: format!("m3sp_ghost_{i}"),
            base_type: "Gold Amulet".into(),
            ilvl: 82,
            minion_skills: 3,
            spirit: 36.0 + (i % 5) as f64,
            proj_es: 36.0 + (i % 5) as f64,
            ele_res: 25.0 + (i % 3) as f64 * 5.0,
            rarity: 16.0,
            int_attr: 25.0,
            eff_res_score: 80.0,
            price_div: 11.0 + (i % 3) as f64,
            indexed_utc_secs: None,
            source_query: "a_minion3_spirit".into(),
            ..Default::default()
        });
    }
    // 15x `a_minion4` (0 Spirit -> 3.0d)
    for i in 0..15 {
        listings.push(SurfaceListing {
            id: format!("m4_0_{i}"),
            base_type: "Jade Amulet".into(),
            ilvl: 80,
            minion_skills: 4,
            spirit: 0.0,
            proj_es: 0.0,
            quality: 34,
            has_max_quality_20: true,
            ele_res: 20.0,
            eff_res_score: 50.0,
            price_div: 3.0,
            indexed_utc_secs: Some(now_s - 10_000),
            source_query: "a_minion4".into(),
            ..Default::default()
        });
    }
    // 15x `a_minion4_spirit` (35..47 Spirit -> 17..23d)
    for i in 0..15 {
        let sp = 35.0 + (i as f64) * 0.85;
        let price = 17.5 + (i as f64) * 0.35;
        listings.push(SurfaceListing {
            id: format!("m4sp_{i}"),
            base_type: "Gold Amulet".into(),
            ilvl: 82,
            minion_skills: 4,
            spirit: sp,
            proj_es: sp,
            quality: 34,
            has_max_quality_20: true,
            int_attr: 15.0 + (i % 4) as f64 * 6.0,
            spell_dmg_inc: if i % 3 == 0 { 35.0 } else { 0.0 },
            cast_speed: if i % 2 == 0 { 18.0 } else { 0.0 },
            eff_res_score: 40.0 + (i % 3) as f64 * 12.0,
            price_div: price,
            indexed_utc_secs: Some(now_s - 5_000),
            source_query: "a_minion4_spirit".into(),
            ..Default::default()
        });
    }

    let surf = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Amulet".into(),
        slot_id: SLOT_AMULET,
        fetched_at_utc: "2026-12-24T16:55:38Z".into(),
        fetched_at_epoch_s: now_s as u64,
        chaos_per_div: 23.35,
        ex_per_div: 292.0,
        queries: vec![
            SurfaceQueryMeta {
                tag: "a_minion3".into(),
                total_matches: 10000,
                fetched_count: 15,
                search_id: "q1".into(),
                fetched_at_epoch_s: 0,
            },
            SurfaceQueryMeta {
                tag: "a_minion3_spirit".into(),
                total_matches: 3504,
                fetched_count: 10,
                search_id: "q2".into(),
                fetched_at_epoch_s: (now_s - 100_000) as u64,
            },
            SurfaceQueryMeta {
                tag: "a_minion4".into(),
                total_matches: 4119,
                fetched_count: 15,
                search_id: "q3".into(),
                fetched_at_epoch_s: now_s as u64,
            },
            SurfaceQueryMeta {
                tag: "a_minion4_spirit".into(),
                total_matches: 1314,
                fetched_count: 15,
                search_id: "q4".into(),
                fetched_at_epoch_s: now_s as u64,
            },
        ],
        listings,
        ..Default::default()
    };
    let val = LiveSurfaceValuator::from_surface(surf);

    let mut meta_gold = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        ..ItemMeta::default()
    };
    meta_gold.extra_bonus[12] = 18.0; // Gold Amulet 18% Rarity implicit

    // Armageddon Braid (without vs with dead 34% Spell Damage + 18% Cast Speed)
    let st_arm_clean = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 4, 56, 36, 0),
        pack_mod(1, FAM_MINION, 1, 75, 3, 0),
        pack_mod(1, FAM_GOOD_INT, 2, 66, 30, 0),
    ]);
    let st_arm_with_caster = st_arm_clean
        .with_added(pack_mod(0, FAM_SPELL_DMG, 3, 55, 34, 0))
        .with_added(pack_mod(1, FAM_CAST_SPEED, 2, 60, 18, 0));

    // Viper Locket (+38 Spirit, +27% Light Res, +3 Minion, 23% Spell Damage)
    let st_viper = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 3, 66, 38, 0),
        pack_mod(0, FAM_SPELL_DMG, 4, 42, 23, 0),
        pack_mod(1, FAM_MINION, 1, 75, 3, 0),
        pack_mod(1, FAM_GOOD_RES, 4, 44, 27, 0),
    ]);

    let (_, v_arm_clean) = val
        .eval_state_checked(&st_arm_clean, &meta_gold)
        .expect("Armageddon Braid clean eval");
    let (_, v_arm_caster) = val
        .eval_state_checked(&st_arm_with_caster, &meta_gold)
        .expect("Armageddon Braid with Spell Dmg + Cast Speed eval");
    let (_, v_viper) = val
        .eval_state_checked(&st_viper, &meta_gold)
        .expect("Viper Locket eval");

    assert!(
        (v_arm_caster - v_arm_clean).abs() < 1e-6,
        "Dead player Spell Damage & Cast Speed on +3 Minion Amulet MUST have 0.00d impact ({v_arm_clean:.2}d vs {v_arm_caster:.2}d)"
    );
    assert!(
        (4.0..=7.5).contains(&v_arm_caster),
        "Armageddon Braid must price in the 4-7.5d fresh cohort (not stale 10d+ ghosts), got {v_arm_caster:.2}d"
    );
    assert!(
        (4.5..=8.0).contains(&v_viper),
        "Viper Locket must price in the 4.5-8.0d fresh cohort (not 15d+ extrapolation), got {v_viper:.2}d"
    );

    // Post-Breach Armageddon Braid (+3 Minion + 36 Spirit + [FC] +20% Max Quality -> projected +4 Minion)
    let st_arm_post_breach = st_arm_clean.with_added(pack_mod(
        0,
        FAM_CRAFTED_CHASE,
        1,
        1,
        20,
        FLG_FRAC | FLG_CRAFTED,
    ));
    let (_, v_arm_m4) = val
        .eval_state_checked(&st_arm_post_breach, &meta_gold)
        .expect("Post-Breach Armageddon Braid eval");
    assert!(
        v_arm_m4 >= 17.5,
        "Post-Breach +4 Minion + 36 Spirit gross value must be >= 17.5d (never crushed below 17d floor by 0->35 Spirit cliff!), got {v_arm_m4:.2}d"
    );
}

#[test]
fn empyrean_grip_and_apocalypse_whorl_q40_q60_catalyst_no_crash_and_breach_amanamu_ev() {
    use poe2_craft_solver::state::{compute_finishing_cost_for_state, jewellery_catalyst_finish_step};

    // 1. Trade2 parse parity: PoE2 1.0 Breach Ring native `+20% to Maximum Quality` implicit
    //    MUST NOT set `has_max_quality_20` (reserved strictly for explicit/crafted Essence of the Breach).
    let native_breach_1_0 = serde_json::json!({
        "id": "br_native_1_0",
        "listing": { "price": { "amount": 1.0, "currency": "divine" } },
        "item": {
            "baseType": "Breach Ring",
            "ilvl": 82,
            "implicitMods": ["+20% to Maximum Quality"],
            "explicitMods": ["+61 to maximum Mana", "+28% to Lightning Resistance"]
        }
    });
    let sl_br_1_0 = parse_trade2_surface_entry(&native_breach_1_0, 25.0, 250.0, "rg_breach_res")
        .expect("parse PoE2 1.0 Breach Ring");
    assert!(
        !sl_br_1_0.has_max_quality_20,
        "Breach Ring native `+20% to Maximum Quality` implicit must NOT set has_max_quality_20"
    );

    // 2. Build realistic Ring surface matching live PoE2 1.0 Trade2 strata:
    //    - Junk Q60 Breach Rings (`0.20d`, some with 1 random Minion Life/Res line)
    //    - Junk Q40 Breach Rings (`0.28d`, single minion mod)
    //    - Cheap `1c` (`0.04d`) Q0/Q20 Dual-Crit Rings (`rg_minion_crit`)
    //    - Real Q40% Dual-Crit Rings (`rg_minion_dualcrit_q40`, 10-12d floor, mixed Breach & Prismatic)
    //    - Real Q60% Dual-Crit Breach Rings (`rg_minion_dualcrit_q60`, 14-16d bare, 20-32d w/ Amanamu)
    let mut listings: Vec<SurfaceListing> = Vec::new();
    for i in 0..8 {
        let has_junk_min = i < 4;
        let mlife = if has_junk_min { 22.0 } else { 0.0 };
        let ms = mlife * 1.6;
        listings.push(SurfaceListing {
            id: format!("junk_q60_{i}"),
            name: format!("Junk Q60 {i}"),
            base_type: "Breach Ring".into(),
            ilvl: 82,
            quality: 60,
            crafted: true,
            fractured: true,
            has_max_quality_20: true,
            minion_life: mlife,
            minion_score: ms,
            proj_es: ms * 0.9,
            eff_res_score: ms + 20.0,
            price_div: 0.20 + (i as f64) * 0.01,
            source_query: "rg_breach_q60".into(),
            ..Default::default()
        });
    }
    for i in 0..8 {
        let mlife = 20.0;
        let ms = mlife * 1.6;
        listings.push(SurfaceListing {
            id: format!("junk_q40_{i}"),
            name: format!("Junk Q40 {i}"),
            base_type: "Breach Ring".into(),
            ilvl: 82,
            quality: 40,
            minion_life: mlife,
            minion_score: ms,
            proj_es: ms * 0.9,
            eff_res_score: ms + 15.0,
            price_div: 0.28 + (i as f64) * 0.02,
            source_query: "rg_minion_breach_q40".into(),
            ..Default::default()
        });
    }
    for i in 0..12 {
        let mcc = 30.0 + (i % 5) as f64;
        let mcd = 21.0 + (i % 4) as f64;
        let ms = mcc * 2.2 + mcd * 2.8;
        listings.push(SurfaceListing {
            id: format!("cheap_q0_{i}"),
            name: format!("Cheap Crit {i}"),
            base_type: "Emerald Ring".into(),
            ilvl: 78,
            quality: 0,
            minion_crit_chance: mcc,
            minion_crit_damage: mcd,
            minion_score: ms,
            ele_res: 20.0,
            proj_es: ms * 0.9,
            eff_res_score: ms + 20.0,
            price_div: 0.035 + (i as f64) * 0.002,
            source_query: "rg_minion_crit".into(),
            ..Default::default()
        });
    }
    for (i, (bt, price, mcc, mcd, res)) in [
        ("Breach Ring", 10.0, 46.0, 35.0, 20.0),
        ("Prismatic Ring", 10.5, 46.0, 33.0, 24.0),
        ("Breach Ring", 11.0, 48.0, 35.0, 25.0),
        ("Gold Ring", 11.0, 47.0, 34.0, 18.0),
        ("Breach Ring", 11.5, 48.0, 35.0, 28.0),
        ("Breach Ring", 12.0, 49.0, 35.0, 26.0),
        ("Amethyst Ring", 12.0, 47.0, 33.0, 22.0),
        ("Breach Ring", 12.5, 49.0, 35.0, 30.0),
    ]
    .into_iter()
    .enumerate()
    {
        let is_br = bt == "Breach Ring";
        let ms = mcc * 2.2 + mcd * 2.8;
        listings.push(SurfaceListing {
            id: format!("q40_dc_{i}"),
            name: format!("Q40 DualCrit {i}"),
            base_type: bt.into(),
            ilvl: 82,
            quality: 40,
            crafted: !is_br,
            fractured: !is_br,
            has_max_quality_20: !is_br,
            minion_crit_chance: mcc,
            minion_crit_damage: mcd,
            minion_score: ms,
            ele_res: res,
            proj_es: ms * 0.9,
            eff_res_score: ms + res,
            price_div: price,
            source_query: "rg_minion_dualcrit_q40".into(),
            ..Default::default()
        });
    }
    for (i, (price, mcc, mcd, amanamu_scaled, res)) in [
        (14.0, 52.0, 38.0, 0.0, 20.0),
        (15.0, 54.0, 39.0, 0.0, 26.0),
        (16.0, 54.0, 40.0, 0.0, 28.0),
        (19.0, 54.0, 40.0, 28.0, 25.0),
        (22.0, 54.0, 40.0, 32.0, 28.0),
        (25.0, 55.0, 40.0, 34.0, 30.0),
        (28.0, 56.0, 40.0, 36.0, 32.0),
    ]
    .into_iter()
    .enumerate()
    {
        let ms = mcc * 2.2 + mcd * 2.8 + amanamu_scaled * 1.2;
        listings.push(SurfaceListing {
            id: format!("q60_dc_{i}"),
            name: format!("Q60 DualCrit {i}"),
            base_type: "Breach Ring".into(),
            ilvl: 82,
            quality: 60,
            crafted: true,
            fractured: true,
            has_max_quality_20: true,
            minion_crit_chance: mcc,
            minion_crit_damage: mcd,
            minion_score: ms,
            ele_res: res,
            proj_es: ms * 0.9,
            eff_res_score: ms + res,
            price_div: price,
            source_query: "rg_minion_dualcrit_q60".into(),
            ..Default::default()
        });
    }
    let val = LiveSurfaceValuator::from_listings("Ring", listings);

    let ring_db_json = r#"{
      "_meta": {"version": "empyrean-apoc-test-1.0"},
      "Ring": {
        "prefix": [
          {"family": "IncreasedMana", "tiers": [
            {"ilvl": 44, "weight": 1000, "weight_known": true, "tags": ["mana"], "str": "+(55—64) to maximum Mana", "name": "Cerulean"}
          ]},
          {"family": "BaseEvasion", "tiers": [
            {"ilvl": 35, "weight": 1000, "weight_known": true, "tags": ["defences"], "str": "+(80—107) to Evasion Rating", "name": "Blurred"}
          ]},
          {"family": "LightningDamage", "tiers": [
            {"ilvl": 50, "weight": 1000, "weight_known": true, "tags": ["damage","elemental","lightning"], "str": "(35—40)% increased Lightning Damage", "name": "Smiting"}
          ]},
          {"family": "IncreasedAccuracy", "tiers": [
            {"ilvl": 44, "weight": 1000, "weight_known": true, "tags": ["attack"], "str": "+(124—167) to Accuracy Rating", "name": "Consistent"}
          ]},
          {"family": "AddedLightningDamage", "tiers": [
            {"ilvl": 54, "weight": 1000, "weight_known": true, "tags": ["damage","elemental","lightning","attack"], "str": "Adds (1—3) to (48—59) Lightning damage to Attacks", "name": "Discharging"}
          ]}
        ],
        "suffix": [
          {"family": "MinionCriticalStrikeChance", "tiers": [
            {"ilvl": 64, "weight": 500, "weight_known": true, "tags": ["minion","critical"], "str": "Minions have (29—36)% increased Critical Hit Chance", "name": "of Puncturing"}
          ]},
          {"family": "MinionCriticalStrikeMultiplier", "tiers": [
            {"ilvl": 64, "weight": 500, "weight_known": true, "tags": ["minion","critical"], "str": "Minions have (21—25)% increased Critical Damage Bonus", "name": "of Devastation"}
          ]},
          {"family": "LightningResistance", "tiers": [
            {"ilvl": 40, "weight": 1000, "weight_known": true, "tags": ["elemental","lightning","resistance"], "str": "+(26—30)% to Lightning Resistance", "name": "of the Tempest"}
          ]},
          {"family": "Dexterity", "tiers": [
            {"ilvl": 40, "weight": 1000, "weight_known": true, "tags": ["attribute"], "str": "+(21—24) to Dexterity", "name": "of the Panther"}
          ]}
        ],
        "essence": [],
        "perfect_essence": [
          {"name": "Essence of the Breach", "gen": "prefix", "family": "MaximumQuality", "ilvl": 1, "str": "+20% to Maximum Quality"}
        ],
        "desecrated_prefix": [
          {"family": "AmanamuMinionDamage", "lord": "Amanamu", "ilvl": 65, "weight": 500, "weight_known": false, "str": "Minions deal (15—25)% increased Damage if you've Hit Recently"}
        ],
        "desecrated_suffix": [],
        "bloodmark": []
      }
    }"#;
    let pdb = poe2_craft_solver::Poe2Db::load_from_str(ring_db_json).expect("parse ring db");
    let mut pr = poe2_craft_solver::SolverPrices::test_fixture();
    pr.insert("Essence of the Breach", 3.7);
    pr.insert("Necrotic Catalyst", 0.88); // ~0.035d at 25c/div
    pr.insert("Omen of Sinistral Necromancy", 8.0);
    pr.insert("Omen of the Liege", 4.0);
    pr.insert("Preserved Collarbone", 1.0);

    let emp_pre = concat!(
        "Item Class: Rings\nRarity: Rare\nEmpyrean Grip\nBreach Ring\n--------\n",
        "Item Level: 82\n--------\n",
        "{ Implicit Modifier }\n+20% to Maximum Quality\n--------\n",
        "{ Prefix Modifier \"Cerulean\" (Tier: 8) — Mana }\n+61(55-64) to maximum Mana\n",
        "{ Prefix Modifier \"Blurred\" (Tier: 5) — Evasion }\n+95(80-107) to Evasion Rating\n",
        "{ Prefix Modifier \"Smiting\" (Tier: 1) — Damage, Elemental, Lightning }\n37(35-40)% increased Lightning Damage\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical }\nMinions have 25(21-25)% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical }\nMinions have 34(29-36)% increased Critical Hit Chance\n",
        "{ Suffix Modifier \"of the Tempest\" (Tier: 4) — Elemental, Lightning, Resistance }\n+28(26-30)% to Lightning Resistance\n",
    );
    let emp_post_q0 = concat!(
        "Item Class: Rings\nRarity: Rare\nEmpyrean Grip\nBreach Ring\n--------\n",
        "Item Level: 82\n--------\n",
        "{ Implicit Modifier }\n+20% to Maximum Quality\n--------\n",
        "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n+20% to Maximum Quality — Unscalable Value\n",
        "{ Prefix Modifier \"Cerulean\" (Tier: 8) — Mana }\n+61(55-64) to maximum Mana\n",
        "{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Damage, Minion }\nMinions deal 20(15-25)% increased Damage if you've Hit Recently\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical }\nMinions have 25(21-25)% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical }\nMinions have 34(29-36)% increased Critical Hit Chance\n",
        "{ Suffix Modifier \"of the Tempest\" (Tier: 4) — Elemental, Lightning, Resistance }\n+28(26-30)% to Lightning Resistance\n--------\nFractured Item\n",
    );
    let emp_post_q60 = concat!(
        "Item Class: Rings\nRarity: Rare\nEmpyrean Grip\nBreach Ring\n--------\n",
        "Quality (Minion Modifiers): +60% (augmented)\n--------\n",
        "Item Level: 82\n--------\n",
        "{ Implicit Modifier }\n+20% to Maximum Quality\n--------\n",
        "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n+20% to Maximum Quality — Unscalable Value\n",
        "{ Prefix Modifier \"Cerulean\" (Tier: 8) — Mana }\n+61(55-64) to maximum Mana\n",
        "{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Damage, Minion — 60% Increased }\nMinions deal 20(15-25)% increased Damage if you've Hit Recently\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical — 60% Increased }\nMinions have 25(21-25)% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical — 60% Increased }\nMinions have 34(29-36)% increased Critical Hit Chance\n",
        "{ Suffix Modifier \"of the Tempest\" (Tier: 4) — Elemental, Lightning, Resistance }\n+28(26-30)% to Lightning Resistance\n--------\nFractured Item\n",
    );
    let apoc_q0 = concat!(
        "Item Class: Rings\nRarity: Rare\nApocalypse Whorl\nPrismatic Ring\n--------\n",
        "Item Level: 79\n--------\n",
        "{ Implicit Modifier — Elemental, Fire, Cold, Lightning, Resistance }\n+8(7-10)% to all Elemental Resistances\n--------\n",
        "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n+20% to Maximum Quality — Unscalable Value\n",
        "{ Prefix Modifier \"Consistent\" (Tier: 4) — Attack }\n+157(124-167) to Accuracy Rating\n",
        "{ Prefix Modifier \"Discharging\" (Tier: 2) — Damage, Elemental, Lightning, Attack }\nAdds 2(1-3) to 56(48-59) Lightning damage to Attacks\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical }\nMinions have 24(21-25)% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical }\nMinions have 33(29-36)% increased Critical Hit Chance\n",
        "{ Desecrated Suffix Modifier \"of the Panther\" (Tier: 4) — Attribute }\n+21(21-24) to Dexterity\n--------\nFractured Item\n",
    );
    let apoc_q40 = concat!(
        "Item Class: Rings\nRarity: Rare\nApocalypse Whorl\nPrismatic Ring\n--------\n",
        "Quality (Minion Modifiers): +40% (augmented)\n--------\n",
        "Item Level: 79\n--------\n",
        "{ Implicit Modifier — Elemental, Fire, Cold, Lightning, Resistance }\n+8(7-10)% to all Elemental Resistances\n--------\n",
        "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n+20% to Maximum Quality — Unscalable Value\n",
        "{ Prefix Modifier \"Consistent\" (Tier: 4) — Attack }\n+157(124-167) to Accuracy Rating\n",
        "{ Prefix Modifier \"Discharging\" (Tier: 2) — Damage, Elemental, Lightning, Attack }\nAdds 2(1-3) to 56(48-59) Lightning damage to Attacks\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical — 40% Increased }\nMinions have 24(21-25)% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical — 40% Increased }\nMinions have 33(29-36)% increased Critical Hit Chance\n",
        "{ Desecrated Suffix Modifier \"of the Panther\" (Tier: 4) — Attribute }\n+21(21-24) to Dexterity\n--------\nFractured Item\n",
    );

    let (st_ep, meta_ep) = poe2_craft_solver::state_from_parsed(
        &poe2_craft_solver::parse_poe2_item(emp_pre, &pdb).unwrap(),
    );
    let (st_e0, meta_e0) = poe2_craft_solver::state_from_parsed(
        &poe2_craft_solver::parse_poe2_item(emp_post_q0, &pdb).unwrap(),
    );
    let (st_e60, meta_e60) = poe2_craft_solver::state_from_parsed(
        &poe2_craft_solver::parse_poe2_item(emp_post_q60, &pdb).unwrap(),
    );
    let (st_a0, meta_a0) = poe2_craft_solver::state_from_parsed(
        &poe2_craft_solver::parse_poe2_item(apoc_q0, &pdb).unwrap(),
    );
    let (st_a40, meta_a40) = poe2_craft_solver::state_from_parsed(
        &poe2_craft_solver::parse_poe2_item(apoc_q40, &pdb).unwrap(),
    );

    // A. Empyrean Grip Q0 vs Q60: NEVER crash to 0.20d! Both see 54%/40% + 32% Amanamu at Q60%!
    let s_e0 = LiveSurfaceValuator::extract_state_stats(&st_e0, &meta_e0);
    let s_e60 = LiveSurfaceValuator::extract_state_stats(&st_e60, &meta_e60);
    assert_eq!(s_e0.minion_mod_count, 2, "Amanamu must NOT inflate minion_mod_count to 3");
    assert_eq!(s_e60.minion_mod_count, 2, "Q60 Amanamu must NOT inflate minion_mod_count to 3");
    assert_eq!(s_e0.minion_crit_chance, 54.0);
    assert_eq!(s_e60.minion_crit_chance, 54.0);
    assert_eq!(s_e0.minion_crit_damage, 40.0);
    assert_eq!(s_e60.minion_crit_damage, 40.0);

    let (_, v_e0_gross) = val.eval_state_checked(&st_e0, &meta_e0).expect("Empyrean Q0 eval");
    let (_, v_e60_gross) = val.eval_state_checked(&st_e60, &meta_e60).expect("Empyrean Q60 eval");
    assert!(
        (16.0..=30.0).contains(&v_e60_gross),
        "Q60 Empyrean Grip (54/40 + Amanamu) must price in 16-30d band (never 0.20d!), got {v_e60_gross:.2}d"
    );
    assert!(
        (v_e60_gross - v_e0_gross).abs() < 0.15,
        "Q0 projected gross ({v_e0_gross:.2}d) and Q60 actual ({v_e60_gross:.2}d) must match within 0.15d!"
    );
    let fin_e0 = compute_finishing_cost_for_state(&st_e0, &meta_e0, &pr).total_div;
    let fin_e60 = compute_finishing_cost_for_state(&st_e60, &meta_e60, &pr).total_div;
    assert!(fin_e0 > 1.5 && fin_e60 == 0.0, "Q0 charges 60x Necrotic ({fin_e0:.2}d), Q60 charges 0");
    assert_eq!(
        jewellery_catalyst_finish_step(&st_e0, &meta_e0),
        Some(("Necrotic Catalyst", 60, "Q60% Minion"))
    );
    assert_eq!(jewellery_catalyst_finish_step(&st_e60, &meta_e60), None);

    // B. Apocalypse Whorl Q0 vs Q40: NEVER crash to 0.03d, never dragged down by 1c Q0/Q20 rings!
    let (_, v_a0_gross) = val.eval_state_checked(&st_a0, &meta_a0).expect("Apoc Whorl Q0 eval");
    let (_, v_a40_gross) = val.eval_state_checked(&st_a40, &meta_a40).expect("Apoc Whorl Q40 eval");
    assert!(
        (9.5..=13.5).contains(&v_a40_gross),
        "Q40 Apocalypse Whorl (46/33) must price in 9.5-13.5d band (never 0.03d!), got {v_a40_gross:.2}d"
    );
    assert!(
        (v_a40_gross - v_a0_gross).abs() < 0.05,
        "Q0 projected gross ({v_a0_gross:.2}d) and Q40 actual ({v_a40_gross:.2}d) must match!"
    );
    let apoc_comps = val.matching_comps(&st_a40, &meta_a40, 5);
    assert!(!apoc_comps.is_empty());
    assert!(
        apoc_comps.iter().all(|c| c.price_div >= 9.0),
        "Apocalypse Whorl Q40 LIVE COMPS must show real Q40 10-12d comps (not 1c Q0/Q20 junk!), got {:?}",
        apoc_comps.iter().map(|c| c.price_div).collect::<Vec<_>>()
    );

    // C. Pre-Breach Empyrean Grip: prices in Q40 Dual-Crit band (NOT 1.00d!) and Expectimax
    //    recommends `#1 Essence of the Breach` (40% -> 60% Max Quality) with strong positive Net EV!
    let (_, v_ep_gross) = val.eval_state_checked(&st_ep, &meta_ep).expect("Pre-Breach Empyrean eval");
    assert!(
        (9.5..=13.5).contains(&v_ep_gross),
        "Pre-Breach Q40 Breach Ring Empyrean Grip must price in 9.5-13.5d Q40 band (not 1.00d!), got {v_ep_gross:.2}d"
    );
    let mut eng = poe2_craft_solver::CraftSolverEngine::from_parts(None, pdb, pr);
    let rep = eng
        .solve_item_with_valuator(emp_pre, 3, &val)
        .expect("solve Pre-Breach Empyrean Grip");
    let top = rep.ranked_lines.first().expect("non-empty ranked_lines");
    assert!(
        top.action.to_ascii_lowercase().contains("essence of the breach"),
        "Pre-Breach Empyrean Grip MUST recommend #1 Essence of the Breach (40% -> 60%), got {} (EV {:.2}d); all lines ({}): {:?}",
        top.action,
        top.ev_d,
        rep.ranked_lines.len(),
        rep.ranked_lines.iter().map(|l| (&l.kind, &l.action, l.cost_d, l.ev_d)).collect::<Vec<_>>()
    );
    assert!(
        top.gain_d >= 2.0,
        "Essence of the Breach on Pre-Breach Empyrean Grip must clear >= +2.0d net EV (got +{:.2}d, EV {:.2}d vs cur {:.2}d)",
        top.gain_d,
        top.ev_d,
        rep.current_value_d
    );

    // D. Post-Breach Empyrean Grip BEFORE Amanamu (2 dead prefixes + [FC] Breach) -> recommends
    //    `Sinistral Necromancy + Omen of the Liege` (Amanamu) at 0% risk to fractured Breach!
    let emp_post_no_amanamu = concat!(
        "Item Class: Rings\nRarity: Rare\nEmpyrean Grip\nBreach Ring\n--------\n",
        "Item Level: 82\n--------\n",
        "{ Implicit Modifier }\n+20% to Maximum Quality\n--------\n",
        "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n+20% to Maximum Quality — Unscalable Value\n",
        "{ Prefix Modifier \"Cerulean\" (Tier: 8) — Mana }\n+61(55-64) to maximum Mana\n",
        "{ Prefix Modifier \"Blurred\" (Tier: 5) — Evasion }\n+95(80-107) to Evasion Rating\n",
        "{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical }\nMinions have 25(21-25)% increased Critical Damage Bonus\n",
        "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical }\nMinions have 34(29-36)% increased Critical Hit Chance\n",
        "{ Suffix Modifier \"of the Tempest\" (Tier: 4) — Elemental, Lightning, Resistance }\n+28(26-30)% to Lightning Resistance\n--------\nFractured Item\n",
    );
    let (st_eno, meta_eno) = poe2_craft_solver::state_from_parsed(
        &poe2_craft_solver::parse_poe2_item(emp_post_no_amanamu, eng.poe2db()).unwrap(),
    );
    let (_, v_eno_gross) = val
        .eval_state_checked(&st_eno, &meta_eno)
        .expect("Post-Breach no-Amanamu eval");
    assert!(
        v_e0_gross > v_eno_gross + 1.0,
        "Adding Amanamu Minion Damage on Q60 Empyrean Grip must strictly increase value ({v_e0_gross:.2}d vs {v_eno_gross:.2}d)"
    );
    let rep_am = eng
        .solve_item_with_valuator(emp_post_no_amanamu, 3, &val)
        .expect("solve Post-Breach no-Amanamu Empyrean Grip");
    let top_am = rep_am.ranked_lines.first().expect("non-empty ranked_lines");
    assert!(
        top_am.kind == "LORD_DESEC" || top_am.action.to_ascii_lowercase().contains("liege"),
        "Post-Breach Empyrean Grip with 2 dead prefixes MUST recommend #1 Sinistral Necromancy + Omen of the Liege (Amanamu), got {} ({})",
        top_am.action,
        top_am.kind
    );
}

#[test]
fn p1_7_p1_9_p1_13_p1_15_jewellery_amulet_dual_attr_all_skills_and_thin_stratum_regressions() {
    // 1. P1 #7 — Pure-Minion Amulet MUST NOT double-subtract cast_speed & crit_score!
    let minion_amu_json = serde_json::json!({
        "id": "amu_min_nodbl",
        "item": {
            "name": "Brood Locket",
            "baseType": "Solar Amulet",
            "ilvl": 82,
            "corrupted": false,
            "implicitMods": ["+15 to Spirit"],
            "explicitMods": [
                "+3 to Level of all Minion Skills",
                "50% increased maximum Energy Shield",
                "+40% to Fire Resistance",
                "20% increased Cast Speed",
                "40% increased Critical Hit Chance"
            ]
        },
        "listing": { "indexed": "2026-12-25T08:00:00Z", "price": { "amount": 18.0, "currency": "divine" } }
    });
    let parsed_min = parse_trade2_surface_entry(&minion_amu_json, 25.0, 250.0, "a_minion3_spirit")
        .expect("parse pure-minion amulet");
    // 50 * 1.45 + 40 = 112.5 (cast_speed & crit_score already zeroed in parse.rs!)
    assert!(
        (parsed_min.eff_res_score - 112.5).abs() < 0.2,
        "parse.rs should score 112.5, got {}",
        parsed_min.eff_res_score
    );
    let val_min = LiveSurfaceValuator::from_listings("Amulet", vec![parsed_min.clone()]);
    let comps = val_min.matching_comps(
        &CraftState::from_slice(&[pack_mod(1, FAM_MINION, 1, 75, 3, 0)]),
        &ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 82,
            ..ItemMeta::default()
        },
        1,
    );
    assert_eq!(comps.len(), 1);
    assert!(
        (comps[0].eff_res_score - 112.5).abs() < 0.2,
        "listing_eff_score_for_slot must NOT double-subtract cast_speed/crit_score (expected 112.5, got {})",
        comps[0].eff_res_score
    );

    // 2. P1 #13 — Dual-attribute lines (explicit AND implicit) must credit BOTH attributes!
    let dual_attr_json = serde_json::json!({
        "id": "amu_dual_attr",
        "item": {
            "name": "Agate Charm",
            "baseType": "Agate Amulet",
            "ilvl": 82,
            "corrupted": false,
            "implicitMods": ["+20 to Strength and Intelligence"],
            "explicitMods": [
                "+18 to Strength and Dexterity",
                "+22 to Dexterity and Intelligence"
            ]
        },
        "listing": { "indexed": "2026-12-25T08:00:00Z", "price": { "amount": 2.0, "currency": "divine" } }
    });
    let parsed_da = parse_trade2_surface_entry(&dual_attr_json, 25.0, 250.0, "a_spirit45")
        .expect("parse dual-attribute amulet");
    assert_eq!(parsed_da.str_attr, 38.0, "20 (imp) + 18 (exp) = 38 STR");
    assert_eq!(parsed_da.dex_attr, 40.0, "18 (exp) + 22 (exp) = 40 DEX");
    // Combined attr score in int_attr: imp(20+20) + exp1(18+18) + exp2(22+22) = 120
    assert_eq!(parsed_da.int_attr, 120.0, "all 6 halves of dual-attr mods must credit int_attr");

    // 3. P1 #9 — `+3 to Level of all Skills` Amulet must extract `all_skills`, populate f15,
    //    stratify separately from `+0 Skill`, and evaluate against `+3` skill strata (NOT +0 junk)!
    let mut amu_listings = Vec::new();
    for i in 0..4 {
        amu_listings.push(SurfaceListing {
            id: format!("junk0_{i}"),
            base_type: "Solar Amulet".into(),
            ilvl: 82,
            spirit: 40.0 + (i as f64) * 2.0,
            proj_es: 40.0 + (i as f64) * 2.0,
            ele_res: 40.0,
            eff_res_score: 40.0,
            price_div: 0.5,
            source_query: "a_spirit45".into(),
            ..Default::default()
        });
        amu_listings.push(SurfaceListing {
            id: format!("sp3_{i}"),
            base_type: "Solar Amulet".into(),
            ilvl: 82,
            spell_skills: 3,
            spirit: 40.0 + (i as f64) * 2.0,
            proj_es: 40.0 + (i as f64) * 2.0,
            ele_res: 40.0,
            eff_res_score: 40.0,
            price_div: 25.0 + (i as f64) * 2.0,
            source_query: "a_spell3_spirit".into(),
            ..Default::default()
        });
    }
    let val_amu = LiveSurfaceValuator::from_listings("Amulet", amu_listings);
    let all_sk_tok = pack_mod(1, FAM_DEAD_S, 1, 82, 3, 0);
    let mut meta_all_sk = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        ..ItemMeta::default()
    };
    meta_all_sk.root_mod_fam_hashes[0] = (all_sk_tok, fnv1a_lower_hash("IncreaseSocketedGemLevel"));
    let st_all_sk = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 1, 80, 44, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        all_sk_tok,
    ]);
    let (_, all_sk_fair) = val_amu
        .eval_state_checked(&st_all_sk, &meta_all_sk)
        .expect("+3 All Skills Amulet must evaluate against +3 skill strata");
    assert!(
        all_sk_fair >= 20.0,
        "+3 All Skills Amulet must NOT fall into +0 Skill 0.5d junk stratum (got {all_sk_fair:.2}d)"
    );

    // 4. P1 #9 — `ele_dmg_inc` & `cooldown_recovery` extraction in `extract.rs`!
    let ring_ele_tok = pack_mod(0, FAM_SPELL_DMG, 1, 75, 38, 0);
    let mut meta_ring_ele = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 82,
        ..ItemMeta::default()
    };
    meta_ring_ele.root_mod_fam_hashes[0] = (ring_ele_tok, fnv1a_lower_hash("ColdDamagePercentage"));
    let st_ring_ele = CraftState::from_slice(&[ring_ele_tok]);
    let stats_ring = LiveSurfaceValuator::extract_state_stats(&st_ring_ele, &meta_ring_ele);
    assert_eq!(stats_ring.ele_dmg_inc, 38.0, "Ring ColdDamagePercentage must populate ele_dmg_inc");

    let belt_cdr_tok = pack_mod(0, FAM_DEAD_P, 1, 75, 22, 0);
    let mut meta_belt_cdr = ItemMeta {
        slot_id: SLOT_BELT,
        ilvl: 82,
        ..ItemMeta::default()
    };
    meta_belt_cdr.root_mod_fam_hashes[0] = (belt_cdr_tok, fnv1a_lower_hash("CooldownRecovery"));
    let stats_belt = LiveSurfaceValuator::extract_state_stats(
        &CraftState::from_slice(&[belt_cdr_tok]),
        &meta_belt_cdr,
    );
    assert_eq!(stats_belt.cooldown_recovery, 22.0, "Belt CDR must populate cooldown_recovery");

    // 5. P1 #15b — 3-listing Amulet stratum: 1 overpriced outlier right on the query must NOT
    //    monopolize 100% weight (`an == 1`)!
    let thin_amu = vec![
        SurfaceListing {
            id: "a1".into(),
            base_type: "Solar Amulet".into(),
            ilvl: 82,
            minion_skills: 3,
            spirit: 30.0,
            proj_es: 30.0,
            ele_res: 20.0,
            eff_res_score: 20.0,
            price_div: 6.0,
            source_query: "a_minion3_spirit".into(),
            ..Default::default()
        },
        SurfaceListing {
            id: "a2".into(),
            base_type: "Solar Amulet".into(),
            ilvl: 82,
            minion_skills: 3,
            spirit: 32.0,
            proj_es: 32.0,
            ele_res: 22.0,
            eff_res_score: 22.0,
            price_div: 7.0,
            source_query: "a_minion3_spirit".into(),
            ..Default::default()
        },
        SurfaceListing {
            id: "a3_overpriced".into(),
            base_type: "Solar Amulet".into(),
            ilvl: 82,
            minion_skills: 3,
            spirit: 55.0,
            proj_es: 55.0,
            ele_res: 90.0,
            eff_res_score: 90.0,
            price_div: 180.0, // lone 180d listing right on the query!
            source_query: "a_minion3_spirit".into(),
            ..Default::default()
        },
    ];
    let val_thin_amu = LiveSurfaceValuator::from_listings("Amulet", thin_amu);
    let st_amu_q = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 1, 80, 55, 0),
        pack_mod(1, FAM_MINION, 1, 75, 3, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 45, 0),
        pack_mod(1, FAM_GOOD_RES, 1, 75, 45, 0),
    ]);
    let (_, thin_amu_fair) = val_thin_amu
        .eval_state_checked(
            &st_amu_q,
            &ItemMeta {
                slot_id: SLOT_AMULET,
                ilvl: 82,
                ..ItemMeta::default()
            },
        )
        .unwrap();
    assert!(
        thin_amu_fair < 90.0,
        "Single 180d listing in a 3-listing Amulet stratum must NOT monopolize 100% weight, got {thin_amu_fair:.2}d"
    );
}



