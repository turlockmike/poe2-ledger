//! Live surface unit & regression tests for Weapons, Quivers, and Jewels
//! (Sceptre, Two-Hand Sword, Crossbow, Bow, Quarterstaff, Wand, Quiver, Jewel).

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
fn two_hand_sword_surface_queries_parsing_covers_and_monotonic_valuation() {
    assert!(is_live_surface_supported("Two-Hand Sword"));
    assert!(is_live_surface_supported("two_hand_sword"));
    assert!(is_live_surface_supported("2h sword"));
    assert_eq!(SUPPORTED_SURFACE_SLOTS.len(), 21);

    // 1. Verify Trade2 query construction: weapon.twosword, securable, price asc, <= 4 verified stat filters
    let specs = two_hand_sword_query_specs();
    assert_eq!(specs.len(), 7);
    let tags: Vec<&str> = specs.iter().map(|s| s.tag).collect();
    assert_eq!(
        tags,
        vec![
            "tws_2s_pdps650_melee4",
            "tws_2s_pdps550_atk3",
            "tws_2s_pdps700_atk3",
            "tws_2s_pdps850",
            "tws_3s_pdps700",
            "tws_2s_pdps550_noskill",
            "tws_2s_pdps700_base",
        ]
    );
    let allowed_ids: HashSet<&str> = [
        "explicit.stat_3035140377",
        "crafted.stat_3035140377",
        "explicit.stat_9187492",
        "fractured.stat_9187492",
    ]
    .into_iter()
    .collect();
    for spec in &specs {
        assert_eq!(spec.body["query"]["status"]["option"], "securable");
        assert_eq!(spec.body["sort"]["price"], "asc");
        assert_eq!(
            spec.body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "weapon.twosword"
        );
        assert_eq!(
            spec.body["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
            "nonunique"
        );
        if spec.tag == "tws_2s_pdps700_base" {
            assert!(
                spec.body["query"]["filters"]["equipment_filters"]["filters"]["pdps"].is_null(),
                "clean base spec tws_2s_pdps700_base must omit min_pdps so clean i82 bases populate clean_base_floor_div"
            );
        } else {
            assert!(
                spec.body["query"]["filters"]["equipment_filters"]["filters"]["pdps"]["min"]
                    .as_u64()
                    .is_some_and(|v| v >= 550)
            );
        }
        let mut n_stat_filters = 0usize;
        if let Some(groups) = spec.body["query"]["stats"].as_array() {
            for g in groups {
                if let Some(fs) = g["filters"].as_array() {
                    n_stat_filters += fs.len();
                    for f in fs {
                        let id = f["id"].as_str().unwrap_or("");
                        assert!(
                            allowed_ids.contains(id),
                            "2H Sword query {} used unverified stat id '{}'",
                            spec.tag,
                            id
                        );
                    }
                }
            }
        }
        assert!(
            n_stat_filters <= 4,
            "2H Sword query {} exceeded 4 unauth stat filters: {}",
            spec.tag,
            n_stat_filters
        );
    }

    // 2. Verify Trade2 JSON parsing on a 2H Sword with pDPS, 2S, +3 Attack (crafted Battle), and Ready Stance
    let entry = serde_json::json!({
        "id": "tws_1",
        "item": {
            "name": "Brimstone Edge",
            "baseType": "Vicious Greatsword",
            "ilvl": 82,
            "sockets": [{"group": 0, "type": "rune"}, {"group": 0, "type": "rune"}],
            "properties": [{"name": "Quality", "values": [["+20%", 1]]}],
            "corrupted": false,
            "extended": { "dps": 765.0, "pdps": 740.0, "subcategories": ["twosword"] },
            "explicitMods": [
                { "description": "182% increased Physical Damage", "domain": "explicit" },
                { "description": "22% increased Attack Speed", "domain": "explicit" },
                { "description": "+3 to Level of all Attack Skills", "domain": "crafted" },
                { "description": "Attacks from Ready Stance deal 95% increased Damage", "domain": "desecrated" }
            ]
        },
        "listing": { "indexed": "2026-12-21T10:00:00Z", "price": { "amount": 38.0, "currency": "divine" } }
    });
    let parsed = parse_trade2_surface_entry(&entry, 22.5, 250.0, "tws_2s_pdps700_skill")
        .expect("parse 2H Sword entry");
    assert_eq!(parsed.sockets, 2);
    assert_eq!(parsed.proj_es, 740.0);
    assert_eq!(parsed.melee_skills, 3);
    assert!(parsed.has_ready_stance());
    assert!(parsed.eff_res_score >= 120.0);

    // 3. Build offline Two-Hand Sword surface across pDPS 550..900, 2S/3S, and +0/+3/+5 skills
    let mk_sw = |id: &str, socks: u8, pdps: f64, skill: u8, ready: f64, price: f64, q: &str| {
        let eff = compute_two_hand_sword_suffix_score(18.0, 20.0, 0.0, ready, 0.0);
        SurfaceListing {
            id: id.into(),
            name: format!("Sword {id}"),
            base_type: "Vicious Greatsword".into(),
            ilvl: 82,
            sockets: socks,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: pdps,
            proj_es: pdps,
            ele_res: 0.0,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: skill,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 18.0,
            es_recharge: 0.0,
            crit_score: 20.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: ready,
            spirit: 0.0,
            quality: 20,
            eff_res_score: eff,
            fractured: false,
            crafted: skill == 3,
            desecrated: ready > 0.0,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.1}d"),
            indexed_utc: String::new(),
            key_stats: format!("{pdps:.0} pDPS · {socks}S · +{skill} Melee"),
            source_query: q.into(),
            ..Default::default()
        }
    };
    let listings = vec![
        // 2S +3 Attack across 550..850 pDPS
        mk_sw("s1", 2, 560.0, 3, 0.0, 4.0, "tws_2s_pdps550_skill"),
        mk_sw("s2", 2, 600.0, 3, 0.0, 6.0, "tws_2s_pdps550_skill"),
        mk_sw("s3", 2, 700.0, 3, 0.0, 18.0, "tws_2s_pdps700_skill"),
        mk_sw("s4", 2, 740.0, 3, 0.0, 24.0, "tws_2s_pdps700_skill"),
        mk_sw("s5", 2, 820.0, 3, 0.0, 38.0, "tws_2s_pdps850"),
        mk_sw("s6", 2, 870.0, 3, 0.0, 52.0, "tws_2s_pdps850"),
        // 2S +5 Melee
        mk_sw("m1", 2, 700.0, 5, 0.0, 26.0, "tws_2s_pdps700_skill"),
        mk_sw("m2", 2, 730.0, 5, 0.0, 32.0, "tws_2s_pdps700_skill"),
        mk_sw("m3", 2, 760.0, 5, 0.0, 38.0, "tws_2s_pdps700_skill"),
        mk_sw("m4", 2, 810.0, 5, 0.0, 50.0, "tws_2s_pdps850"),
        // 3S +3 Attack
        mk_sw("t1", 3, 710.0, 3, 0.0, 36.0, "tws_3s_pdps700"),
        mk_sw("t2", 3, 740.0, 3, 0.0, 44.0, "tws_3s_pdps700"),
        mk_sw("t3", 3, 780.0, 3, 0.0, 56.0, "tws_3s_pdps700"),
        mk_sw("t4", 3, 820.0, 3, 0.0, 70.0, "tws_3s_pdps700"),
        // 2S 0-Skill
        mk_sw("n1", 2, 580.0, 0, 0.0, 1.5, "tws_2s_pdps550_noskill"),
        mk_sw("n2", 2, 660.0, 0, 0.0, 4.0, "tws_2s_pdps550_noskill"),
        mk_sw("n3", 2, 720.0, 0, 0.0, 9.0, "tws_2s_pdps550_noskill"),
        mk_sw("n4", 2, 760.0, 0, 0.0, 12.0, "tws_2s_pdps550_noskill"),
    ];
    let val = LiveSurfaceValuator::from_listings("Two-Hand Sword", listings);

    let meta_low = ItemMeta {
        slot_id: SLOT_TWO_HAND_SWORD,
        base_es: 580,
        base_ev: 580,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let meta_hi = ItemMeta {
        base_es: 760,
        base_ev: 760,
        ..meta_low
    };
    let meta_3s = ItemMeta {
        sockets: 3,
        ..meta_hi
    };
    assert!(val.covers_item(&meta_low));
    assert!(val.covers_item(&meta_3s));

    let st_atk3 = CraftState::from_slice(&[
        pack_mod(1, FAM_MELEE_LVL, 1, 82, 3, FLG_CRAFTED),
        pack_mod(1, FAM_ATK_SPEED, 1, 77, 18, 0),
    ]);
    let st_melee5 = CraftState::from_slice(&[
        pack_mod(1, FAM_MELEE_LVL, 1, 82, 5, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 77, 18, 0),
    ]);

    let (_, v_580_atk3) = val.eval_state(&st_atk3, &meta_low);
    let (_, v_760_atk3) = val.eval_state(&st_atk3, &meta_hi);
    let (_, v_760_melee5) = val.eval_state(&st_melee5, &meta_hi);
    let (_, v_760_3s) = val.eval_state(&st_atk3, &meta_3s);

    assert!(
        v_760_atk3 > v_580_atk3 + 10.0,
        "760 pDPS +3 Atk ({v_760_atk3}d) must strongly outprice 580 pDPS +3 Atk ({v_580_atk3}d)"
    );
    assert!(
        v_760_melee5 > v_760_atk3,
        "760 pDPS +5 Melee ({v_760_melee5}d) must beat +3 Attack ({v_760_atk3}d)"
    );
    assert!(
        v_760_3s > v_760_atk3 + 10.0,
        "3S 760 pDPS ({v_760_3s}d) must strongly beat 2S 760 pDPS ({v_760_atk3}d)"
    );
    assert!(!val.matching_comps(&st_atk3, &meta_hi, 3).is_empty());
    assert!(!val.strata_summaries().is_empty());
}


#[test]
fn crossbow_surface_queries_parsing_covers_and_monotonic_650_vs_450_dps_proj5() {
    assert!(is_live_surface_supported("Crossbow"));
    assert!(is_live_surface_supported("crossbows"));
    assert!(is_live_surface_supported("xbow"));

    // 1. Verify Trade2 query construction: weapon.crossbow, securable, price asc, <= 4 verified stat filters
    let specs = crossbow_query_specs();
    assert_eq!(specs.len(), 7);
    let tags: Vec<&str> = specs.iter().map(|s| s.tag).collect();
    assert_eq!(
        tags,
        vec![
            "xb_2s_dps450_proj5",
            "xb_2s_dps450_proj5_grenade",
            "xb_2s_dps600_proj5",
            "xb_2s_dps750_proj5",
            "xb_2s_dps600_proj5_desec",
            "xb_2s_dps600_noproj",
            "xb_2s_i81_base",
        ]
    );
    let allowed_ids: HashSet<&str> = [
        "explicit.stat_1202301673",
        "fractured.stat_1202301673",
        "desecrated.stat_538981065",
        "desecrated.stat_2250681686",
    ]
    .into_iter()
    .collect();
    for spec in &specs {
        assert_eq!(spec.body["query"]["status"]["option"], "securable");
        assert_eq!(spec.body["sort"]["price"], "asc");
        assert_eq!(
            spec.body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "weapon.crossbow"
        );
        assert_eq!(
            spec.body["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
            "nonunique"
        );
        if spec.tag == "xb_2s_i81_base" {
            assert!(
                spec.body["query"]["filters"]["misc_filters"]["filters"]["ilvl"]["min"]
                    .as_u64()
                    .is_some_and(|v| v >= 81)
            );
        } else {
            assert!(
                spec.body["query"]["filters"]["equipment_filters"]["filters"]["dps"]["min"]
                    .as_u64()
                    .is_some_and(|v| v >= 450)
            );
        }
        let mut n_stat_filters = 0usize;
        if let Some(groups) = spec.body["query"]["stats"].as_array() {
            for g in groups {
                if let Some(fs) = g["filters"].as_array() {
                    n_stat_filters += fs.len();
                    for f in fs {
                        let id = f["id"].as_str().unwrap_or("");
                        assert!(
                            allowed_ids.contains(id),
                            "Crossbow query {} used unverified stat id '{}'",
                            spec.tag,
                            id
                        );
                    }
                }
            }
        }
        assert!(
            n_stat_filters <= 4,
            "Crossbow query {} exceeded 4 unauth stat filters: {}",
            spec.tag,
            n_stat_filters
        );
    }

    // 2. Verify Trade2 JSON parsing on a Crossbow with 670 DPS, 2S, +5 Proj, and Grenade Cooldown
    let entry = serde_json::json!({
        "id": "xb_1",
        "item": {
            "name": "Honour Core",
            "baseType": "Infernal Crossbow",
            "ilvl": 82,
            "sockets": [{"group": 0, "type": "rune"}, {"group": 0, "type": "rune"}],
            "properties": [{"name": "Quality", "values": [["+20%", 1]]}],
            "corrupted": false,
            "extended": { "dps": 672.0, "pdps": 280.0, "subcategories": ["crossbow"] },
            "explicitMods": [
                { "description": "Adds 117 to 182 Fire Damage", "domain": "explicit" },
                { "description": "+5 to Level of all Projectile Skills", "domain": "explicit" },
                { "description": "Grenade Skills have +1 Cooldown Uses", "domain": "desecrated" }
            ]
        },
        "listing": { "indexed": "2026-12-21T10:00:00Z", "price": { "amount": 28.0, "currency": "divine" } }
    });
    let parsed = parse_trade2_surface_entry(&entry, 22.5, 250.0, "xb_2s_dps600_proj5_desec")
        .expect("parse Crossbow entry");
    assert_eq!(parsed.sockets, 2);
    // Un-runed 2S Crossbow (listed 672 DPS, 280 pDPS) normalizes to Q20 + 2x 25% Weapon Iron Runes (+50% phys -> 812 DPS)
    assert_eq!(parsed.listed_es, 672.0);
    assert!(
        parsed.proj_es >= 800.0 && parsed.proj_es <= 825.0,
        "2S un-runed Crossbow should normalize to Q20 + 2x 25% Weapon Iron Runes, got {}",
        parsed.proj_es
    );
    assert_eq!(parsed.proj_skills, 5);
    assert!(parsed.has_grenade_mod());
    assert!(parsed.eff_res_score >= 60.0);

    // When 2x 25% Weapon Iron Runes are ALREADY socketed, normalization preserves exact 672 DPS without double-counting
    let mut entry_runed = entry.clone();
    entry_runed["item"]["runeMods"] = serde_json::json!([
        "25% increased Physical Damage",
        "25% increased Physical Damage"
    ]);
    let parsed_runed =
        parse_trade2_surface_entry(&entry_runed, 22.5, 250.0, "xb_2s_dps600_proj5_desec")
            .expect("parse runed Crossbow entry");
    assert_eq!(parsed_runed.proj_es, 672.0);

    // 3. Build offline Crossbow surface matching live PoE2 1.0 market cliff:
    //    450-500 DPS +5 Proj (~1-2d) vs 650+ DPS +5 Proj (~15-22d) vs +Grenade (~30-42d)
    let mk_xb = |id: &str, dps: f64, proj: u8, grenade: f64, price: f64, q: &str| {
        let eff = compute_crossbow_suffix_score(0.0, 0.0, 20.0, grenade, 0.0);
        SurfaceListing {
            id: id.into(),
            name: format!("Xbow {id}"),
            base_type: "Infernal Crossbow".into(),
            ilvl: 82,
            sockets: 2,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: grenade > 0.0,
            listed_es: dps,
            proj_es: dps,
            ele_res: 0.0,
            chaos_res: 0.0,
            int_attr: 20.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: proj,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: grenade,
            spirit: 0.0,
            quality: 20,
            eff_res_score: eff,
            fractured: false,
            crafted: false,
            desecrated: grenade > 0.0,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.1}d"),
            indexed_utc: String::new(),
            key_stats: if grenade > 0.0 {
                format!("{dps:.0} DPS · +{proj} Proj · Grenade")
            } else {
                format!("{dps:.0} DPS · +{proj} Proj")
            },
            source_query: q.into(),
            ..Default::default()
        }
    };
    let listings = vec![
        // 450..780 DPS +5 Proj (no Grenade)
        mk_xb("x1", 450.0, 5, 0.0, 1.0, "xb_2s_dps450_proj5"),
        mk_xb("x2", 470.0, 5, 0.0, 1.4, "xb_2s_dps450_proj5"),
        mk_xb("x3", 500.0, 5, 0.0, 2.2, "xb_2s_dps450_proj5"),
        mk_xb("x4", 620.0, 5, 0.0, 13.0, "xb_2s_dps600_proj5"),
        mk_xb("x5", 660.0, 5, 0.0, 17.0, "xb_2s_dps600_proj5"),
        mk_xb("x6", 700.0, 5, 0.0, 22.0, "xb_2s_dps600_proj5"),
        mk_xb("x7", 760.0, 5, 0.0, 34.0, "xb_2s_dps750_proj5"),
        mk_xb("x8", 800.0, 5, 0.0, 44.0, "xb_2s_dps750_proj5"),
        // 620..760 DPS +5 Proj + Grenade
        mk_xb("g1", 630.0, 5, 65.0, 26.0, "xb_2s_dps600_proj5_desec"),
        mk_xb("g2", 665.0, 5, 65.0, 32.0, "xb_2s_dps600_proj5_desec"),
        mk_xb("g3", 700.0, 5, 65.0, 38.0, "xb_2s_dps600_proj5_desec"),
        mk_xb("g4", 750.0, 5, 65.0, 48.0, "xb_2s_dps600_proj5_desec"),
        // 0-Proj baseline
        mk_xb("n1", 620.0, 0, 0.0, 2.5, "xb_2s_dps600_noproj"),
        mk_xb("n2", 660.0, 0, 0.0, 4.0, "xb_2s_dps600_noproj"),
        mk_xb("n3", 710.0, 0, 0.0, 6.0, "xb_2s_dps600_noproj"),
        mk_xb("n4", 760.0, 0, 0.0, 9.0, "xb_2s_dps600_noproj"),
    ];
    let val = LiveSurfaceValuator::from_listings("Crossbow", listings);

    let meta_450 = ItemMeta {
        slot_id: SLOT_CROSSBOW,
        base_es: 450,
        base_ev: 220,
        base_ar: 230,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let meta_660 = ItemMeta {
        base_es: 660,
        base_ev: 300,
        base_ar: 360,
        ..meta_450
    };
    assert!(val.covers_item(&meta_450));
    assert!(val.covers_item(&meta_660));

    let st_proj5 = CraftState::from_slice(&[
        pack_mod(1, FAM_PROJ_LVL, 1, 81, 5, 0),
        pack_mod(1, FAM_GOOD_INT, 2, 66, 20, 0),
    ]);
    let st_proj5_grenade = CraftState::from_slice(&[
        pack_mod(0, FAM_BOW_PROJ_DMG, 1, 65, 60, 0),
        pack_mod(1, FAM_PROJ_LVL, 1, 81, 5, 0),
        pack_mod(1, FAM_GOOD_INT, 2, 66, 20, 0),
    ]);

    let (_, v_450_p5) = val.eval_state(&st_proj5, &meta_450);
    let (_, v_660_p5) = val.eval_state(&st_proj5, &meta_660);
    let (_, v_660_p5_grenade) = val.eval_state(&st_proj5_grenade, &meta_660);

    assert!(
        v_660_p5 > v_450_p5 + 10.0,
        "660 DPS +5 Proj ({v_660_p5}d) MUST strongly outprice 450 DPS +5 Proj ({v_450_p5}d)"
    );
    assert!(
        v_660_p5_grenade > v_660_p5 + 8.0,
        "660 DPS +5 Proj + Grenade ({v_660_p5_grenade}d) MUST outprice raw 660 DPS +5 Proj ({v_660_p5}d)"
    );
    assert!(!val.matching_comps(&st_proj5, &meta_660, 3).is_empty());
    assert!(!val.strata_summaries().is_empty());
}


#[test]
fn wave3b_sceptre_uses_real_spirit_and_ally_speed_stat_ids_and_guards_100sp_ceiling() {
    let specs = sceptre_query_specs();
    let body_dump = specs
        .iter()
        .map(|s| s.body.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        body_dump.contains(STAT_PCT_SPIRIT_EXP) && body_dump.contains(STAT_ALLY_ATK_SPEED_EXP),
        "sceptre_query_specs must query #% increased Spirit and Allies Attack Speed (not Jewel minion speed!)"
    );
    assert!(
        !body_dump.contains(STAT_MINION_SPEED_EXP),
        "sceptre_query_specs must NOT use Jewel-only STAT_MINION_SPEED_EXP"
    );

    // Truncated 100-Spirit +4 Minion surface MUST signal fallback (None) on a 60% Spirit +4 Minion Sceptre
    let mk_sc = |id: &str, sp: f64, price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Sceptre {id}"),
        base_type: "Rattling Sceptre".into(),
        ilvl: 82,
        sockets: 1,
        ms: 0,
        has_horror: false,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: sp,
        proj_es: sp,
        ele_res: 0.0,
        chaos_res: 0.0,
        int_attr: 20.0,
        rarity: 0.0,
        minion_skills: 4,
        spell_skills: 0,
        melee_skills: 0,
        proj_skills: 0,
        cast_speed: 0.0,
        atk_speed: 0.0,
        es_recharge: 0.0,
        crit_score: 0.0,
        more_spell_dmg: 0.0,
        flat_atk_dmg: 0.0,
        spirit: sp,
        quality: 20,
        eff_res_score: 25.0,
        fractured: false,
        crafted: false,
        desecrated: false,
        corrupted: false,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.2}d"),
        indexed_utc: String::new(),
        key_stats: "+4 to Level of all Minion Skills".into(),
        source_query: "sc_m4_all".into(),
        ..Default::default()
    };
    let val_low = LiveSurfaceValuator::from_listings(
        "Sceptre",
        vec![
            mk_sc("s1", 100.0, 0.02),
            mk_sc("s2", 100.0, 0.03),
            mk_sc("s3", 100.0, 0.03),
            mk_sc("s4", 100.0, 0.03),
        ],
    );
    let meta = ItemMeta {
        slot_id: SLOT_SCEPTRE,
        ilvl: 82,
        sockets: 1,
        quality: 20,
        sceptre_base_tier: SCEPTRE_TIER_RATTLING,
        ..ItemMeta::default()
    };
    let st_m4_sp60 = CraftState::from_slice(&[
        pack_mod(0, FAM_MINION, 1, 78, 4, 0),
        pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 60, 0),
    ]);
    assert!(
        val_low.eval_state_checked(&st_m4_sp60, &meta).is_none(),
        "192-Spirit +4 Minion Sceptre above 100-Spirit ceiling MUST return None (fallback to GBDT)"
    );
}


#[test]
fn wave4a_bricked_rare_crossbows_never_pollute_clean_base_floor() {
    let mk_xb = |id: &str, dps: f64, price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Xbow {id}"),
        base_type: "Desolate Crossbow".into(),
        ilvl: 82,
        sockets: 2,
        ms: 0,
        has_horror: false,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: dps,
        proj_es: dps,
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
        quality: 20,
        eff_res_score: 0.0,
        fractured: false,
        crafted: false,
        desecrated: false,
        corrupted: false,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.3}d"),
        indexed_utc: String::new(),
        key_stats: format!("{dps:.0} DPS"),
        source_query: "xb_2s_i81_base".into(),
        ..Default::default()
    };
    // 480-DPS bricked 1ex rares must NOT set clean_base_floor_div to 0.05d!
    let val = LiveSurfaceValuator::from_listings(
        "Crossbow",
        vec![
            mk_xb("r1", 480.0, 0.005),
            mk_xb("r2", 500.0, 0.007),
            mk_xb("r3", 520.0, 0.010),
        ],
    );
    assert_eq!(val.clean_base_floor_div(), 0.0);
    let st_norm = CraftState::empty().with_rarity(poe2_craft_solver::state::RARITY_NORMAL);
    let meta_xb = ItemMeta {
        slot_id: SLOT_CROSSBOW,
        ilvl: 82,
        sockets: 2,
        actual_sockets: 2,
        ..ItemMeta::default()
    };
    assert!(
        val.base_floor_d(&st_norm, &meta_xb) >= 0.20,
        "clean 2S i82 Crossbow base floor must not be crushed to 0.05d by bricked rares"
    );
}


#[test]
fn wave4b_unobserved_skill_tiers_return_none_across_amulet_crossbow_and_two_hand_sword() {
    let mk_base = |id: &str, base: &str, sk: u8, es: f64, price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Item {id}"),
        base_type: base.into(),
        ilvl: 82,
        sockets: sk,
        ms: 0,
        has_horror: false,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: es,
        proj_es: es,
        ele_res: 40.0,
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
        quality: 20,
        eff_res_score: 40.0,
        fractured: false,
        crafted: false,
        desecrated: false,
        corrupted: false,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.2}d"),
        indexed_utc: String::new(),
        key_stats: String::new(),
        source_query: "test".into(),
        ..Default::default()
    };

    // 1. Amulet: only 0-skill and +3 Spell exist -> +1 Spell, +2 Spell, and +3 Minion MUST return None
    let mut amu_ls = Vec::new();
    for (idx, (sp, p0, p3)) in [(0.0, 0.05, 8.0), (25.0, 0.25, 16.0), (50.0, 2.0, 35.0)]
        .into_iter()
        .enumerate()
    {
        let mut l0 = mk_base(&format!("a0_{idx}"), "Amber Amulet", 0, sp, p0);
        l0.spirit = sp;
        amu_ls.push(l0);
        let mut l3 = mk_base(&format!("a3_{idx}"), "Amber Amulet", 0, sp, p3);
        l3.spirit = sp;
        l3.spell_skills = 3;
        amu_ls.push(l3);
    }
    let val_amu = LiveSurfaceValuator::from_listings("Amulet", amu_ls);
    let meta_amu = ItemMeta { slot_id: SLOT_AMULET, ilvl: 82, ..ItemMeta::default() };
    let st_sp1 = CraftState::from_slice(&[pack_mod(1, FAM_SPELL_LVL, 3, 25, 1, 0)]);
    let st_sp2 = CraftState::from_slice(&[pack_mod(1, FAM_SPELL_LVL, 2, 55, 2, 0)]);
    let st_min3 = CraftState::from_slice(&[pack_mod(1, FAM_MINION, 1, 75, 3, 0)]);
    assert!(val_amu.eval_state_checked(&st_sp1, &meta_amu).is_none());
    assert!(val_amu.eval_state_checked(&st_sp2, &meta_amu).is_none());
    assert!(val_amu.eval_state_checked(&st_min3, &meta_amu).is_none());

    // 2. Crossbow: only 2S 0-Proj and 2S +5 Proj exist -> +3/+4 Proj and 1S MUST return None
    let mut xb_ls = Vec::new();
    for (idx, (dps, p0, p5)) in [(500.0, 0.5, 4.0), (650.0, 3.0, 18.0), (750.0, 8.0, 35.0)]
        .into_iter()
        .enumerate()
    {
        xb_ls.push(mk_base(&format!("x0_{idx}"), "Desolate Crossbow", 2, dps, p0));
        let mut l5 = mk_base(&format!("x5_{idx}"), "Desolate Crossbow", 2, dps, p5);
        l5.proj_skills = 5;
        xb_ls.push(l5);
    }
    let val_xb = LiveSurfaceValuator::from_listings("Crossbow", xb_ls);
    let meta_xb2 = ItemMeta {
        slot_id: SLOT_CROSSBOW,
        base_es: 650,
        base_ev: 300,
        base_ar: 350,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let meta_xb1 = ItemMeta { sockets: 1, ..meta_xb2 };
    let st_proj3 = CraftState::from_slice(&[pack_mod(1, FAM_PROJ_LVL, 3, 55, 3, 0)]);
    let st_proj5 = CraftState::from_slice(&[pack_mod(1, FAM_PROJ_LVL, 1, 81, 5, 0)]);
    assert!(
        val_xb.eval_state_checked(&st_proj3, &meta_xb2).is_none(),
        "unobserved +3/+4 Proj Crossbow MUST return None (no 0.60*m0 + 0.40*m5 blend!)"
    );
    assert!(
        val_xb.eval_state_checked(&st_proj5, &meta_xb1).is_none(),
        "unobserved 1S Crossbow MUST return None (no static 0.45x multiplier!)"
    );

    // 3. Two-Hand Sword: only 2S 0-skill and 2S +3 Attack exist -> +5 Melee and 3S/1S MUST return None
    let mut sw_ls = Vec::new();
    for (idx, (pdps, p0, p3)) in [(600.0, 2.0, 6.0), (700.0, 7.0, 18.0), (780.0, 14.0, 32.0)]
        .into_iter()
        .enumerate()
    {
        sw_ls.push(mk_base(&format!("s0_{idx}"), "Vicious Greatsword", 2, pdps, p0));
        let mut l3 = mk_base(&format!("s3_{idx}"), "Vicious Greatsword", 2, pdps, p3);
        l3.melee_skills = 3;
        sw_ls.push(l3);
    }
    let val_sw = LiveSurfaceValuator::from_listings("Two-Hand Sword", sw_ls);
    let meta_sw2 = ItemMeta {
        slot_id: SLOT_TWO_HAND_SWORD,
        base_es: 700,
        base_ev: 700,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let meta_sw3 = ItemMeta { sockets: 3, ..meta_sw2 };
    let meta_sw1 = ItemMeta { sockets: 1, ..meta_sw2 };
    let st_m5 = CraftState::from_slice(&[pack_mod(1, FAM_MELEE_LVL, 1, 82, 5, 0)]);
    let st_a3 = CraftState::from_slice(&[pack_mod(1, FAM_MELEE_LVL, 1, 82, 3, FLG_CRAFTED)]);
    assert!(
        val_sw.eval_state_checked(&st_m5, &meta_sw2).is_none(),
        "unobserved +5 Melee 2H Sword MUST return None (no static 1.20x multiplier!)"
    );
    assert!(
        val_sw.eval_state_checked(&st_a3, &meta_sw3).is_none(),
        "unobserved 3S 2H Sword MUST return None (no static 1.35x multiplier!)"
    );
    assert!(
        val_sw.eval_state_checked(&st_a3, &meta_sw1).is_none(),
        "unobserved 1S 2H Sword MUST return None (no static 0.50x multiplier!)"
    );
}


#[test]
fn sceptre_base_type_stratification_isolates_rattling_from_meta_and_offmeta_comps() {
    use poe2_craft_solver::SCEPTRE_TIER_OFFMETA;
    // 1. Query specs MUST include explicit Rattling Sceptre queries + high-Spirit query,
    //    all obeying the <= 4 unauthenticated stat-filter cap and nonunique rarity gate.
    let specs = sceptre_query_specs();
    let tags: Vec<&str> = specs.iter().map(|s| s.tag).collect();
    for req in [
        "sc_rattling_m4_ally_spd",
        "sc_rattling_m4_sp45",
        "sc_rattling_m4_all",
        "sc_rattling_i78_base",
        "sc_m4_sp55",
    ] {
        assert!(
            tags.contains(&req),
            "sceptre_query_specs must include '{req}', got: {tags:?}"
        );
    }
    for spec in &specs {
        let q = &spec.body["query"];
        let rarity = q["filters"]["type_filters"]["filters"]["rarity"]["option"]
            .as_str()
            .unwrap_or("");
        assert_eq!(
            rarity, "nonunique",
            "sceptre query '{}' must enforce nonunique rarity",
            spec.tag
        );
        if spec.tag.starts_with("sc_rattling_") {
            assert_eq!(
                q["type"].as_str(),
                Some("Rattling Sceptre"),
                "query '{}' must filter type == 'Rattling Sceptre'",
                spec.tag
            );
        }
        let total_filters: usize = q["stats"]
            .as_array()
            .map(|groups| {
                groups
                    .iter()
                    .map(|g| g["filters"].as_array().map_or(0, Vec::len))
                    .sum()
            })
            .unwrap_or(0);
        assert!(
            total_filters <= 4,
            "sceptre query '{}' has {total_filters} stat filters (> 4 unauth cap!)",
            spec.tag
        );
    }

    // 2. Base-tier classifier handles prefixes and all 3 Sceptre tiers deterministically.
    assert_eq!(sceptre_base_tier_from_name("Rattling Sceptre"), SCEPTRE_TIER_RATTLING);
    assert_eq!(
        sceptre_base_tier_from_name("Exceptional Rattling Sceptre"),
        SCEPTRE_TIER_RATTLING
    );
    assert_eq!(sceptre_base_tier_from_name("Omen Sceptre"), SCEPTRE_TIER_META);
    assert_eq!(sceptre_base_tier_from_name("Stoic Sceptre"), SCEPTRE_TIER_META);
    assert_eq!(sceptre_base_tier_from_name("Clasped Sceptre"), SCEPTRE_TIER_META);
    assert_eq!(sceptre_base_tier_from_name("Chronal Sceptre"), SCEPTRE_TIER_OFFMETA);
    assert_eq!(sceptre_base_tier_from_name("Wrath Sceptre"), SCEPTRE_TIER_OFFMETA);
    assert_eq!(sceptre_base_tier_from_name("Shrine Sceptre"), SCEPTRE_TIER_OFFMETA);

    // 3. Synthetic mixed surface: 18d-24d Rattling + 2.0d-2.8d Omen/Stoic/Clasped + 0.8d-1.2d Chronal/Wrath,
    //    plus a clean Rattling base floor at 0.80d and Chronal base at 0.02d.
    let mk_sc = |id: &str, base: &str, m: u8, sp: f64, price: f64, src: &str| SurfaceListing {
        id: id.into(),
        name: format!("{base} {id}"),
        base_type: base.into(),
        ilvl: 82,
        sockets: 0,
        ms: 0,
        has_horror: false,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: sp,
        proj_es: sp,
        ele_res: 0.0,
        chaos_res: 0.0,
        int_attr: 25.0,
        rarity: 0.0,
        minion_skills: m,
        spell_skills: 0,
        melee_skills: 0,
        proj_skills: 0,
        cast_speed: 0.0,
        atk_speed: 0.0,
        es_recharge: 0.0,
        crit_score: 0.0,
        more_spell_dmg: 0.0,
        flat_atk_dmg: 0.0,
        spirit: sp,
        quality: 20,
        eff_res_score: 20.0,
        fractured: false,
        crafted: false,
        desecrated: false,
        corrupted: false,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.2}d"),
        indexed_utc: String::new(),
        key_stats: format!("+{m} Minion · {sp:.0} Spirit"),
        source_query: src.into(),
        ..Default::default()
    };

    let mixed_listings = vec![
        // Rattling +4 Minion ~178 Spirit (18d - 24d)
        mk_sc("r1", "Rattling Sceptre", 4, 174.0, 18.0, "sc_rattling_m4_sp45"),
        mk_sc("r2", "Rattling Sceptre", 4, 178.0, 20.0, "sc_rattling_m4_sp45"),
        mk_sc("r3", "Rattling Sceptre", 4, 180.0, 22.0, "sc_rattling_m4_sp45"),
        mk_sc("r4", "Rattling Sceptre", 4, 184.0, 24.0, "sc_rattling_m4_sp45"),
        // Rattling clean i82 bases (0.80d)
        mk_sc("rb1", "Rattling Sceptre", 0, 120.0, 0.75, "sc_rattling_i78_base"),
        mk_sc("rb2", "Rattling Sceptre", 0, 120.0, 0.80, "sc_rattling_i78_base"),
        mk_sc("rb3", "Rattling Sceptre", 0, 120.0, 0.85, "sc_rattling_i78_base"),
        // Omen/Stoic/Clasped +4 Minion ~178 Spirit (2.0d - 2.8d)
        mk_sc("m1", "Omen Sceptre", 4, 174.0, 2.0, "sc_m4_spirit"),
        mk_sc("m2", "Stoic Sceptre", 4, 178.0, 2.2, "sc_m4_spirit"),
        mk_sc("m3", "Clasped Sceptre", 4, 180.0, 2.5, "sc_m4_spirit"),
        mk_sc("m4", "Omen Sceptre", 4, 184.0, 2.8, "sc_m4_spirit"),
        // Off-Meta Chronal/Wrath/Shrine +4 Minion ~178 Spirit (0.8d - 1.2d)
        mk_sc("o1", "Chronal Sceptre", 4, 174.0, 0.8, "sc_m4_spirit"),
        mk_sc("o2", "Wrath Sceptre", 4, 178.0, 1.0, "sc_m4_spirit"),
        mk_sc("o3", "Shrine Sceptre", 4, 180.0, 1.1, "sc_m4_spirit"),
        mk_sc("o4", "Chronal Sceptre", 4, 184.0, 1.2, "sc_m4_spirit"),
        // Off-Meta cheap base (0.02d)
        mk_sc("ob1", "Chronal Sceptre", 0, 120.0, 0.02, "sc_i78_base"),
        mk_sc("ob2", "Chronal Sceptre", 0, 120.0, 0.02, "sc_i78_base"),
    ];
    let val = LiveSurfaceValuator::from_listings("Sceptre", mixed_listings);

    let st_m4_sp48 = CraftState::from_slice(&[
        pack_mod(0, FAM_MINION, 1, 78, 4, 0),
        pack_mod(0, FAM_GOOD_SPIRIT, 2, 70, 48, 0),
        pack_mod(1, FAM_GOOD_INT, 3, 60, 25, 0),
    ]);
    let meta_rattling = ItemMeta {
        slot_id: SLOT_SCEPTRE,
        ilvl: 82,
        quality: 20,
        sceptre_base_tier: SCEPTRE_TIER_RATTLING,
        ..ItemMeta::default()
    };
    let meta_omen = ItemMeta {
        sceptre_base_tier: SCEPTRE_TIER_META,
        ..meta_rattling
    };
    let meta_chronal = ItemMeta {
        sceptre_base_tier: SCEPTRE_TIER_OFFMETA,
        ..meta_rattling
    };

    let (_, fair_rattling) = val
        .eval_state_checked(&st_m4_sp48, &meta_rattling)
        .expect("Rattling Sceptre must evaluate off Rattling comps");
    let (_, fair_omen) = val
        .eval_state_checked(&st_m4_sp48, &meta_omen)
        .expect("Omen Sceptre must evaluate off Omen/Stoic/Clasped comps");
    let (_, fair_chronal) = val
        .eval_state_checked(&st_m4_sp48, &meta_chronal)
        .expect("Chronal Sceptre must evaluate off off-meta comps");

    assert!(
        fair_rattling >= 15.0,
        "Rattling Sceptre (+4 Minion + 48% Spirit) MUST price >= 15d off Rattling comps, got {fair_rattling:.2}d"
    );
    assert!(
        (1.5..=4.0).contains(&fair_omen),
        "Omen Sceptre MUST price in 1.5..=4.0d off Omen/Stoic/Clasped comps, got {fair_omen:.2}d"
    );
    assert!(
        (0.5..=1.6).contains(&fair_chronal),
        "Chronal Sceptre MUST price in 0.5..=1.6d off off-meta comps, got {fair_chronal:.2}d"
    );

    // Matching comps stay strictly within the item's own Sceptre base tier!
    let r_comps = val.matching_comps(&st_m4_sp48, &meta_rattling, 4);
    assert!(!r_comps.is_empty());
    assert!(
        r_comps.iter().all(|c| c.base_type == "Rattling Sceptre"),
        "Rattling matching_comps must NEVER include non-Rattling bases: {r_comps:?}"
    );
    let c_comps = val.matching_comps(&st_m4_sp48, &meta_chronal, 4);
    assert!(!c_comps.is_empty());
    assert!(
        c_comps.iter().all(|c| c.base_type != "Rattling Sceptre"),
        "Chronal matching_comps must NEVER include Rattling bases: {c_comps:?}"
    );

    // Clean base floor isolation: Rattling retains ~0.75d, Chronal stays ~0.02d (no cross-tier leak!)
    let empty_rare = CraftState::from_slice(&[]);
    let floor_r = val.base_floor_d(&empty_rare, &meta_rattling);
    let floor_c = val.base_floor_d(&empty_rare, &meta_chronal);
    assert!(
        floor_r >= 0.70,
        "clean Rattling Sceptre base floor must be >= 0.70d, got {floor_r:.3}d"
    );
    assert!(
        floor_c <= 0.10,
        "Chronal Sceptre must NOT inherit Rattling base floor, got {floor_c:.3}d"
    );

    // 4. Zero-Rattling surface MUST return None for Rattling (GBDT fallback), never 1d Chronal comps!
    let non_rattling_only = LiveSurfaceValuator::from_listings(
        "Sceptre",
        vec![
            mk_sc("o1", "Chronal Sceptre", 4, 174.0, 0.8, "sc_m4_spirit"),
            mk_sc("o2", "Wrath Sceptre", 4, 178.0, 1.0, "sc_m4_spirit"),
            mk_sc("m1", "Omen Sceptre", 4, 178.0, 2.0, "sc_m4_spirit"),
            mk_sc("m2", "Stoic Sceptre", 4, 180.0, 2.2, "sc_m4_spirit"),
        ],
    );
    assert!(
        non_rattling_only
            .eval_state_checked(&st_m4_sp48, &meta_rattling)
            .is_none(),
        "Rattling Sceptre MUST return None (GBDT fallback) when surface has zero Rattling comps!"
    );
    assert!(
        non_rattling_only
            .matching_comps(&st_m4_sp48, &meta_rattling, 4)
            .is_empty(),
        "Rattling matching_comps MUST be empty when surface has zero Rattling comps!"
    );

    // 5. End-to-end parse_poe2_item -> state_from_parsed sets exact sceptre_base_tier.
    let pdb = poe2_craft_solver::Poe2Db::empty();
    for (bt, expected_tier) in [
        ("Rattling Sceptre", SCEPTRE_TIER_RATTLING),
        ("Omen Sceptre", SCEPTRE_TIER_META),
        ("Chronal Sceptre", SCEPTRE_TIER_OFFMETA),
    ] {
        let txt = format!(
            "Item Class: Sceptres\nRarity: Rare\nTest Sceptre\n{bt}\n--------\nSpirit: 178 (augmented)\nQuality: +20% (augmented)\n--------\nItem Level: 82\n--------\n+4 to Level of all Minion Skills\n48% increased Spirit\n+25 to Intelligence"
        );
        let parsed = poe2_craft_solver::parse_poe2_item(&txt, &pdb).expect("parse sceptre");
        let (_, parsed_meta) = poe2_craft_solver::state_from_parsed(&parsed);
        assert_eq!(
            parsed_meta.sceptre_base_tier, expected_tier,
            "{bt} must parse with sceptre_base_tier={expected_tier}"
        );
    }
}


#[test]
fn wave_b2_sceptre_plus0_minion_ood_cap_body_eldra_sanity_and_upper_ood_guards() {
    // 1. Sceptre `+0 Minion` with high Spirit (`Plague Crusher`) stays grounded <= 1.0d (NEVER escapes OOD to 6d GBDT!)
    let sceptre_listings: Vec<SurfaceListing> = (0..4)
        .map(|i| SurfaceListing {
            id: format!("m0_{i}"),
            name: format!("Base Sceptre {i}"),
            base_type: "Rattling Sceptre".into(),
            ilvl: 80,
            minion_skills: 0,
            spirit: 105.0 + (i as f64) * 5.0,
            proj_es: 105.0 + (i as f64) * 5.0,
            eff_res_score: 10.0,
            price_div: 0.30 + (i as f64) * 0.05,
            source_query: "sc_rattling_i78_base".into(),
            ..Default::default()
        })
        .collect();
    let val_sc = LiveSurfaceValuator::from_listings("Sceptre", sceptre_listings);
    let meta_sc = ItemMeta {
        slot_id: SLOT_SCEPTRE,
        ilvl: 82,
        sockets: 1,
        quality: 20,
        sceptre_base_tier: SCEPTRE_TIER_RATTLING,
        ..ItemMeta::default()
    };
    let st_plague_crusher = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 1, 78, 60, 0), // 192 Spirit, +0 Minion!
        pack_mod(1, FAM_GOOD_INT, 1, 70, 25, 0),
    ]);
    let (_, pc_fair) = val_sc
        .eval_state_checked(&st_plague_crusher, &meta_sc)
        .expect("+0 Minion high-Spirit Sceptre must NOT escape OOD to GBDT");
    assert!(
        pc_fair <= 1.0,
        "+0 Minion Sceptre Plague Crusher must be capped <= 1.0d, got {pc_fair:.2}d"
    );

    // 2. Body Armour Eldra sanity: `FAM_ELDRA_DECOMP` (Withering Presence / Heart of Ice / Recoup)
    //    adds 0.0 and NEVER inflates or escapes OOD on `Body Armour (INT)`!
    let body_listings: Vec<SurfaceListing> = (0..5)
        .map(|i| SurfaceListing {
            id: format!("b{i}"),
            name: format!("Vile Robe {i}"),
            base_type: "Vile Robe".into(),
            ilvl: 82,
            sockets: 3,
            quality: 26,
            listed_es: 880.0 + (i as f64) * 15.0,
            proj_es: 880.0 + (i as f64) * 15.0,
            ele_res: 40.0,
            eff_res_score: 40.0 + (i as f64) * 5.0,
            price_div: 18.0 + (i as f64) * 2.0,
            source_query: "b_3s_es800".into(),
            ..Default::default()
        })
        .collect();
    let val_body = LiveSurfaceValuator::from_listings("Body Armour (INT)", body_listings);
    let meta_body = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 221,
        ilvl: 82,
        sockets: 3,
        quality: 26,
        actual_quality: 26,
        ..ItemMeta::default()
    };
    let st_body_plain = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 75, 110, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
    ]);
    let st_body_decomp = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 75, 110, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_ELDRA_DECOMP, 1, 65, 0, FLG_FRAC),
    ]);
    let st_body_cb = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 75, 110, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_DESEC_CB, 1, 65, 0, FLG_FRAC),
    ]);
    let (_, v_plain) = val_body.eval_state_checked(&st_body_plain, &meta_body).expect("plain body");
    let (_, v_decomp) = val_body.eval_state_checked(&st_body_decomp, &meta_body).expect("decomp body stays on surface");
    let (_, v_cb) = val_body.eval_state_checked(&st_body_cb, &meta_body).expect("cb body stays on surface");
    assert!(
        (v_decomp - v_plain).abs() < 0.05,
        "Body Eldra non-CB/non-Life-as-ES (FAM_ELDRA_DECOMP) must NOT inflate value: decomp={v_decomp:.2}d vs plain={v_plain:.2}d"
    );
    assert!(
        v_cb >= v_plain && v_cb <= v_plain * 1.6,
        "Body Eldra Corrupted Blood must be bounded and grounded (no OOD jump): cb={v_cb:.2}d vs plain={v_plain:.2}d"
    );

    // 3. Symmetric upper-bound OOD guards on Wand, Quiver, Bow, Quarterstaff, and Sapphire Jewel
    // Wand
    let val_wand = LiveSurfaceValuator::from_listings(
        "Wand",
        (0..4)
            .map(|i| SurfaceListing {
                id: format!("w{i}"),
                base_type: "Siphoning Wand".into(),
                spell_skills: 4,
                proj_es: 80.0 + (i as f64) * 5.0,
                eff_res_score: 60.0 + (i as f64) * 5.0,
                price_div: 2.0,
                source_query: "wd_spell4".into(),
                ..Default::default()
            })
            .collect(),
    );
    let st_wand_god = CraftState::from_slice(&[
        pack_mod(0, FAM_SPELL_DMG, 1, 80, 120, 0),
        pack_mod(1, FAM_SPELL_LVL, 1, 80, 4, 0),
        pack_mod(1, FAM_CAST_SPEED, 1, 80, 32, 0),
        pack_mod(1, FAM_CRIT_CHANCE, 1, 80, 100, 0),
    ]);
    assert!(
        val_wand
            .eval_state_checked(&st_wand_god, &ItemMeta { slot_id: SLOT_WAND, ilvl: 82, ..Default::default() })
            .is_none(),
        "God-tier Wand above top comp cluster must return None (upper OOD guard)"
    );

    // Quiver
    let val_qv = LiveSurfaceValuator::from_listings(
        "Quiver",
        (0..4)
            .map(|i| SurfaceListing {
                id: format!("q{i}"),
                base_type: "Primed Quiver".into(),
                proj_skills: 1,
                proj_es: 60.0 + (i as f64) * 5.0,
                eff_res_score: 50.0 + (i as f64) * 5.0,
                price_div: 1.5,
                source_query: "qv_proj1".into(),
                ..Default::default()
            })
            .collect(),
    );
    let st_qv_god = CraftState::from_slice(&[
        pack_mod(0, FAM_BOW_PROJ_DMG, 1, 80, 50, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 80, 110, 0),
        pack_mod(1, FAM_PROJ_LVL, 1, 5, 1, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 80, 16, 0),
        pack_mod(1, FAM_CRIT_CHANCE, 1, 80, 38, 0),
    ]);
    assert!(
        val_qv
            .eval_state_checked(&st_qv_god, &ItemMeta { slot_id: SLOT_QUIVER, ilvl: 82, ..Default::default() })
            .is_none(),
        "God-tier Quiver above top comp cluster must return None (upper OOD guard)"
    );

    // Bow
    let val_bow = LiveSurfaceValuator::from_listings(
        "Bow",
        (0..4)
            .map(|i| SurfaceListing {
                id: format!("bw{i}"),
                base_type: "Dualstring Bow".into(),
                sockets: 2,
                proj_skills: 4,
                proj_es: 520.0 + (i as f64) * 20.0,
                eff_res_score: 40.0 + (i as f64) * 5.0,
                price_div: 6.0,
                source_query: "bw_2s_dps550_proj4".into(),
                ..Default::default()
            })
            .collect(),
    );
    let meta_bow = ItemMeta {
        slot_id: SLOT_BOW,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        actual_es: 850.0,
        base_phys_avg_dmg: 120.0,
        base_aps: 1.5,
        ..Default::default()
    };
    let st_bow_god = CraftState::from_slice(&[
        pack_mod(0, poe2_craft_solver::state::FAM_PHYS_PCT, 1, 82, 220, 0),
        pack_mod(0, poe2_craft_solver::state::FAM_FLAT_ATK, 1, 82, 60, 0),
        pack_mod(1, FAM_PROJ_LVL, 1, 82, 4, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 82, 25, 0),
    ]);
    assert!(
        val_bow.eval_state_checked(&st_bow_god, &meta_bow).is_none(),
        "God-tier 850+ DPS Bow above 580 DPS ceiling must return None (upper OOD guard)"
    );

    // Quarterstaff
    let val_qs = LiveSurfaceValuator::from_listings(
        "Quarterstaff",
        (0..4)
            .map(|i| SurfaceListing {
                id: format!("qs{i}"),
                base_type: "Striking Quarterstaff".into(),
                sockets: 2,
                proj_es: 620.0 + (i as f64) * 20.0,
                eff_res_score: 40.0,
                price_div: 5.0,
                source_query: "qs_2s_pdps650".into(),
                ..Default::default()
            })
            .collect(),
    );
    let meta_qs = ItemMeta {
        slot_id: SLOT_QUARTERSTAFF,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        base_phys_avg_dmg: 140.0,
        base_aps: 1.5,
        ..Default::default()
    };
    let st_qs_god = CraftState::from_slice(&[
        pack_mod(0, poe2_craft_solver::state::FAM_PHYS_PCT, 1, 82, 240, 0),
        pack_mod(0, poe2_craft_solver::state::FAM_FLAT_ATK, 1, 82, 70, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 82, 26, 0),
    ]);
    assert!(
        val_qs.eval_state_checked(&st_qs_god, &meta_qs).is_none(),
        "God-tier 1000+ pDPS Quarterstaff above 680 ceiling must return None (upper OOD guard)"
    );

    // Sapphire Jewel
    let val_jw = LiveSurfaceValuator::from_listings(
        "Sapphire Jewel",
        (0..4)
            .map(|i| SurfaceListing {
                id: format!("j{i}"),
                base_type: "Sapphire Jewel".into(),
                proj_es: 55.0 + (i as f64) * 5.0,
                eff_res_score: 45.0 + (i as f64) * 4.0,
                price_div: 1.0,
                source_query: "jw_sapphire_all".into(),
                ..Default::default()
            })
            .collect(),
    );
    let st_jw_god = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 1, 80, 20, 0),
        pack_mod(0, FAM_SPELL_DMG, 1, 80, 20, 0),
        pack_mod(1, FAM_CAST_SPEED, 1, 80, 6, 0),
        pack_mod(1, FAM_CRIT_MULTI, 1, 80, 24, 0),
    ]);
    assert!(
        val_jw
            .eval_state_checked(&st_jw_god, &ItemMeta { slot_id: SLOT_JEWEL, ilvl: 82, ..Default::default() })
            .is_none(),
        "4-mod God-tier Sapphire Jewel above top comp cluster must return None (upper OOD guard)"
    );
}


#[test]
fn wave_h_quiver_1_0_queries_ulaman_parsing_and_no_1c_collapse() {
    // 1. Authentic PoE2 1.0 Quiver query specs: NO +2 Proj queries, all <= 4 unauth filters
    let qspecs = quiver_query_specs();
    let tags: Vec<&str> = qspecs.iter().map(|s| s.tag).collect();
    assert!(!tags.contains(&"qv_proj2"), "PoE2 1.0 Quivers cap at +1 Proj (no qv_proj2)");
    assert!(!tags.contains(&"qv_proj2_life"), "PoE2 1.0 Quivers cap at +1 Proj (no qv_proj2_life)");
    for want in ["qv_ulaman_bow", "qv_proj_spd_crit", "qv_high_dps", "qv_proj1", "qv_i82_base"] {
        assert!(tags.contains(&want), "quiver_query_specs missing {want}");
    }
    for spec in &qspecs {
        let n_filters: usize = spec.body["query"]["stats"]
            .as_array()
            .map(|groups| {
                groups
                    .iter()
                    .map(|g| g["filters"].as_array().map_or(0, Vec::len))
                    .sum()
            })
            .unwrap_or(0);
        assert!(
            n_filters <= 4,
            "Quiver spec {} exceeds 4 unauth stat filters ({})",
            spec.tag,
            n_filters
        );
    }

    // 2. Trade2 Quiver parsing extracts proj_speed, bow_dmg, crit_multi, flat_atk_dmg, and Ulaman coupling
    let base_qv_json = serde_json::json!({
        "id": "qv_no_ulaman",
        "item": {
            "name": "Gale Feather",
            "baseType": "Visceral Quiver",
            "ilvl": 82,
            "corrupted": false,
            "implicitMods": ["28% increased Critical Hit Chance for Attacks"],
            "explicitMods": [
                "Adds 16 to 28 Physical Damage to Attacks",
                "Adds 2 to 55 Lightning damage to Attacks",
                "41% increased Projectile Speed",
                "15% increased Attack Speed",
                "38% increased Critical Damage Bonus for Attack Damage"
            ]
        },
        "listing": { "indexed": "2026-12-23T06:00:00Z", "price": { "amount": 8.0, "currency": "divine" } }
    });
    let ulaman_qv_json = serde_json::json!({
        "id": "qv_with_ulaman",
        "item": {
            "name": "Gale Feather Ulaman",
            "baseType": "Visceral Quiver",
            "ilvl": 82,
            "corrupted": false,
            "implicitMods": ["28% increased Critical Hit Chance for Attacks"],
            "explicitMods": [
                "Adds 16 to 28 Physical Damage to Attacks",
                "Adds 2 to 55 Lightning damage to Attacks",
                "41% increased Projectile Speed",
                "15% increased Attack Speed",
                "38% increased Critical Damage Bonus for Attack Damage"
            ],
            "desecratedMods": [
                "Increases and Reductions to Projectile Speed also apply to Damage with Bows"
            ]
        },
        "listing": { "indexed": "2026-12-23T06:00:00Z", "price": { "amount": 18.0, "currency": "divine" } }
    });
    let sl_base = parse_trade2_surface_entry(&base_qv_json, 25.0, 250.0, "qv_proj_spd_crit")
        .expect("parse base Deadeye Quiver");
    let sl_ulaman = parse_trade2_surface_entry(&ulaman_qv_json, 25.0, 250.0, "qv_ulaman_bow")
        .expect("parse Ulaman Deadeye Quiver");
    assert_eq!(sl_base.proj_speed, 41.0);
    assert_eq!(sl_base.atk_speed, 15.0);
    assert_eq!(sl_base.crit_multi, 38.0);
    assert!(!sl_base.has_ulaman_proj_to_bow);
    assert!(sl_ulaman.has_ulaman_proj_to_bow);
    assert!(
        sl_ulaman.proj_es > sl_base.proj_es + 45.0,
        "Ulaman coupling must add proj_speed into effective bow dmg: base={}, ulaman={}",
        sl_base.proj_es,
        sl_ulaman.proj_es
    );

    // 3. `08_quiver_deadeye_ulaman_100pct` MUST NEVER collapse to 1ex/1c against low-tier Quiver comps!
    let junk_listings: Vec<SurfaceListing> = (0..8)
        .map(|i| {
            let entry = serde_json::json!({
                "id": format!("junk_{i}"),
                "item": {
                    "name": format!("Junk Quiver {i}"),
                    "baseType": "Visceral Quiver",
                    "ilvl": 82,
                    "corrupted": false,
                    "explicitMods": [
                        "14% increased Attack Speed",
                        "24% increased Critical Hit Chance for Attacks",
                        "+20 to Dexterity"
                    ]
                },
                "listing": { "indexed": "2026-12-23T06:00:00Z", "price": { "amount": 1.0, "currency": "exalted" } }
            });
            parse_trade2_surface_entry(&entry, 25.0, 250.0, "qv_i82_base").expect("junk quiver")
        })
        .collect();
    let val_junk_only = LiveSurfaceValuator::from_listings("Quiver", junk_listings.clone());

    let item_08_text = "\
Item Class: Quivers
Rarity: Rare
Gale Feather
Visceral Quiver
--------
Requires: Level 65
--------
Item Level: 82
--------
{ Implicit Modifier — Critical }
28(20-30)% increased Critical Hit Chance for Attacks (implicit)
--------
{ Prefix Modifier \"Flaring\" (Tier: 1) — Damage, Physical, Attack }
Adds 16(12-19) to 28(22-32) Physical Damage to Attacks
{ Prefix Modifier \"Discharging\" (Tier: 1) — Damage, Elemental, Lightning, Attack }
Adds 2(1-3) to 55(48-59) Lightning damage to Attacks
{ Suffix Modifier \"of the Wind\" (Tier: 1) — Speed }
41(38-42)% increased Projectile Speed
{ Suffix Modifier \"of Renown\" (Tier: 1) — Attack, Speed }
15(14-16)% increased Attack Speed
{ Suffix Modifier \"of Destruction\" (Tier: 1) — Damage, Attack, Critical }
38(35-39)% increased Critical Damage Bonus for Attack Damage";

    let quiver_poe2db_json = r#"{
        "Quiver": {
            "prefix": [
                {"family": "PhysicalDamage", "tags": ["damage", "physical", "attack"], "tiers": [{"ilvl": 75, "weight": 400, "str": "Adds (12-19) to (22-32) Physical Damage to Attacks", "name": "Flaring"}]},
                {"family": "LightningDamage", "tags": ["damage", "elemental", "lightning", "attack"], "tiers": [{"ilvl": 65, "weight": 300, "str": "Adds (1-3) to (48-59) Lightning damage to Attacks", "name": "Discharging"}]},
                {"family": "FireDamage", "tags": ["damage", "elemental", "fire", "attack"], "tiers": [{"ilvl": 65, "weight": 500, "str": "Adds (20-28) to (35-48) Fire Damage to Attacks", "name": "Incinerating"}]},
                {"family": "ColdDamage", "tags": ["damage", "elemental", "cold", "attack"], "tiers": [{"ilvl": 65, "weight": 500, "str": "Adds (18-24) to (32-44) Cold Damage to Attacks", "name": "Frigid"}]},
                {"family": "IncreasedLife", "tags": ["life"], "tiers": [{"ilvl": 60, "weight": 800, "str": "+(60-79) to maximum Life", "name": "Vigorous"}]},
                {"family": "IncreasedMana", "tags": ["mana"], "tiers": [{"ilvl": 60, "weight": 800, "str": "+(50-69) to maximum Mana", "name": "Zaffre"}]},
                {"family": "AccuracyRating", "tags": ["attack"], "tiers": [{"ilvl": 60, "weight": 800, "str": "+(150-220) to Accuracy Rating", "name": "Eagle's"}]},
                {"family": "DamageWithWeaponTypeSkill", "tags": ["damage"], "tiers": [{"ilvl": 81, "weight": 500, "str": "(41-45)% increased Damage with Bow Skills", "name": "Fletcher's"}]}
            ],
            "suffix": [
                {"family": "ProjectileSpeed", "tags": ["speed"], "tiers": [{"ilvl": 82, "weight": 500, "str": "(38-42)% increased Projectile Speed", "name": "of the Wind"}]},
                {"family": "IncreasedAttackSpeed", "tags": ["attack", "speed"], "tiers": [{"ilvl": 60, "weight": 500, "str": "(14-16)% increased Attack Speed", "name": "of Renown"}]},
                {"family": "CriticalStrikeMultiplier", "tags": ["damage", "attack", "critical"], "tiers": [{"ilvl": 74, "weight": 125, "str": "(35-39)% increased Critical Damage Bonus for Attack Damage", "name": "of Destruction"}]}
            ],
            "desecrated_prefix": [
                {"ilvl": 65, "weight": 1, "lord": "Ulaman's", "tags": ["unveiled_mod", "ulaman_mod"], "str": "Increases and Reductions to Projectile Speed also apply to Damage with Bows", "family": "ProjectileDamage"},
                {"ilvl": 65, "weight": 1, "lord": "Amanamu's", "tags": ["unveiled_mod", "amanamu_mod"], "str": "Projectiles deal (20-30)% increased Damage with Hits against Enemies within 2m", "family": "ProjectileDamage"},
                {"ilvl": 65, "weight": 1, "lord": "Kurgal's", "tags": ["unveiled_mod", "kurgal_mod"], "str": "Projectiles deal (20-30)% increased Damage with Hits against Enemies further than 6m", "family": "ProjectileDamage"}
            ],
            "desecrated_suffix": []
        }
    }"#;
    let poe2db = poe2_craft_solver::poe2db::Poe2Db::load_from_str(quiver_poe2db_json)
        .expect("load inline Quiver poe2db");
    let prices = poe2_craft_solver::solver::SolverPrices::empty(25.0, 250.0)
        .with_price("Preserved Jawbone", 0.3)
        .with_price("Omen of the Sovereign", 0.4)
        .with_price("Omen of the Liege", 0.4)
        .with_price("Omen of the Blackblooded", 1.5)
        .with_price("Greater Exalted Orb", 0.6);
    let mut engine = poe2_craft_solver::CraftSolverEngine::from_parts(None, poe2db, prices);
    let parsed_08 = engine.parse_item(item_08_text).expect("parse #08 Quiver");
    let (st_08, meta_08) = poe2_craft_solver::parser::state_from_parsed(&parsed_08);
    assert!(
        val_junk_only.eval_state_checked(&st_08, &meta_08).is_none(),
        "5xT1 Deadeye Quiver MUST return None (clean OOD fallback) against 1ex junk Quivers — never 1c!"
    );

    // Also verify against 5ex mid-tier qv_high_dps comps (proj=181..204, res=148..158) that #08
    // (proj=233, res=192) STILL cleanly triggers OOD fallback instead of collapsing to 1c!
    let mut mid_tier_comps = junk_listings.clone();
    for (i, (p_es, r_sc)) in [
        (204.0, 157.8),
        (192.0, 151.1),
        (185.0, 149.4),
        (183.0, 148.5),
        (181.0, 148.9),
    ]
    .into_iter()
    .enumerate()
    {
        mid_tier_comps.push(SurfaceListing {
            id: format!("mid_hi_{i}"),
            name: format!("Mid HighDPS {i}"),
            base_type: "Visceral Quiver".into(),
            ilvl: 81,
            proj_es: p_es,
            eff_res_score: r_sc,
            price_div: 0.017,
            source_query: "qv_high_dps".into(),
            ..Default::default()
        });
    }
    let val_mid_only = LiveSurfaceValuator::from_listings("Quiver", mid_tier_comps);
    assert!(
        val_mid_only.eval_state_checked(&st_08, &meta_08).is_none(),
        "5xT1 Deadeye Quiver MUST return None against 5ex mid-tier Quivers (max 204/158) — never 1c!"
    );

    // 4. With real endgame high-DPS + Ulaman Quiver comps alongside 1ex junk comps, #08 prices
    // in multi-divine range and ranks `Omen of the Sovereign` (Ulaman) #1!
    let mut mixed_comps = junk_listings;
    for i in 0..5 {
        let mut c = sl_base.clone();
        c.id = format!("hi_base_{i}");
        c.proj_es = sl_base.proj_es - 15.0 + (i as f64) * 8.0;
        c.eff_res_score = sl_base.eff_res_score - 10.0 + (i as f64) * 6.0;
        c.price_div = 6.0 + (i as f64) * 1.2;
        mixed_comps.push(c);
    }
    for i in 0..5 {
        let mut c = sl_ulaman.clone();
        c.id = format!("hi_ulaman_{i}");
        c.proj_es = sl_ulaman.proj_es - 15.0 + (i as f64) * 8.0;
        c.eff_res_score = sl_ulaman.eff_res_score - 10.0 + (i as f64) * 6.0;
        c.price_div = 16.0 + (i as f64) * 2.5;
        mixed_comps.push(c);
    }
    let val_endgame = LiveSurfaceValuator::from_listings("Quiver", mixed_comps);
    let st_08_ulaman = st_08.with_added(pack_mod(0, FAM_DESEC_CB, 1, 65, 1, FLG_DESEC));
    let (_, v_before_ulaman) = val_endgame
        .eval_state_checked(&st_08, &meta_08)
        .expect("#08 Quiver should evaluate against endgame high-DPS comps");
    let (_, v_after_ulaman) = val_endgame
        .eval_state_checked(&st_08_ulaman, &meta_08)
        .expect("#08 Quiver + Ulaman should evaluate against Ulaman comps");
    assert!(
        v_before_ulaman >= 5.0 && v_after_ulaman > v_before_ulaman + 5.0,
        "Ulaman must cleanly lift #08 Quiver (before={v_before_ulaman:.2}d, after={v_after_ulaman:.2}d)"
    );

    let report = engine
        .solve_item_with_valuator(item_08_text, 3, &val_endgame)
        .expect("solve #08 Quiver");
    assert!(
        report.current_value_d >= 5.0,
        "#08 Quiver must never collapse to 1c, got {:.2}d",
        report.current_value_d
    );
    let top_move = report
        .ranked_lines
        .first()
        .expect("ranked moves non-empty");
    assert!(
        top_move.action.contains("Omen of the Sovereign"),
        "Expected Omen of the Sovereign (Ulaman) #1 on #08 Quiver, got #1: {} (EV {:.2}d, Cost {:.2}d)",
        top_move.action,
        top_move.ev_d,
        top_move.cost_d
    );
}

#[test]
fn quarterstaff_stratifies_plus3_attack_melee_skills_and_avoids_1c_collapse() {
    use poe2_craft_solver::state::{
        CraftState, FAM_FLAT_ATK, FAM_MELEE_LVL, FAM_PHYS_PCT, FLG_CRAFTED, ItemMeta,
        SLOT_QUARTERSTAFF, pack_mod,
    };

    // 1. Quarterstaff query specs include the new +3 Melee/Attack queries
    let qs_tags: Vec<&str> = crate::live_surface::queries::quarterstaff_query_specs()
        .iter()
        .map(|s| s.tag)
        .collect();
    assert!(qs_tags.contains(&"qs_2s_pdps600_melee3"));
    assert!(qs_tags.contains(&"qs_2s_dps650_melee3"));

    // 2. A 685 pDPS +3 Attack Quarterstaff MUST evaluate in the +3 stratum (~1.0d-2.0d),
    //    never collapsing onto 1c (0.04d) 0-skill 550-650 pDPS staves!
    let mut listings = Vec::new();
    for i in 0..6 {
        listings.push(SurfaceListing {
            id: format!("qs0_{i}"),
            base_type: "Sinister Quarterstaff".into(),
            ilvl: 80,
            sockets: 2,
            melee_skills: 0,
            proj_es: 600.0 + (i as f64) * 20.0,
            eff_res_score: 20.0,
            price_div: 0.04,
            source_query: "qs_2s_pdps500".into(),
            ..Default::default()
        });
        listings.push(SurfaceListing {
            id: format!("qs3_{i}"),
            base_type: "Dreaming Quarterstaff".into(),
            ilvl: 80,
            sockets: 2,
            melee_skills: 3,
            proj_es: 610.0 + (i as f64) * 18.0,
            eff_res_score: 25.0,
            price_div: 1.2 + (i as f64) * 0.25,
            source_query: "qs_2s_pdps600_melee3".into(),
            ..Default::default()
        });
    }
    let val = LiveSurfaceValuator::from_listings("Quarterstaff", listings);
    let meta = ItemMeta {
        slot_id: SLOT_QUARTERSTAFF,
        ilvl: 80,
        sockets: 2,
        actual_sockets: 2,
        base_es: 650,
        base_ev: 650,
        actual_quality: 20,
        quality: 20,
        ..Default::default()
    };
    let st_no_skill = CraftState::empty()
        .with_added(pack_mod(0, FAM_PHYS_PCT, 2, 74, 169, 0))
        .with_added(pack_mod(0, FAM_FLAT_ATK, 1, 77, 54, 0));
    let st_plus3 = st_no_skill.with_added(pack_mod(1, FAM_MELEE_LVL, 1, 1, 3, FLG_CRAFTED));

    let (_, fair_0) = val
        .eval_state_checked(&st_no_skill, &meta)
        .expect("0-skill qs eval");
    let (_, fair_3) = val
        .eval_state_checked(&st_plus3, &meta)
        .expect("+3 Attack qs eval");
    assert!(
        fair_0 < 0.20 && fair_3 >= 1.0,
        "Quarterstaff +3 Attack must stratify above 1c 0-skill comps (0-skill={fair_0:.2}d, +3={fair_3:.2}d)"
    );
}

#[test]
fn p0_1_p0_4_p1_9_p1_12_p2_22_p2_23_weapons_jewels_sceptre_regressions() {
    // 1. P0 #1 — Tricky weapon/wand/jewel base types must NEVER misclassify!
    let mk_entry = |bt: &str, dps: f64, pdps: f64, mods: Vec<&str>| {
        serde_json::json!({
            "id": format!("id_{bt}"),
            "item": {
                "name": "Test",
                "baseType": bt,
                "ilvl": 82,
                "sockets": [],
                "properties": [{"name": "Quality", "values": [["+20%", 1]]}],
                "corrupted": false,
                "extended": { "dps": dps, "pdps": pdps },
                "explicitMods": mods
            },
            "listing": { "indexed": "2026-12-25T08:00:00Z", "price": { "amount": 5.0, "currency": "divine" } }
        })
    };

    // Ring Flail (Flails, NOT Ring) & Crown Mace (One Hand Maces, NOT Helmet)
    let rf = parse_trade2_surface_entry(
        &mk_entry("Ring Flail", 420.0, 420.0, vec!["150% increased Physical Damage", "+100 to maximum Life"]),
        25.0,
        250.0,
        "",
    )
    .unwrap();
    assert!(
        rf.proj_es >= 350.0,
        "Ring Flail must project weapon DPS, NOT Ring score (got {})",
        rf.proj_es
    );
    let cm = parse_trade2_surface_entry(
        &mk_entry("Crown Mace", 380.0, 380.0, vec!["140% increased Physical Damage", "+30% increased Rarity of Items found"]),
        25.0,
        250.0,
        "",
    )
    .unwrap();
    assert!(
        cm.proj_es >= 350.0,
        "Crown Mace must project weapon DPS, NOT Helmet ES (got {})",
        cm.proj_es
    );

    // 2H Swords (`Bastard Sword`, `Montante`, `Khanda`) + free 2S Artificer sockets + 25% Weapon Iron Rune!
    for sw in ["Bastard Sword", "Montante", "Khanda"] {
        let parsed = parse_trade2_surface_entry(
            &mk_entry(sw, 500.0, 500.0, vec!["150% increased Physical Damage", "15% increased Attack Speed"]),
            25.0,
            250.0,
            "",
        )
        .unwrap();
        // With 0 listed sockets -> floored to 2 free Artificer sockets -> 2 * 25% = +50% phys!
        // listed_pdps_norm = 500 * (1 + 2.00) / (1 + 1.50) = 600.0
        assert!(
            parsed.proj_es >= 590.0,
            "{sw} must classify as 2H Sword with 2S Artificer floor & 25% Weapon Iron Runes (got {})",
            parsed.proj_es
        );
    }

    // Runic Fork -> Wand (NOT Boots)
    let fork = parse_trade2_surface_entry(
        &mk_entry("Runic Fork", 0.0, 0.0, vec!["80% increased Spell Damage", "20% increased Cast Speed"]),
        25.0,
        250.0,
        "",
    )
    .unwrap();
    assert!(
        fork.proj_es >= 90.0,
        "Runic Fork must classify as Wand (primary = spell*0.7 + cast*2 = 96), got {}",
        fork.proj_es
    );

    // All 8 PoE2 1.0 Jewels classify as Jewel even with empty source_query & subcategories,
    // AND P2 #23 extracts Jewel Minion Life / Minion Crit / Minion MS / Minion Res!
    for jw_base in [
        "Diamond",
        "Emerald",
        "Ruby",
        "Sapphire",
        "Time-Lost Diamond",
        "Time-Lost Emerald",
        "Time-Lost Ruby",
        "Time-Lost Sapphire",
    ] {
        let jw = parse_trade2_surface_entry(
            &mk_entry(
                jw_base,
                0.0,
                0.0,
                vec![
                    "Minions have 15% increased maximum Life",
                    "Minions have 20% increased Critical Hit Chance",
                    "Minions have 22% increased Critical Damage Bonus",
                    "Minions have 10% increased Movement Speed",
                    "Minions have +12% to all Elemental Resistances",
                ],
            ),
            25.0,
            250.0,
            "",
        )
        .unwrap();
        assert_eq!(jw.minion_life, 15.0, "{jw_base} must extract minion_life");
        assert_eq!(jw.minion_crit_chance, 20.0, "{jw_base} must extract minion_crit_chance");
        assert_eq!(jw.minion_crit_damage, 22.0, "{jw_base} must extract minion_crit_damage");
        assert!(
            jw.proj_es >= 120.0 && jw.minion_score >= 150.0,
            "{jw_base} must classify as Jewel and score all Minion Jewel mods (proj_es={}, minion_score={})",
            jw.proj_es,
            jw.minion_score
        );
    }

    // 2. P2 #23 — Sceptre "Allies in your Presence deal X to Y additional ... Damage"
    let sc = parse_trade2_surface_entry(
        &mk_entry(
            "Rattling Sceptre",
            0.0,
            0.0,
            vec!["Allies in your Presence deal 14 to 26 additional Physical Damage"],
        ),
        25.0,
        250.0,
        "sc_m4_spirit",
    )
    .unwrap();
    assert_eq!(sc.flat_atk_dmg, 20.0, "midpoint of 14 to 26 is 20");
    assert_eq!(sc.ally_dmg, 30.0);
    assert!(sc.eff_res_score >= 30.0);

    // 3. P2 #23 — Conditional/global Attack Speed must NOT multiply local weapon eff_aps,
    //    and local base crit must receive fair weight in weapon eff_res_score!
    let cond_as = parse_trade2_surface_entry(
        &serde_json::json!({
            "id": "sw_cond_as",
            "item": {
                "name": "Cond Blade",
                "baseType": "Montante",
                "ilvl": 82,
                "sockets": [{}, {}],
                "properties": [{"name": "Quality", "values": [["+20%", 1]]}],
                "corrupted": false,
                "extended": { "dps": 300.0, "pdps": 300.0 },
                "explicitMods": [
                    "100% increased Physical Damage",
                    "25% increased Attack Speed if you've dealt a Critical Hit Recently",
                    "20% increased Attack Speed on Kill",
                    "+4.80% to Critical Hit Chance"
                ]
            },
            "listing": { "indexed": "2026-12-25T08:00:00Z", "price": { "amount": 5.0, "currency": "divine" } }
        }),
        25.0,
        250.0,
        "tws_2s_pdps550_noskill",
    )
    .unwrap();
    assert_eq!(
        cond_as.atk_speed, 0.0,
        "conditional/global attack speed lines must NOT pollute local weapon atk_speed"
    );
    // Montante base: (67+100)/2 = 83.5, aps = 1.15; with 100% phys + 50% runes (2x25%) * 1.20 * 1.15 = 288.075 -> max with listed_pdps_norm
    // If conditional 45% AS had multiplied eff_aps, calc_pdps would jump to 418!
    assert!(
        cond_as.proj_es <= 385.0,
        "conditional AS must NOT multiply local weapon eff_aps (got {})",
        cond_as.proj_es
    );
    assert!(
        cond_as.eff_res_score >= 40.0,
        "+4.80% local base crit must receive fair ~43 weight in weapon eff_res_score, got {}",
        cond_as.eff_res_score
    );

    // 4. P0 #4 — Elemental Quarterstaff `proj_es` in `extract_state_stats` preserves `tot_dps * 0.88`!
    let meta_ele_qs = ItemMeta {
        slot_id: SLOT_QUARTERSTAFF,
        base_phys_avg_dmg: 72.0,
        base_ele_avg_dmg: 320.0,
        base_aps: 1.5,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_ele_qs = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ELE, 1, 78, 180, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 77, 20, 0),
    ]);
    let stats_ele_qs = LiveSurfaceValuator::extract_state_stats(&st_ele_qs, &meta_ele_qs);
    // phys_dps ~ 72*(1+0.36)*1.20*1.8 ~ 211; tot_dps ~ 211 + 500*1.8 = 1111 -> 1111*0.88 = 978!
    assert!(
        stats_ele_qs.proj_es >= 850.0,
        "Elemental Quarterstaff proj_es must use max(phys_dps, tot_dps * 0.88), got {}",
        stats_ele_qs.proj_es
    );

    // 5. P1 #9 — Bow `add_proj_chance`, 2H Sword `has_ready_stance`, and Suffix `FAM_SPELL_DMG`!
    let bow_proj_tok = pack_mod(1, FAM_BOW_PROJ_DMG, 1, 80, 54, 0); // 18% * 3
    let mut meta_bow = ItemMeta {
        slot_id: SLOT_BOW,
        ilvl: 82,
        sockets: 2,
        ..ItemMeta::default()
    };
    meta_bow.root_mod_fam_hashes[0] = (bow_proj_tok, fnv1a_lower_hash("AdditionalProjectiles"));
    let bow_stats = LiveSurfaceValuator::extract_state_stats(
        &CraftState::from_slice(&[bow_proj_tok]),
        &meta_bow,
    );
    assert!((bow_stats.add_proj_chance - 18.0).abs() < 1e-6);
    let bow_mf = extract_state_mf(&bow_stats, SurfaceSlot::Bow);
    assert!((bow_mf[15] - 18.0).abs() < 1e-4, "Bow f15 must wire add_proj_chance");

    let rs_tok = pack_mod(0, FAM_BOW_PROJ_DMG, 1, 75, 92, FLG_DESEC);
    let mut meta_sw = ItemMeta {
        slot_id: SLOT_TWO_HAND_SWORD,
        ilvl: 82,
        sockets: 2,
        ..ItemMeta::default()
    };
    meta_sw.root_mod_fam_hashes[0] = (rs_tok, fnv1a_lower_hash("ReadyStanceDamage"));
    let sw_stats =
        LiveSurfaceValuator::extract_state_stats(&CraftState::from_slice(&[rs_tok]), &meta_sw);
    assert!(sw_stats.has_ready_stance);
    let sw_mf = extract_state_mf(&sw_stats, SurfaceSlot::TwoHandSword);
    assert_eq!(sw_mf[15], 45.0, "2H Sword f15 must wire has_ready_stance == 45.0");

    // Suffix FAM_SPELL_DMG (e.g. 1.0.1 Essence of the Sanguar on Wand)
    let sanguar_tok = pack_mod(1, FAM_SPELL_DMG, 1, 63, 28, FLG_CRAFTED);
    let wand_stats = LiveSurfaceValuator::extract_state_stats(
        &CraftState::from_slice(&[sanguar_tok]),
        &ItemMeta {
            slot_id: SLOT_WAND,
            ilvl: 82,
            ..ItemMeta::default()
        },
    );
    assert_eq!(
        wand_stats.more_spell_dmg, 28.0,
        "Suffix FAM_SPELL_DMG (s == 1) must be extracted"
    );

    // 6. P2 #22 — Crossbow `socks >= 3` with NO 3S ratio must return None (GBDT fallback), NOT ratio=1.0!
    let xb_2s_only: Vec<SurfaceListing> = (0..5)
        .map(|i| SurfaceListing {
            id: format!("xb2_{i}"),
            base_type: "Infernal Crossbow".into(),
            ilvl: 82,
            sockets: 2,
            proj_skills: 5,
            proj_es: 620.0 + (i as f64) * 20.0,
            eff_res_score: 30.0,
            price_div: 15.0 + (i as f64) * 2.0,
            source_query: "xb_2s_dps600_proj5".into(),
            ..Default::default()
        })
        .collect();
    let val_xb = LiveSurfaceValuator::from_listings("Crossbow", xb_2s_only);
    let meta_xb_3s = ItemMeta {
        slot_id: SLOT_CROSSBOW,
        base_es: 660,
        base_ev: 300,
        ilvl: 82,
        sockets: 3,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_xb = CraftState::from_slice(&[pack_mod(1, FAM_PROJ_LVL, 1, 82, 5, 0)]);
    assert_eq!(
        val_xb.eval_state_checked(&st_xb, &meta_xb_3s),
        None,
        "3S Crossbow with zero 3S comps must return None for GBDT fallback instead of ratio=1.0"
    );
}


