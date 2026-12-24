//! Unit and regression tests for `live_surface` (all existing invariants + Wave B2 accuracy,
//! resumable rate-limit pacing, lockfile recovery, age decay, Ring/Belt/Focus/Gloves (STR),
//! Sceptre +0 Minion cap, Body Eldra sanity, and symmetric upper-bound OOD guards).

#![forbid(unsafe_code)]

use super::parse::*;
use super::queries::*;
use super::rate_limit::*;
use super::slot_eval::*;
use super::types::*;
use super::*;
use crate::live_comps::{Trade2RateLimitState, save_trade2_rate_limit};
use poe2_craft_solver::lookup_base;
use poe2_craft_solver::state::{
    CraftState, FAM_ATK_SPEED, FAM_BOW_PROJ_DMG, FAM_CAST_SPEED, FAM_CRAFTED_CHASE,
    FAM_CRIT_CHANCE, FAM_CRIT_MULTI, FAM_DESEC_CB, FAM_ELDRA_DECOMP, FAM_ELDRA_S, FAM_ES_RECHARGE,
    FAM_FLAT_AR, FAM_FLAT_ES, FAM_GOOD_CHAOS_RES, FAM_GOOD_INT, FAM_GOOD_LIFE, FAM_GOOD_RARITY,
    FAM_GOOD_RES, FAM_GOOD_RES_T1, FAM_GOOD_SPIRIT, FAM_HORROR, FAM_MELEE_LVL, FAM_MINION, FAM_MS,
    FAM_PCT_AR, FAM_PCT_ES, FAM_PROJ_LVL, FAM_SPELL_DMG, FAM_SPELL_LVL, FLG_CRAFTED, FLG_DESEC,
    FLG_FRAC, ItemMeta, LeafValuator, SCEPTRE_TIER_META, SCEPTRE_TIER_RATTLING, SLOT_AMULET,
    SLOT_BELT, SLOT_BODY, SLOT_BOOTS, SLOT_BOW, SLOT_CROSSBOW, SLOT_FOCUS, SLOT_GLOVES,
    SLOT_HELMET, SLOT_JEWEL, SLOT_QUARTERSTAFF, SLOT_QUIVER, SLOT_RING, SLOT_SCEPTRE, SLOT_WAND,
    pack_mod, projected_es, sceptre_base_tier_from_name,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::time::{Duration, Instant};

fn make_listing(
    id: &str,
    proj_es: f64,
    ms: u8,
    has_horror: bool,
    eff_res: f64,
    price_div: f64,
) -> SurfaceListing {
    SurfaceListing {
        id: id.into(),
        name: format!("Boot {id}"),
        base_type: "Luxurious Slippers".into(),
        ilvl: 82,
        sockets: 2,
        ms,
        has_horror,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: proj_es,
        proj_es,
        ele_res: eff_res,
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
        eff_res_score: eff_res,
        fractured: false,
        crafted: has_horror,
        desecrated: false,
        corrupted: false,
        price_amount: price_div,
        price_currency: "divine".into(),
        price_div,
        price_label: format!("{price_div:.0}d"),
        indexed_utc: String::new(),
        key_stats: format!("{proj_es:.0} ES · {ms}% MS"),
        source_query: "test".into(),
        ..Default::default()
    }
}

fn make_glove_listing(
    id: &str,
    sockets: u8,
    proj_es: f64,
    has_horror: bool,
    ele_res: f64,
    price_div: f64,
    source_query: &str,
) -> SurfaceListing {
    SurfaceListing {
        id: id.into(),
        name: format!("Glove {id}"),
        base_type: "Sirenscale Gloves".into(),
        ilvl: 81,
        sockets,
        ms: 0,
        has_horror,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: proj_es,
        proj_es,
        ele_res,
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
        eff_res_score: ele_res,
        fractured: false,
        crafted: has_horror,
        desecrated: false,
        corrupted: false,
        price_amount: price_div,
        price_currency: "divine".into(),
        price_div,
        price_label: format!("{price_div:.1}d"),
        indexed_utc: String::new(),
        key_stats: format!("{proj_es:.0} ES · {sockets}S"),
        source_query: source_query.into(),
        ..Default::default()
    }
}

fn make_focus_listing(
    id: &str,
    minion_skills: u8,
    spell_skills: u8,
    proj_es: f64,
    ele_res: f64,
    es_recharge: f64,
    price_div: f64,
) -> SurfaceListing {
    let eff = compute_focus_suffix_score(
        minion_skills,
        ele_res,
        0.0,
        0.0,
        es_recharge,
        0.0,
        0.0,
        0.0,
    );
    SurfaceListing {
        id: id.into(),
        name: format!("Focus {id}"),
        base_type: "Sacred Focus".into(),
        ilvl: 82,
        sockets: 1,
        ms: 0,
        has_horror: false,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: proj_es,
        proj_es,
        ele_res,
        chaos_res: 0.0,
        int_attr: 0.0,
        rarity: 0.0,
        minion_skills,
        spell_skills,
        melee_skills: 0,
        proj_skills: 0,
        cast_speed: 0.0,
        atk_speed: 0.0,
        es_recharge,
        crit_score: 0.0,
        more_spell_dmg: 0.0,
        flat_atk_dmg: 0.0,
        spirit: 0.0,
        quality: 20,
        eff_res_score: eff,
        fractured: false,
        crafted: false,
        desecrated: minion_skills > 0,
        corrupted: false,
        price_amount: price_div,
        price_currency: "divine".into(),
        price_div,
        price_label: format!("{price_div:.1}d"),
        indexed_utc: String::new(),
        key_stats: format!("{proj_es:.0} ES · +{minion_skills}M +{spell_skills}S"),
        source_query: "test_focus".into(),
        ..Default::default()
    }
}

#[test]
fn outlier_snipe_does_not_drag_stratum_down() {
    let listings = vec![
        make_listing("snipe", 220.0, 35, true, 40.0, 1.0), // lone 1d snipe outlier!
        make_listing("c1", 215.0, 35, true, 40.0, 10.0),
        make_listing("c2", 218.0, 35, true, 42.0, 11.0),
        make_listing("c3", 222.0, 35, true, 40.0, 12.0),
        make_listing("c4", 225.0, 35, true, 45.0, 14.0),
        make_listing("troll", 220.0, 35, true, 40.0, 200.0), // troll high outlier!
    ];
    let val = LiveSurfaceValuator::from_listings("Boots (INT)", listings);
    let meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 73,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let st = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_PCT_ES, 3, 54, 71, 0),
        pack_mod(0, FAM_FLAT_ES, 4, 25, 20, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 43, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let (fast, fair) = val.eval_state(&st, &meta);
    assert!(
        fast >= 8.0 && (10.0..=16.0).contains(&fair),
        "1d snipe & 200d troll must not corrupt 10-14d stratum: fast={fast}, fair={fair}"
    );
}

#[test]
fn crafted_without_horror_is_strictly_below_horror() {
    let listings = vec![
        make_listing("h1", 210.0, 35, true, 40.0, 11.0),
        make_listing("h2", 215.0, 35, true, 40.0, 12.0),
        make_listing("h3", 220.0, 35, true, 40.0, 13.0),
        make_listing("h4", 225.0, 35, true, 40.0, 14.0),
        make_listing("nh1", 205.0, 35, false, 40.0, 6.0),
        make_listing("nh2", 210.0, 35, false, 40.0, 6.5),
        make_listing("nh3", 215.0, 35, false, 40.0, 7.0),
        make_listing("nh4", 220.0, 35, false, 40.0, 7.5),
    ];
    let val = LiveSurfaceValuator::from_listings("Boots (INT)", listings);
    let meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 73,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_horror = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_PCT_ES, 1, 65, 92, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 43, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let st_crafted_no_horror = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_PCT_ES, 1, 65, 92, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 43, FLG_CRAFTED),
    ]);
    let (_, v_horror) = val.eval_state(&st_horror, &meta);
    let (_, v_locked) = val.eval_state(&st_crafted_no_horror, &meta);
    assert!(
        v_horror > v_locked + 5.0,
        "Horror ({v_horror}d) must strongly beat crafted-locked NO-Horror ({v_locked}d)"
    );
}

#[test]
fn parses_poe2_1_0_object_explicit_mods_and_horror_56pct_es() {
    let entry = serde_json::json!({
        "id": "abc123",
        "item": {
            "name": "Pain Spur",
            "baseType": "Luxurious Slippers",
            "ilvl": 82,
            "sockets": [{"group": 0, "type": "rune"}, {"group": 0, "type": "rune"}],
            "corrupted": false,
            "extended": { "es": 219 },
            "explicitMods": [
                { "description": "23% increased [EnergyShield|Energy Shield]\n+25 to [StunThreshold|Stun Threshold]", "domain": "fractured", "flags": { "fractured": true } },
                { "description": "71% increased [EnergyShield|Energy Shield]", "domain": "explicit" },
                { "description": "35% increased Movement Speed", "domain": "explicit" },
                { "description": "+43% to [Resistances|Cold Resistance]", "domain": "explicit" },
                { "description": "60% increased effect of Socketed Augment Items", "domain": "crafted" }
            ],
            "runeMods": [
                { "description": "56% increased [Armour|Armour], [Evasion|Evasion] and [EnergyShield|Energy Shield]", "domain": "rune" }
            ]
        },
        "listing": {
            "indexed": "2026-12-19T06:00:00Z",
            "price": { "amount": 12.0, "currency": "divine" }
        }
    });
    let sl = parse_trade2_surface_entry(&entry, 22.5, 250.0, "s2_ms35_horror_es175")
        .expect("should parse PoE2 1.0 object mods");
    assert_eq!(sl.sockets, 2);
    assert_eq!(sl.ms, 35);
    assert!(sl.has_horror);
    assert!(sl.fractured);
    assert!(sl.crafted);
    assert_eq!(sl.proj_es, 219.0, "73 * (1 + 0.94 + 0.56) * 1.20 = 219");
    assert_eq!(sl.ele_res, 43.0);
    assert_eq!(sl.eff_res_score, 43.0);
    assert_eq!(sl.price_div, 12.0);
}

#[test]
fn gloves_int_surface_stratifies_2s_1s_horror_and_clean_base_floor() {
    let listings = vec![
        // Clean 2S i80+ base floor (~0.5d)
        make_glove_listing("b1", 2, 88.0, false, 0.0, 0.45, "g2_i80_base_floor"),
        make_glove_listing("b2", 2, 88.0, false, 0.0, 0.50, "g2_i80_base_floor"),
        make_glove_listing("b3", 2, 88.0, false, 0.0, 0.55, "g2_i80_base_floor"),
        make_glove_listing("b4", 2, 88.0, false, 0.0, 0.60, "g2_i80_base_floor"),
        // 2S Horror ES 260..360 -> 25..60d (with snipe + troll outliers)
        make_glove_listing("h_snipe", 2, 310.0, true, 40.0, 1.0, "g2_horror_es240"),
        make_glove_listing("h1", 2, 260.0, true, 40.0, 25.0, "g2_horror_es240"),
        make_glove_listing("h2", 2, 295.0, true, 45.0, 34.0, "g2_horror_es240"),
        make_glove_listing("h3", 2, 315.0, true, 50.0, 40.0, "g2_horror_es240"),
        make_glove_listing("h4", 2, 340.0, true, 50.0, 50.0, "g2_horror_es240"),
        make_glove_listing("h5", 2, 365.0, true, 60.0, 62.0, "g2_horror_es240"),
        make_glove_listing("h_troll", 2, 310.0, true, 40.0, 450.0, "g2_horror_es240"),
        // 2S NO-Horror ES 220..300 -> 4..10d
        make_glove_listing("nh1", 2, 220.0, false, 40.0, 4.0, "g2_nohorror_es160"),
        make_glove_listing("nh2", 2, 255.0, false, 45.0, 6.0, "g2_nohorror_es160"),
        make_glove_listing("nh3", 2, 285.0, false, 50.0, 8.0, "g2_nohorror_es160"),
        make_glove_listing("nh4", 2, 305.0, false, 50.0, 10.0, "g2_nohorror_es160"),
        // 1S NO-Horror ES 200..280 -> 1..3d
        make_glove_listing("s1_1", 1, 200.0, false, 40.0, 1.0, "g1_nohorror_es160"),
        make_glove_listing("s1_2", 1, 230.0, false, 45.0, 1.5, "g1_nohorror_es160"),
        make_glove_listing("s1_3", 1, 260.0, false, 50.0, 2.2, "g1_nohorror_es160"),
        make_glove_listing("s1_4", 1, 285.0, false, 50.0, 3.0, "g1_nohorror_es160"),
    ];
    let val = LiveSurfaceValuator::from_listings("Gloves (INT)", listings);
    let meta_2s = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_es: 54,
        ilvl: 81,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let meta_1s = ItemMeta {
        sockets: 1,
        ..meta_2s
    };
    let meta_str_gloves = ItemMeta {
        base_ar: 100,
        base_es: 0,
        ..meta_2s
    };
    assert!(val.covers_item(&meta_2s));
    assert!(val.covers_item(&meta_1s));
    assert!(!val.covers_item(&meta_str_gloves), "must not cover non-ES gloves");
    assert!(val.clean_base_floor_div() >= 0.40);

    let st_horror = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 65, 55, 0),
        pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 45, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let st_no_horror = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 65, 55, 0),
        pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 65, 45, 0),
    ]);
    let (_, v_2s_horror) = val.eval_state(&st_horror, &meta_2s);
    let (_, v_2s_no_horror) = val.eval_state(&st_no_horror, &meta_2s);
    let (_, v_1s_no_horror) = val.eval_state(&st_no_horror, &meta_1s);

    // 54 + 55 = 109; Horror 2S: 109 * (1 + 0.95 + 0.56) * 1.20 = 328 ES (~38-52d)
    assert!(
        (32.0..=58.0).contains(&v_2s_horror),
        "2S Horror 328 ES Gloves should price 32-58d (resistant to 1d snipe & 450d troll), got {v_2s_horror}"
    );
    assert!(
        v_2s_horror > v_2s_no_horror * 2.0,
        "2S Horror ({v_2s_horror}d) must strongly exceed 2S NO-Horror ({v_2s_no_horror}d)"
    );
    assert!(
        v_2s_no_horror > v_1s_no_horror,
        "2S NO-Horror ({v_2s_no_horror}d) must exceed 1S NO-Horror ({v_1s_no_horror}d)"
    );
}

#[test]
fn focus_surface_stratifies_minion_spell_noskill_and_prices_eagle_maelstrom_sorrow() {
    let listings = vec![
        // +1 Minion, 220..260 ES -> 3..5d (Maelstrom Pith band)
        make_focus_listing("m_lo1", 1, 0, 225.0, 35.0, 0.0, 3.0),
        make_focus_listing("m_lo2", 1, 0, 240.0, 50.0, 0.0, 3.5),
        make_focus_listing("m_lo3", 1, 0, 245.0, 55.0, 0.0, 4.0),
        make_focus_listing("m_lo4", 1, 0, 255.0, 60.0, 0.0, 5.0),
        // +1 Minion, 405..450 ES low-res (10-18d) vs high-res + ES Recharge (45-68d, Eagle Weaver band)
        make_focus_listing("m_hi_lo1", 1, 0, 420.0, 25.0, 0.0, 10.0),
        make_focus_listing("m_hi_lo2", 1, 0, 430.0, 35.0, 0.0, 12.0),
        make_focus_listing("m_hi_mid1", 1, 0, 420.0, 82.0, 0.0, 30.0),
        make_focus_listing("m_hi_mid2", 1, 0, 425.0, 80.0, 0.0, 32.0),
        make_focus_listing("m_hi_snipe", 1, 0, 420.0, 82.0, 26.0, 2.0), // snipe outlier!
        make_focus_listing("m_hi_g1", 1, 0, 418.0, 80.0, 24.0, 45.0),
        make_focus_listing("m_hi_g2", 1, 0, 425.0, 82.0, 26.0, 49.0),
        make_focus_listing("m_hi_g3", 1, 0, 435.0, 85.0, 25.0, 55.0),
        make_focus_listing("m_hi_g4", 1, 0, 445.0, 87.0, 25.0, 68.0),
        // +2 Spell, 260..360 ES
        make_focus_listing("sp1", 0, 2, 260.0, 40.0, 0.0, 12.0),
        make_focus_listing("sp2", 0, 2, 300.0, 50.0, 0.0, 18.0),
        make_focus_listing("sp3", 0, 2, 340.0, 60.0, 0.0, 26.0),
        make_focus_listing("sp4", 0, 2, 370.0, 70.0, 0.0, 35.0),
        // Pure ES (0 skill), 250..310 ES -> 0.5..1.2d (Sorrow Weaver band)
        make_focus_listing("n1", 0, 0, 250.0, 60.0, 0.0, 0.5),
        make_focus_listing("n2", 0, 0, 268.0, 68.0, 0.0, 0.8),
        make_focus_listing("n3", 0, 0, 275.0, 72.0, 0.0, 1.0),
        make_focus_listing("n4", 0, 0, 295.0, 75.0, 0.0, 1.2),
    ];
    let val = LiveSurfaceValuator::from_listings("Focus", listings);
    let meta_sacred = ItemMeta {
        slot_id: SLOT_FOCUS,
        base_es: 81,
        ilvl: 82,
        sockets: 1,
        quality: 20,
        ..ItemMeta::default()
    };
    let meta_tasalian = ItemMeta {
        base_es: 91,
        ..meta_sacred
    };
    let meta_druidic = ItemMeta {
        base_es: 62,
        ..meta_sacred
    };
    assert!(val.covers_item(&meta_sacred));
    assert!(!val.covers_item(&ItemMeta {
        slot_id: SLOT_BOOTS,
        sockets: 2,
        ..ItemMeta::default()
    }));

    // Eagle Weaver finished (420 ES, +1 Minion, 82% Res, T1 26% ES Recharge) -> ~40-55d
    let st_eagle_fin = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 78, 85, 0),
        pack_mod(0, FAM_PCT_ES, 1, 78, 93, 0),
        pack_mod(0, FAM_MINION, 1, 65, 1, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 45, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 2, 65, 37, 0),
        pack_mod(1, FAM_ES_RECHARGE, 1, 75, 26, 0),
    ]);
    // Eagle Weaver pre-Whittle (dead T5 30% Spell Crit instead of ES Recharge) -> lower than finished!
    let st_eagle_pre = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 78, 85, 0),
        pack_mod(0, FAM_PCT_ES, 1, 78, 93, 0),
        pack_mod(0, FAM_MINION, 1, 65, 1, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 45, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 2, 65, 37, 0),
        pack_mod(1, FAM_CRIT_CHANCE, 5, 11, 30, 0),
    ]);
    // Maelstrom Pith (242 ES, +1 Minion, 31 Fire, 26 Int, 20 Cast) -> ~3-6d
    let st_maelstrom = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 2, 65, 80, 0),
        pack_mod(0, FAM_SPELL_DMG, 2, 65, 18, 0),
        pack_mod(0, FAM_MINION, 1, 65, 1, 0),
        pack_mod(1, FAM_GOOD_RES, 3, 50, 31, 0),
        pack_mod(1, FAM_GOOD_INT, 3, 55, 26, 0),
        pack_mod(1, FAM_CAST_SPEED, 3, 55, 20, 0),
    ]);
    // Sorrow Weaver (270 ES, 0 Skill, 68% Res) -> ~0.5-1.5d
    let st_sorrow = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 4, 40, 49, 0),
        pack_mod(0, FAM_PCT_ES, 2, 65, 85, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 2, 65, 36, 0),
        pack_mod(1, FAM_GOOD_RES, 3, 50, 32, 0),
    ]);

    let (_, v_eagle_fin) = val.eval_state(&st_eagle_fin, &meta_sacred);
    let (_, v_eagle_pre) = val.eval_state(&st_eagle_pre, &meta_sacred);
    let (_, v_maelstrom) = val.eval_state(&st_maelstrom, &meta_tasalian);
    let (_, v_sorrow) = val.eval_state(&st_sorrow, &meta_druidic);

    assert!(
        (40.0..=58.0).contains(&v_eagle_fin),
        "Finished Eagle Weaver should price 40-58d, got {v_eagle_fin}"
    );
    assert!(
        v_eagle_fin > v_eagle_pre + 8.0,
        "T1 26% ES Recharge ({v_eagle_fin}d) must strongly beat dead Spell Crit ({v_eagle_pre}d)"
    );
    assert!(
        (3.0..=6.5).contains(&v_maelstrom),
        "Maelstrom Pith should price 3-6.5d, got {v_maelstrom}"
    );
    assert!(
        (0.4..=1.5).contains(&v_sorrow),
        "Sorrow Weaver should price 0.4-1.5d, got {v_sorrow}"
    );
}

#[test]
fn parses_gloves_horror_56pct_and_focus_minion_es_recharge() {
    let glove_entry = serde_json::json!({
        "id": "g_hor_1",
        "item": {
            "name": "Woe Grip",
            "baseType": "Opulent Gloves",
            "ilvl": 81,
            "sockets": [{"group": 0, "type": "rune"}, {"group": 0, "type": "rune"}],
            "corrupted": false,
            "extended": { "es": 310 },
            "explicitMods": [
                { "description": "+55 to maximum [EnergyShield|Energy Shield]", "domain": "explicit" },
                { "description": "95% increased [EnergyShield|Energy Shield]", "domain": "explicit" },
                { "description": "+38% to [Resistances|Fire Resistance]", "domain": "explicit" },
                { "description": "60% increased effect of Socketed Augment Items", "domain": "crafted" }
            ]
        },
        "listing": { "indexed": "2026-12-19T06:00:00Z", "price": { "amount": 35.0, "currency": "divine" } }
    });
    let gl = parse_trade2_surface_entry(&glove_entry, 22.5, 250.0, "g2_horror_es240")
        .expect("should parse 2S Horror Opulent Gloves");
    assert_eq!(gl.sockets, 2);
    assert!(gl.has_horror);
    assert_eq!(gl.proj_es, 310.0, "(48+55) * (1+0.95+0.56) * 1.20 = 310");

    let focus_entry = serde_json::json!({
        "id": "f_ew_1",
        "item": {
            "name": "Eagle Weaver",
            "baseType": "Sacred Focus",
            "ilvl": 82,
            "sockets": [],
            "corrupted": false,
            "extended": { "es": 320 },
            "explicitMods": [
                { "description": "+85 to maximum [EnergyShield|Energy Shield]", "domain": "explicit" },
                { "description": "93% increased [EnergyShield|Energy Shield]", "domain": "explicit" },
                { "description": "+1 to Level of all Minion Skills", "domain": "desecrated" },
                { "description": "+45% to [Resistances|Lightning Resistance]", "domain": "explicit" },
                { "description": "+37% to [Resistances|Cold Resistance]", "domain": "explicit" },
                { "description": "26% increased [ESRechargeRate|Energy Shield Recharge Rate]", "domain": "explicit" }
            ]
        },
        "listing": { "indexed": "2026-12-19T06:00:00Z", "price": { "amount": 49.0, "currency": "divine" } }
    });
    let fl = parse_trade2_surface_entry(&focus_entry, 22.5, 250.0, "f_m1_es360")
        .expect("should parse Sacred Focus");
    assert_eq!(fl.minion_skills, 1);
    assert_eq!(fl.es_recharge, 26.0);
    assert_eq!(fl.proj_es, 420.0, "(81+85) * (1+0.93+0.18) * 1.20 = 420");
    assert!(fl.eff_res_score > 110.0, "82 Res + 1.25*26 ES Recharge = 114.5");
}

#[test]
fn test_wave2_d14_cbf_chill_and_chaos_res_boots_valuation() {
    // 1. Verify compute_boots_suffix_score weights: Chaos Res = 1.70x, CBF = +42.0, CB Imm = +32.0
    let base = compute_boots_suffix_score(0.0, 0.0, 0.0, 0.0, false, false);
    let with_cbf = compute_boots_suffix_score(0.0, 0.0, 0.0, 0.0, true, false);
    let with_chaos_t1 = compute_boots_suffix_score(0.0, 25.0, 0.0, 0.0, false, false);
    assert!((with_cbf - base - 42.0).abs() < 1e-6, "CBF must add +42.0 suffix score");
    assert!(
        (with_chaos_t1 - 42.5).abs() < 1e-6,
        "T1 25% Chaos Res at 1.70x must score 42.5 (matching T1 43% Ele Res), got {with_chaos_t1}"
    );

    // 2. Verify Immune to Chill (val=1) scores modest +12.0 while Cannot be Frozen (val=2) triggers full CBF (+42.0)
    let meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        ilvl: 82,
        base_es: 62,
        sockets: 2,
        ..ItemMeta::default()
    };
    let st_cbf = CraftState::empty()
        .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0))
        .with_added(pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC));
    let st_chill = CraftState::empty()
        .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0))
        .with_added(pack_mod(1, FAM_ELDRA_S, 1, 65, 1, FLG_FRAC));
    let s_cbf = LiveSurfaceValuator::extract_state_stats(&st_cbf, &meta);
    let s_chill = LiveSurfaceValuator::extract_state_stats(&st_chill, &meta);
    assert!(
        (s_cbf.eff_res - 42.0).abs() < 1e-6,
        "Cannot be Frozen (val=2) must score 42.0, got {}",
        s_cbf.eff_res
    );
    assert!(
        (s_chill.eff_res - 12.0).abs() < 1e-6,
        "Immune to Chill (val=1) must score 12.0, got {}",
        s_chill.eff_res
    );

    // 3. Synthetic Boots surface: 191 ES + 35% MS + CBF + Horror ("Wrath Road") prices meaningfully higher than no-CBF
    let mk_boot = |id: &str, es: f64, res: f64, cbf: bool, price: f64| {
        let mut l = make_listing(id, es, 35, true, res, price);
        l.base_type = "Elaborate Sandals".into();
        l.has_cbf = cbf;
        l.fractured = cbf;
        l.eff_res_score = compute_boots_suffix_score(res, 0.0, 0.0, 0.0, cbf, false);
        l.source_query = "s2_ms35_horror_es175".into();
        l
    };
    let surface = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Boots (INT)".into(),
        slot_id: SLOT_BOOTS,
        fetched_at_utc: "2026-12-19T06:00:00Z".into(),
        fetched_at_epoch_s: 1_776_000_000,
        chaos_per_div: 19.0,
        ex_per_div: 250.0,
        queries: Vec::new(),
        listings: vec![
            mk_boot("b1", 185.0, 35.0, false, 6.0),
            mk_boot("b2", 190.0, 40.0, false, 6.5),
            mk_boot("b3", 195.0, 38.0, false, 7.0),
            mk_boot("b4", 192.0, 35.0, true, 8.5),
            mk_boot("b5", 198.0, 42.0, true, 9.0),
            mk_boot("b6", 205.0, 40.0, true, 9.5),
            mk_boot("b7", 240.0, 45.0, false, 12.0),
            mk_boot("b8", 280.0, 45.0, false, 19.0),
            mk_boot("b9", 320.0, 45.0, true, 35.0),
        ],
        clean_base_floor_by_base: HashMap::new(),
        ..Default::default()
    };
    let val = LiveSurfaceValuator::from_surface(surface);
    let st_wrath_cbf = CraftState::empty()
        .with_added(pack_mod(0, FAM_MS, 1, 82, 35, 0))
        .with_added(pack_mod(0, FAM_PCT_ES, 5, 30, 54, 0))
        .with_added(pack_mod(0, FAM_FLAT_ES, 6, 12, 16, 0))
        .with_added(pack_mod(1, FAM_GOOD_INT, 1, 74, 33, 0))
        .with_added(pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC))
        .with_added(pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED));
    let st_wrath_no_cbf = st_wrath_cbf.with_replaced(
        4,
        pack_mod(1, poe2_craft_solver::state::FAM_DEAD_S, 4, 20, 0, FLG_FRAC),
    );
    let (_, v_cbf) = val.eval_state(&st_wrath_cbf, &meta);
    let (_, v_plain) = val.eval_state(&st_wrath_no_cbf, &meta);
    assert!(
        v_cbf > v_plain + 0.5,
        "Wrath Road with Cannot be Frozen ({v_cbf:.2}d) must value meaningfully above plain ({v_plain:.2}d)"
    );
    assert!(
        (6.5..=11.0).contains(&v_cbf),
        "Wrath Road CBF boot should price in 6.5-11d band, got {v_cbf:.2}d"
    );
}

#[test]
fn body_armour_int_surface_prices_high_es_and_spirit_accurately() {
    assert!(is_live_surface_supported("Body Armour (INT)"));
    let mk_body = |id: &str, es: f64, spirit: f64, ele_res: f64, es_rech: f64, price: f64| {
        let eff = compute_body_suffix_score(ele_res, 0.0, 0.0, es_rech, false);
        SurfaceListing {
            id: id.into(),
            name: format!("Robe {id}"),
            base_type: "Vile Robe".into(),
            ilvl: 80,
            sockets: 3,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: es,
            proj_es: es,
            ele_res,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: es_rech,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit,
            quality: 28,
            eff_res_score: eff,
            fractured: true,
            crafted: false,
            desecrated: spirit > 0.0,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.0}d"),
            indexed_utc: String::new(),
            key_stats: format!("{es:.0} ES · +{spirit:.0} Spirit"),
            source_query: if spirit >= 45.0 { "b_spirit45_es800" } else { "b_es1050" }.into(),
            ..Default::default()
        }
    };
    let surface = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Body Armour (INT)".into(),
        slot_id: SLOT_BODY,
        fetched_at_utc: "2026-12-19T13:00:00Z".into(),
        fetched_at_epoch_s: 1_776_000_000,
        chaos_per_div: 21.0,
        ex_per_div: 286.0,
        queries: Vec::new(),
        listings: vec![
            // Pure-ES cliff: 1018 ES (~18d) -> 1060 ES (30d) -> 1102 ES (48d) -> 1132 ES (85d)
            mk_body("e1", 980.0, 0.0, 65.0, 0.0, 12.0),
            mk_body("e2", 1020.0, 0.0, 68.0, 0.0, 19.0),
            mk_body("e3", 1060.0, 0.0, 70.0, 0.0, 32.0),
            mk_body("e4", 1102.0, 0.0, 72.0, 0.0, 50.0),
            mk_body("e5", 1122.0, 0.0, 75.0, 0.0, 78.0),
            mk_body("e6", 1135.0, 0.0, 75.0, 0.0, 90.0),
            mk_body("e7", 1158.0, 0.0, 70.0, 0.0, 110.0),
            // Spirit 45-54 stratum: 880 ES + 47-51 Spirit = 70-138d scaling with suffix quality!
            mk_body("s1", 865.0, 48.0, 35.0, 0.0, 62.0),
            mk_body("s2", 875.0, 49.0, 35.0, 0.0, 68.0),
            mk_body("s3", 883.0, 51.0, 72.0, 0.0, 78.0),
            mk_body("s4", 885.0, 48.0, 65.0, 22.0, 92.0),
            mk_body("s5", 897.0, 48.0, 75.0, 23.0, 105.0),
            mk_body("s6", 915.0, 50.0, 105.0, 0.0, 138.0),
        ],
        clean_base_floor_by_base: HashMap::new(),
        ..Default::default()
    };
    let val = LiveSurfaceValuator::from_surface(surface);
    let meta_q28 = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 171,
        ilvl: 80,
        sockets: 3,
        quality: 28,
        actual_quality: 28,
        actual_sockets: 3,
        actual_rune_es_inc: 60,
        extra_flat_es: -3,
        ..Default::default()
    };
    let st_1018 = CraftState::empty()
        .with_added(pack_mod(0, poe2_craft_solver::state::FAM_HYB_ES_FLAT, 2, 60, 38, FLG_FRAC))
        .with_added(pack_mod(0, FAM_FLAT_ES, 1, 79, 94, 0))
        .with_added(pack_mod(0, FAM_PCT_ES, 4, 54, 79, poe2_craft_solver::state::FLG_DESEC))
        .with_added(pack_mod(1, FAM_GOOD_RES, 2, 71, 36, 0))
        .with_added(pack_mod(1, FAM_GOOD_RES, 3, 60, 32, FLG_CRAFTED));
    let st_1132 = CraftState::empty()
        .with_added(pack_mod(0, poe2_craft_solver::state::FAM_HYB_ES_FLAT, 2, 60, 38, FLG_FRAC))
        .with_added(pack_mod(0, FAM_FLAT_ES, 1, 79, 95, 0))
        .with_added(pack_mod(0, FAM_PCT_ES, 1, 75, 109, 0))
        .with_added(pack_mod(1, FAM_GOOD_RES, 2, 71, 39, 0))
        .with_added(pack_mod(1, FAM_GOOD_RES, 3, 60, 34, FLG_CRAFTED));

    assert!(val.covers_item(&meta_q28), "Body Armour (INT) live surface must cover pure-ES Vile Robe!");
    assert_eq!(projected_es(&st_1018, &meta_q28, false), 1018);
    assert_eq!(projected_es(&st_1132, &meta_q28, false), 1132);
    let (_, v_1018) = val.eval_state(&st_1018, &meta_q28);
    let (_, v_1132) = val.eval_state(&st_1132, &meta_q28);
    assert!(
        v_1132 > v_1018 + 40.0,
        "1132 ES chest ({v_1132:.1}d) must command massive premium over 1018 ES ({v_1018:.1}d)"
    );

    let meta_q26 = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 171,
        ilvl: 80,
        sockets: 3,
        quality: 26,
        actual_quality: 26,
        actual_sockets: 3,
        actual_rune_es_inc: 60,
        ..Default::default()
    };
    let st_spirit_1suf = CraftState::empty()
        .with_added(pack_mod(0, FAM_FLAT_ES, 1, 79, 91, FLG_FRAC))
        .with_added(pack_mod(0, FAM_PCT_ES, 1, 75, 107, 0))
        .with_added(pack_mod(0, FAM_GOOD_SPIRIT, 4, 54, 47, poe2_craft_solver::state::FLG_DESEC))
        .with_added(pack_mod(1, FAM_GOOD_RES, 2, 71, 37, 0));
    let st_spirit_2suf = st_spirit_1suf
        .with_added(pack_mod(1, FAM_ES_RECHARGE, 2, 66, 23, 0));
    assert_eq!(projected_es(&st_spirit_1suf, &meta_q26, false), 881);
    let (_, v_sp1) = val.eval_state(&st_spirit_1suf, &meta_q26);
    let (_, v_sp2) = val.eval_state(&st_spirit_2suf, &meta_q26);
    assert!(
        v_sp1 >= 55.0 && v_sp2 > v_sp1 + 5.0,
        "881 ES +47 Spirit chest must value high ({v_sp1:.1}d) and reward finished 2nd suffix ({v_sp2:.1}d)"
    );
}

#[test]
fn helmet_int_surface_stratifies_minion_and_pure_es() {
    assert!(is_live_surface_supported("Helmet (INT)"));
    assert!(is_live_surface_supported("helmet (int)"));
    assert!(is_live_surface_supported("helmet_int"));

    // Verify query specs: 6 compact pure-INT queries (2S + 1S), each <= 4 stat filters
    let specs = helmet_int_query_specs();
    assert_eq!(specs.len(), 6);
    for spec in &specs {
        let eq = &spec.body["query"]["filters"]["equipment_filters"]["filters"];
        assert_eq!(eq["ar"]["max"], 0, "pure INT helmet query {} must set ar.max=0", spec.tag);
        assert_eq!(eq["ev"]["max"], 0, "pure INT helmet query {} must set ev.max=0", spec.tag);
        let n_stat_filters: usize = spec.body["query"]["stats"]
            .as_array()
            .map(|groups| {
                groups
                    .iter()
                    .map(|g| g["filters"].as_array().map_or(0, Vec::len))
                    .sum()
            })
            .unwrap_or(0);
        assert!(
            n_stat_filters <= 4,
            "helmet query {} has {} stat filters (> 4 unauth cap)",
            spec.tag,
            n_stat_filters
        );
    }

    // Verify parse_trade2_surface_entry on a PoE2 1.0 Skycrown Tiara JSON entry
    let helm_entry = serde_json::json!({
        "id": "h_parse_1",
        "item": {
            "name": "Mind Crown",
            "baseType": "Skycrown Tiara",
            "ilvl": 82,
            "sockets": [{"group": 0, "type": "rune"}],
            "corrupted": false,
            "extended": { "es": 410 },
            "explicitMods": [
                { "description": "+78 to maximum [EnergyShield|Energy Shield]", "domain": "explicit" },
                { "description": "95% increased [EnergyShield|Energy Shield]", "domain": "explicit" },
                { "description": "+2 to Level of all Minion Skills", "domain": "explicit" },
                { "description": "+24% to [Resistances|Chaos Resistance]", "domain": "explicit" },
                { "description": "17% increased Rarity of Items found", "domain": "explicit" }
            ]
        },
        "listing": { "indexed": "2026-12-19T15:00:00Z", "price": { "amount": 25.0, "currency": "divine" } }
    });
    let parsed_hl = parse_trade2_surface_entry(&helm_entry, 21.0, 286.0, "h_m2_es300")
        .expect("should parse Skycrown Tiara");
    assert_eq!(parsed_hl.minion_skills, 2);
    assert_eq!(parsed_hl.chaos_res, 24.0);
    assert_eq!(parsed_hl.rarity, 17.0);
    // (90 + 78) * (1 + 0.95 + 0.18) * 1.20 = 429.408 -> 429
    assert_eq!(parsed_hl.proj_es, 429.0);
    assert!(parsed_hl.eff_res_score > 70.0, "24*1.80 + 17*1.60 = 70.4");

    let mk_helm = |id: &str,
                   sockets: u8,
                   es: f64,
                   minion: u8,
                   ele_res: f64,
                   chaos_res: f64,
                   rarity: f64,
                   price: f64,
                   src: &str| {
        let eff = compute_helmet_suffix_score(ele_res, chaos_res, 0.0, rarity, 0.0);
        SurfaceListing {
            id: id.into(),
            name: format!("Tiara {id}"),
            base_type: "Skycrown Tiara".into(),
            ilvl: 82,
            sockets,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: es,
            proj_es: es,
            ele_res,
            chaos_res,
            int_attr: 0.0,
            rarity,
            minion_skills: minion,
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
            key_stats: format!("{es:.0} ES · +{minion} Minion"),
            source_query: src.into(),
            ..Default::default()
        }
    };

    let listings = vec![
        // Clean 2S i80+ base floor (~1.5d)
        mk_helm("base1", 2, 145.0, 0, 0.0, 0.0, 0.0, 1.4, "h_2s_i80_base"),
        mk_helm("base2", 2, 145.0, 0, 0.0, 0.0, 0.0, 1.5, "h_2s_i80_base"),
        mk_helm("base3", 2, 145.0, 0, 0.0, 0.0, 0.0, 1.6, "h_2s_i80_base"),
        mk_helm("base4", 2, 145.0, 0, 0.0, 0.0, 0.0, 1.8, "h_2s_i80_base"),
        // +2 Minion stratum: 330 ES (~9d) -> 430 ES (~26d) -> 495 ES (~55d)
        mk_helm("m_snipe", 1, 430.0, 2, 40.0, 22.0, 0.0, 1.0, "h_m2_es300"),
        mk_helm("m1", 1, 330.0, 2, 40.0, 0.0, 0.0, 8.5, "h_m2_es300"),
        mk_helm("m2", 1, 355.0, 2, 42.0, 0.0, 0.0, 11.0, "h_m2_es300"),
        mk_helm("m3", 1, 395.0, 2, 42.0, 18.0, 0.0, 18.0, "h_m2_es300"),
        mk_helm("m4", 1, 425.0, 2, 44.0, 22.0, 0.0, 25.0, "h_m2_es300"),
        mk_helm("m5", 2, 465.0, 2, 44.0, 24.0, 16.0, 42.0, "h_m2_es450"),
        mk_helm("m6", 2, 495.0, 2, 45.0, 25.0, 17.0, 56.0, "h_m2_es450"),
        mk_helm("m_troll", 2, 430.0, 2, 40.0, 22.0, 0.0, 350.0, "h_m2_es450"),
        // Pure ES (0 Minion) stratum: 390 ES (~2d) -> 450 ES (~5d) -> 530 ES (~16d)
        mk_helm("e1", 1, 385.0, 0, 42.0, 0.0, 0.0, 1.8, "h_es380_noskill"),
        mk_helm("e2", 1, 415.0, 0, 44.0, 0.0, 0.0, 2.8, "h_es380_noskill"),
        mk_helm("e3", 1, 450.0, 0, 44.0, 20.0, 0.0, 5.2, "h_es380_noskill"),
        mk_helm("e4", 2, 495.0, 0, 44.0, 22.0, 16.0, 10.5, "h_es500_noskill"),
        mk_helm("e5", 2, 525.0, 0, 45.0, 24.0, 17.0, 16.0, "h_es500_noskill"),
        mk_helm("e6", 2, 560.0, 0, 45.0, 25.0, 18.0, 24.0, "h_es500_noskill"),
    ];

    let val = LiveSurfaceValuator::from_listings("Helmet (INT)", listings);
    assert!(val.clean_base_floor_div() >= 1.3, "clean 2S base floor should load from h_2s_i80_base");

    // Verify strata_summaries lists 2S/1S +2 Minion before Pure ES (0 Minion)
    let summaries = val.strata_summaries();
    assert_eq!(summaries.len(), 4);
    assert_eq!(summaries[0].label, "2S · +2 Minion");
    assert_eq!(summaries[1].label, "1S · +2 Minion");
    assert_eq!(summaries[2].label, "2S · Pure ES (0 Minion)");
    assert_eq!(summaries[3].label, "1S · Pure ES (0 Minion)");

    let meta_int = ItemMeta {
        slot_id: SLOT_HELMET,
        base_es: 90,
        ilvl: 82,
        sockets: 1,
        quality: 20,
        ..ItemMeta::default()
    };
    let meta_int_2s = ItemMeta {
        sockets: 2,
        ..meta_int
    };
    let meta_hybrid = ItemMeta {
        base_ar: 120,
        ..meta_int
    };
    let meta_boots = ItemMeta {
        slot_id: SLOT_BOOTS,
        sockets: 2,
        ..meta_int
    };
    assert!(val.covers_item(&meta_int), "must cover pure-ES 1S Helmet (INT)");
    assert!(val.covers_item(&meta_int_2s), "must cover pure-ES 2S Helmet (INT)");
    assert!(!val.covers_item(&meta_hybrid), "must reject AR/ES hybrid helmet");
    assert!(!val.covers_item(&meta_boots), "must reject non-Helmet slot");

    // Same ~429 ES + 44% Ele Res + 22% Chaos Res: +2 Minion vs Pure ES (0 Minion)
    let st_m2_429 = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 78, 78, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
        pack_mod(1, FAM_MINION, 1, 41, 2, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 44, 0),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 22, 0),
    ]);
    let st_pure_429 = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 78, 78, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 44, 0),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 22, 0),
    ]);
    // Higher ES variants for monotonicity checks
    let st_m2_340 = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 3, 55, 50, 0),
        pack_mod(0, FAM_PCT_ES, 3, 54, 84, 0),
        pack_mod(1, FAM_MINION, 1, 41, 2, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
    ]);
    let st_pure_530 = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 78, 86, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 115, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 45, 0),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 24, 0),
        pack_mod(1, FAM_GOOD_RARITY, 1, 40, 17, 0),
    ]);

    let (_, v_m2_429) = val.eval_state(&st_m2_429, &meta_int);
    let (_, v_pure_429) = val.eval_state(&st_pure_429, &meta_int);
    let (_, v_m2_340) = val.eval_state(&st_m2_340, &meta_int);
    let (_, v_pure_530) = val.eval_state(&st_pure_530, &meta_int_2s);

    assert!(
        v_m2_429 > v_pure_429 * 3.0,
        "+2 Minion 429 ES ({v_m2_429}d) must strongly exceed Pure ES 429 ES ({v_pure_429}d)"
    );
    assert!(
        v_m2_429 > v_m2_340 + 8.0,
        "+2 Minion ES monotonicity: 429 ES ({v_m2_429}d) > 340 ES ({v_m2_340}d)"
    );
    assert!(
        v_pure_530 > v_pure_429 + 6.0,
        "Pure ES monotonicity: 530 ES ({v_pure_530}d) > 429 ES ({v_pure_429}d)"
    );

    // Clean 2S unfractured base floor respected even with 0 ES mods
    let st_empty = CraftState::empty();
    let (_, v_base) = val.eval_state(&st_empty, &meta_int_2s);
    assert!(
        v_base >= val.clean_base_floor_div() - 0.01,
        "clean 2S i82 Helmet base ({v_base}d) must retain clean 2S base floor ({:.2}d)",
        val.clean_base_floor_div()
    );

    // matching_comps returns stratum-appropriate listings
    let m2_comps = val.matching_comps(&st_m2_429, &meta_int, 3);
    assert!(!m2_comps.is_empty(), "must return +2 Minion comps");
    assert!(
        m2_comps.iter().all(|c| c.minion_skills == 2),
        "all +2 Minion matching_comps must carry minion_skills == 2"
    );
    let pure_comps = val.matching_comps(&st_pure_429, &meta_int, 3);
    assert!(!pure_comps.is_empty(), "must return Pure ES comps");
    assert!(
        pure_comps.iter().all(|c| c.minion_skills == 0),
        "all Pure ES matching_comps must carry minion_skills == 0"
    );
}

#[test]
fn amulet_surface_stratifies_plus3_skills_and_spirit_monotonically() {
    assert!(is_live_surface_supported("Amulet"));
    assert!(is_live_surface_supported("amulet"));
    assert!(is_live_surface_supported("amulets"));

    // 1. Verify query specs: 14 Amulet queries (incl. +4 Breach strata), accessory.amulet, securable, price asc, <= 4 stat filters
    let specs = amulet_query_specs();
    assert_eq!(specs.len(), 14);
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
            "a_melee3_spirit",
            "a_melee3",
            "a_minion3_spirit",
            "a_minion3",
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
fn boots_1s_covered_by_live_surface_and_never_inflates_dusk_spark() {
    let mut listings = vec![
        make_listing("b2_1", 250.0, 30, true, 60.0, 12.0),
        make_listing("b2_2", 260.0, 30, true, 65.0, 14.0),
        make_listing("b2_3", 240.0, 30, true, 55.0, 11.0),
        make_listing("b2_4", 270.0, 30, true, 70.0, 15.0),
        make_listing("b2_nh1", 250.0, 35, false, 60.0, 9.0),
        make_listing("b2_nh2", 260.0, 35, false, 65.0, 10.0),
        make_listing("b2_nh3", 240.0, 35, false, 55.0, 8.0),
        make_listing("b2_nh4", 270.0, 35, false, 70.0, 11.0),
    ];
    // Live 1S 30% MS 220-260 ES boots sit at 2-5c (~0.10-0.22d)
    for (idx, (es, px)) in [(230.0, 0.12), (245.0, 0.16), (255.0, 0.20), (265.0, 0.25)]
        .into_iter()
        .enumerate()
    {
        let mut l = make_listing(&format!("s1_{idx}"), es, 30, false, 65.0, px);
        l.sockets = 1;
        l.source_query = "s1_ms30_es170".into();
        listings.push(l);
    }
    let val = LiveSurfaceValuator::from_listings("Boots (INT)", listings);
    let meta_1s = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 80,
        ilvl: 80,
        sockets: 1,
        quality: 0,
        ..ItemMeta::default()
    };
    assert!(val.covers_item(&meta_1s), "Boots (INT) LiveSurfaceValuator must cover 1S boots instead of GBDT fallback");

    // Dusk Spark as-is (1S, 0% MS, 250 ES proj) -> vendor/1c salvage (<= 0.05d)
    let st_0ms = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
        pack_mod(0, FAM_FLAT_ES, 7, 1, 15, 0),
        pack_mod(1, FAM_GOOD_RES, 3, 60, 31, 0),
        pack_mod(1, FAM_GOOD_RES, 2, 71, 40, 0),
    ]);
    let (_, v_0ms) = val.eval_state(&st_0ms, &meta_1s);
    assert!(v_0ms <= 0.05, "1S 0% MS Dusk Spark must stay <= 0.05d, got {v_0ms:.3}d");

    // Dusk Spark even after Eldra CBF + Hysteria 30% MS on 1S -> stays realistic (< 0.45d, NOT 2.36d GBDT hallucination!)
    let st_30ms_cbf = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 1, 65, 95, 0),
        pack_mod(0, FAM_MS, 2, 65, 30, FLG_CRAFTED),
        pack_mod(1, FAM_GOOD_RES, 2, 71, 40, 0),
        pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC),
    ]);
    let (_, v_30ms) = val.eval_state(&st_30ms_cbf, &meta_1s);
    assert!(
        v_30ms < 0.55,
        "1S 30% MS 250 ES CBF boot must stay < 0.55d (not 2.36d GBDT hallucination!), got {v_30ms:.3}d"
    );
}

#[test]
fn two_hand_sword_surface_queries_parsing_covers_and_monotonic_valuation() {
    assert!(is_live_surface_supported("Two-Hand Sword"));
    assert!(is_live_surface_supported("two_hand_sword"));
    assert!(is_live_surface_supported("2h sword"));
    assert_eq!(SUPPORTED_SURFACE_SLOTS.len(), 19);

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
        assert!(
            spec.body["query"]["filters"]["equipment_filters"]["filters"]["pdps"]["min"]
                .as_u64()
                .is_some_and(|v| v >= 550)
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
    // Un-runed 2S Crossbow (listed 672 DPS, 280 pDPS) normalizes to Q20 + 2x 18% Iron Runes (+36% phys -> ~773 DPS)
    assert_eq!(parsed.listed_es, 672.0);
    assert!(
        parsed.proj_es >= 750.0 && parsed.proj_es <= 785.0,
        "2S un-runed Crossbow should normalize to Q20 + 2x Iron Runes, got {}",
        parsed.proj_es
    );
    assert_eq!(parsed.proj_skills, 5);
    assert!(parsed.has_grenade_mod());
    assert!(parsed.eff_res_score >= 60.0);

    // When 2x 18% Iron Runes are ALREADY socketed, normalization preserves exact 672 DPS without double-counting
    let mut entry_runed = entry.clone();
    entry_runed["item"]["runeMods"] = serde_json::json!([
        "18% increased Physical Damage",
        "18% increased Physical Damage"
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
fn wave2b_mid_warm_429_preserves_unfetched_previous_strata() {
    let prev = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Focus".into(),
        slot_id: SLOT_FOCUS,
        fetched_at_utc: "2026-12-21T00:00:00Z".into(),
        fetched_at_epoch_s: 1_700_000_000,
        chaos_per_div: 22.5,
        ex_per_div: 250.0,
        queries: vec![
            SurfaceQueryMeta {
                tag: "f_m1_es200".into(),
                total_matches: 100,
                fetched_count: 1,
                search_id: "old_m1".into(),
                ..Default::default()
            },
            SurfaceQueryMeta {
                tag: "f_es240_noskill".into(),
                total_matches: 200,
                fetched_count: 1,
                search_id: "old_noskill".into(),
                ..Default::default()
            },
        ],
        listings: vec![
            SurfaceListing {
                source_query: "f_m1_es200".into(),
                ..make_focus_listing("old_m1_1", 1, 0, 260.0, 45.0, 0.0, 4.0)
            },
            SurfaceListing {
                source_query: "f_es240_noskill".into(),
                ..make_focus_listing("old_ns_1", 0, 0, 320.0, 60.0, 0.0, 1.5)
            },
        ],
        clean_base_floor_by_base: HashMap::new(),
        ..Default::default()
    };

    // Simulate warming query 1 (`f_m1_es200`) succeeding and query 2 (`f_es240_noskill`) aborting on 429!
    let fresh_listings = vec![SurfaceListing {
        source_query: "f_m1_es200".into(),
        ..make_focus_listing("new_m1_1", 1, 0, 270.0, 50.0, 0.0, 5.0)
    }];
    let fresh_queries = vec![SurfaceQueryMeta {
        tag: "f_m1_es200".into(),
        total_matches: 120,
        fetched_count: 1,
        search_id: "new_m1".into(),
        ..Default::default()
    }];
    let mut completed = HashSet::new();
    completed.insert("f_m1_es200".to_string());

    let (merged_l, merged_q) =
        merge_surface_with_previous(&fresh_listings, &fresh_queries, Some(&prev), &completed);
    let ids: HashSet<&str> = merged_l.iter().map(|l| l.id.as_str()).collect();
    assert!(ids.contains("new_m1_1"), "must keep newly fetched listing");
    assert!(
        ids.contains("old_ns_1"),
        "429 abort MUST preserve un-fetched Pure-ES stratum from previous surface!"
    );
    assert!(
        !ids.contains("old_m1_1"),
        "completed query's stale listing should be replaced by fresh data"
    );
    assert!(
        merged_q.iter().any(|q| q.tag == "f_es240_noskill"),
        "must preserve un-fetched query metadata"
    );
}

#[test]
fn wave2b_multi_window_ggg_rate_limit_parser_respects_60s_and_300s_windows() {
    let mut hdrs: HashMap<&str, &str> = HashMap::new();
    hdrs.insert("x-rate-limit-ip", "5:10:60,15:60:120,30:300:600");
    hdrs.insert("x-rate-limit-ip-state", "1:10:0,14:60:0,5:300:0");
    hdrs.insert("x-rate-limit-account", "12:60:60,25:300:600");
    hdrs.insert("x-rate-limit-account-state", "12:60:0,24:300:0");

    // Account rule at 24/25 on 300s window -> MUST NOT cap at 12s!
    let (ra, pace_ms) = parse_rate_limit_header_pairs(
        Some("ip,account"),
        Some("45"),
        |k| hdrs.get(k).copied(),
    );
    assert_eq!(ra, Some(45));
    assert!(
        pace_ms >= 300_000,
        "24/25 on 300s window must yield full 300s cooldown (no 12s cap), got {pace_ms}ms"
    );

    // 40% headroom reservation at 60% usage (`9/15` on 60s window) -> paces >= 8s
    hdrs.insert("x-rate-limit-ip-state", "1:10:0,9:60:0,5:300:0");
    let (_, pace_60pct) =
        parse_rate_limit_header_pairs(Some("ip"), None, |k| hdrs.get(k).copied());
    assert!(
        pace_60pct >= 6_000,
        "60% usage on 60s window must reserve 40% headroom, got {pace_60pct}ms"
    );
}

#[test]
fn wave2b_body_armour_stratifies_vile_robe_vs_raiment_and_2s_vs_3s() {
    let mk_body = |id: &str, base: &str, socks: u8, es: f64, price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Body {id}"),
        base_type: base.into(),
        ilvl: 82,
        sockets: socks,
        ms: 0,
        has_horror: false,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: es,
        proj_es: es,
        ele_res: 70.0,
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
        quality: 25,
        eff_res_score: 106.0,
        fractured: false,
        crafted: false,
        desecrated: false,
        corrupted: false,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.1}d"),
        indexed_utc: String::new(),
        key_stats: format!("{es:.0} ES · {socks}S"),
        source_query: "b_es920".into(),
        ..Default::default()
    };
    let listings = vec![
        // 3S Vile Robe ~900 ES -> 35-42d
        mk_body("v3_1", "Vile Robe", 3, 880.0, 35.0),
        mk_body("v3_2", "Vile Robe", 3, 900.0, 38.0),
        mk_body("v3_3", "Vile Robe", 3, 920.0, 42.0),
        // 2S Vile Robe ~900 ES -> 12-16d
        mk_body("v2_1", "Vile Robe", 2, 880.0, 12.0),
        mk_body("v2_2", "Vile Robe", 2, 900.0, 14.0),
        mk_body("v2_3", "Vile Robe", 2, 920.0, 16.0),
        // 3S Flowing Raiment ~900 ES -> 6-10d
        mk_body("r3_1", "Flowing Raiment", 3, 880.0, 6.0),
        mk_body("r3_2", "Flowing Raiment", 3, 900.0, 8.0),
        mk_body("r3_3", "Flowing Raiment", 3, 920.0, 10.0),
    ];
    let val = LiveSurfaceValuator::from_listings("Body Armour (INT)", listings);
    let st = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 78, 95, 0),
        pack_mod(0, FAM_PCT_ES, 2, 74, 92, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 2, 65, 38, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 2, 65, 36, 0),
    ]);
    let meta_vile_3s = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 171,
        ilvl: 82,
        sockets: 3,
        quality: 25,
        actual_quality: 25,
        ..ItemMeta::default()
    };
    let meta_vile_2s = ItemMeta {
        sockets: 2,
        ..meta_vile_3s
    };
    let meta_raiment_3s = ItemMeta {
        base_es: 153,
        ..meta_vile_3s
    };
    let (_, v_vile_3s) = val.eval_state(&st, &meta_vile_3s);
    let (_, v_vile_2s) = val.eval_state(&st, &meta_vile_2s);
    let (_, v_raiment_3s) = val.eval_state(&st, &meta_raiment_3s);
    assert!(
        v_vile_3s > v_raiment_3s * 2.5,
        "3S Vile Robe ({v_vile_3s}d) must not be diluted by Flowing Raiment ({v_raiment_3s}d)"
    );
    assert!(
        v_vile_3s > v_vile_2s * 1.8,
        "3S Vile Robe ({v_vile_3s}d) must strongly exceed 2S Vile Robe ({v_vile_2s}d)"
    );
}

#[test]
fn wave2b_focus_missing_pure_es_stratum_signals_fallback_and_16_slots_supported() {
    // Truncated Focus surface with ONLY +1 Minion listings (0 Pure-ES listings)
    let listings = vec![
        make_focus_listing("m1", 1, 0, 360.0, 50.0, 0.0, 12.0),
        make_focus_listing("m2", 1, 0, 380.0, 55.0, 0.0, 15.0),
        make_focus_listing("m3", 1, 0, 400.0, 60.0, 0.0, 18.0),
    ];
    let val = LiveSurfaceValuator::from_listings("Focus", listings);
    let meta = ItemMeta {
        slot_id: SLOT_FOCUS,
        base_es: 81,
        ilvl: 82,
        sockets: 1,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_pure_es = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 78, 82, 0),
        pack_mod(0, FAM_PCT_ES, 1, 78, 98, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
    ]);
    assert!(
        val.eval_state_checked(&st_pure_es, &meta).is_none(),
        "missing Pure-ES Focus stratum MUST return None from eval_state_checked so engine falls back to GBDT (never 0.00d!)"
    );

    assert_eq!(SUPPORTED_SURFACE_SLOTS.len(), 19);
    for slot in SUPPORTED_SURFACE_SLOTS {
        assert!(
            is_live_surface_supported(slot),
            "expected surface support for {slot}"
        );
    }
    assert!(is_live_surface_supported("Ruby Jewel"));
    assert!(is_live_surface_supported("Emerald Jewel"));
}

#[test]
fn wave3b_focus_pure_es_high_es_above_cheap_ceiling_signals_fallback_and_spec_has_es490() {
    // Focus query specs MUST include an endgame 490+ ES Pure-ES cliff query (not just 240/400 ES)
    let specs = focus_query_specs();
    assert!(
        specs.iter().any(|s| s.tag == "f_es490_noskill"),
        "focus_query_specs must include f_es490_noskill to sample 500+ ES Pure-ES Foci"
    );

    // If a cached Focus surface only has cheap 400..472 ES Pure-ES comps, evaluating a 522 ES
    // 3x-T1 Sacred Focus MUST return None (fallback to GBDT) rather than extrapolating 1c junk!
    let listings = vec![
        make_focus_listing("p1", 0, 0, 415.0, 40.0, 0.0, 0.036),
        make_focus_listing("p2", 0, 0, 435.0, 50.0, 0.0, 0.036),
        make_focus_listing("p3", 0, 0, 455.0, 85.0, 18.0, 0.036),
        make_focus_listing("p4", 0, 0, 472.0, 57.0, 0.0, 0.036),
    ];
    let val = LiveSurfaceValuator::from_listings("Focus", listings);
    let meta = ItemMeta {
        slot_id: SLOT_FOCUS,
        base_es: 81,
        ilvl: 82,
        sockets: 1,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_522 = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 78, 82, 0),
        pack_mod(0, FAM_PCT_ES, 1, 78, 98, 0),
        pack_mod(0, FAM_PCT_ES, 1, 78, 41, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_CAST_SPEED, 1, 75, 24, 0),
        pack_mod(1, FAM_GOOD_INT, 1, 75, 31, 0),
    ]);
    assert!(
        val.eval_state_checked(&st_522, &meta).is_none(),
        "522 ES Pure-ES Focus above 472 ES cheap-end ceiling MUST signal fallback (None)"
    );

    // Once 490+ ES comps exist (e.g. 520 ES @ 2.0d), Pure-ES Focus evaluates directly from live surface!
    let mut with_high = vec![
        make_focus_listing("p1", 0, 0, 415.0, 40.0, 0.0, 0.036),
        make_focus_listing("p2", 0, 0, 435.0, 50.0, 0.0, 0.036),
        make_focus_listing("p3", 0, 0, 455.0, 85.0, 18.0, 0.036),
        make_focus_listing("p4", 0, 0, 472.0, 57.0, 0.0, 0.036),
        make_focus_listing("p5", 0, 0, 515.0, 80.0, 20.0, 2.0),
        make_focus_listing("p6", 0, 0, 530.0, 90.0, 22.0, 4.0),
    ];
    with_high.push(make_focus_listing("p7", 0, 0, 525.0, 85.0, 20.0, 3.0));
    let val_hi = LiveSurfaceValuator::from_listings("Focus", with_high);
    let (_, fair) = val_hi
        .eval_state_checked(&st_522, &meta)
        .expect("populated 515..530 ES Pure-ES Focus stratum must evaluate live");
    assert!(
        fair >= 1.5,
        "522 ES Pure-ES Focus with populated 515..530 ES comps should value >= 1.5d, got {fair:.2}d"
    );
}

#[test]
fn wave3b_body_armour_vile_floor_never_leaks_to_2s_raiment_and_sparse_2pt_outlier_defers() {
    let mk_body = |id: &str, base: &str, socks: u8, q: u8, es: f64, price: f64, src: &str| SurfaceListing {
        id: id.into(),
        name: format!("Body {id}"),
        base_type: base.into(),
        ilvl: 82,
        sockets: socks,
        ms: 0,
        has_horror: false,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: es,
        proj_es: es,
        ele_res: 35.0,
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
        quality: q,
        eff_res_score: 35.0,
        fractured: false,
        crafted: false,
        desecrated: false,
        corrupted: false,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.1}d"),
        indexed_utc: String::new(),
        key_stats: format!("{es:.0} ES · {socks}S"),
        source_query: src.into(),
        ..Default::default()
    };
    let listings = vec![
        // 3S Vile Robe Q25+ clean base comps -> 20d floor
        mk_body("vb1", "Vile Robe", 3, 26, 280.0, 20.0, "b_3s_q25_base"),
        mk_body("vb2", "Vile Robe", 3, 27, 290.0, 22.0, "b_3s_q25_base"),
        // Populated 3S Vile Robe finished comps -> 55..75d
        mk_body("v3_1", "Vile Robe", 3, 25, 920.0, 55.0, "b_es920"),
        mk_body("v3_2", "Vile Robe", 3, 25, 1000.0, 65.0, "b_es920"),
        mk_body("v3_3", "Vile Robe", 3, 25, 1080.0, 75.0, "b_es1050"),
        // Sparse 2-point 3S Mid-ES stratum with a 100d outlier!
        mk_body("m3_1", "Flowing Raiment", 3, 20, 937.0, 7.0, "b_es920"),
        mk_body("m3_2", "Flowing Raiment", 3, 20, 1169.0, 100.0, "b_es1120"),
    ];
    let val = LiveSurfaceValuator::from_listings("Body Armour (INT)", listings);

    let st_normal = CraftState::empty().with_rarity(poe2_craft_solver::state::RARITY_NORMAL);
    let meta_vile_3s_q26 = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 171,
        ilvl: 82,
        sockets: 3,
        actual_sockets: 3,
        quality: 26,
        actual_quality: 26,
        ..ItemMeta::default()
    };
    let meta_raiment_2s = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 143,
        ilvl: 82,
        sockets: 2,
        actual_sockets: 2,
        quality: 20,
        actual_quality: 0,
        ..ItemMeta::default()
    };
    let f_vile = val.base_floor_d(&st_normal, &meta_vile_3s_q26);
    let f_raim = val.base_floor_d(&st_normal, &meta_raiment_2s);
    assert!(
        f_vile >= 18.0,
        "3S Q26 Vile Robe must keep live ~20d base floor, got {f_vile:.2}d"
    );
    assert!(
        f_raim <= 0.50,
        "2S Flowing Raiment MUST NOT inherit 3S Vile Robe 20d floor, got {f_raim:.2}d"
    );

    // 3S Flowing Raiment rare must defer to populated 3S Vile Robe × 0.35 (never 51d from [7d, 100d]!)
    let st_t1 = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 78, 120, 0),
        pack_mod(0, FAM_PCT_ES, 1, 78, 108, 0),
        pack_mod(0, FAM_PCT_ES, 1, 78, 42, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 43, 0),
    ]);
    let meta_raiment_3s = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 143,
        ilvl: 82,
        sockets: 3,
        actual_sockets: 3,
        quality: 20,
        actual_quality: 20,
        ..ItemMeta::default()
    };
    let (_, v_vile) = val.eval_state(&st_t1, &meta_vile_3s_q26);
    let (_, v_raim) = val.eval_state(&st_t1, &meta_raiment_3s);
    assert!(
        v_raim <= 30.0 && v_vile >= v_raim * 1.5,
        "3S Flowing Raiment ({v_raim:.2}d) must stay <=30d and >=1.5x below 3S Vile Robe ({v_vile:.2}d)"
    );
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
fn wave4a_is_top_tier_base_is_100pct_data_driven_from_base_items_db() {
    use poe2_craft_solver::{base_items_db, base_tier_ratio_for_meta, is_top_tier_base, is_top_tier_base_name};

    let db = base_items_db();

    // 1. Body Armour (Pure ES): Vile Robe (171) is top-tier (>= 0.92 * 171 = 157.32), Flowing Raiment (153) is NOT.
    assert!(is_top_tier_base_name("Vile Robe"));
    assert!(!is_top_tier_base_name("Flowing Raiment"));
    let meta_vile = ItemMeta { slot_id: SLOT_BODY, base_es: 171, ..ItemMeta::default() };
    let meta_raim = ItemMeta { slot_id: SLOT_BODY, base_es: 153, ..ItemMeta::default() };
    assert!(is_top_tier_base(&meta_vile));
    assert!(!is_top_tier_base(&meta_raim));

    // 2. Focus, Boots, Gloves, Helmet top-tier bases identified purely from base_items_1_0.json
    assert!(is_top_tier_base_name("Tasalian Focus"));
    assert!(is_top_tier_base_name("Sekhema Sandals"));
    assert!(is_top_tier_base_name("Sirenscale Gloves"));
    assert!(is_top_tier_base_name("Ancestral Tiara"));

    // 3. Class-relative percentiles rank mid/upper bases smoothly (no hardcoded thresholds!)
    let r_sacred = db.base_tier_ratio_by_name("Sacred Focus").expect("Sacred Focus");
    let r_leyline = db.base_tier_ratio_by_name("Leyline Focus").expect("Leyline Focus");
    assert!(r_sacred > 0.85 && r_sacred > r_leyline, "Sacred Focus ({r_sacred:.3}) > Leyline ({r_leyline:.3})");

    let r_lux = db.base_tier_ratio_by_name("Luxurious Slippers").expect("Luxurious Slippers");
    let r_bound = db.base_tier_ratio_by_name("Bound Sandals").expect("Bound Sandals");
    assert!(r_lux > 0.85 && r_lux > r_bound, "Luxurious Slippers ({r_lux:.3}) > Bound ({r_bound:.3})");

    let r_opul = db.base_tier_ratio_by_name("Opulent Gloves").expect("Opulent Gloves");
    let r_grim = db.base_tier_ratio_by_name("Grim Gloves").expect("Grim Gloves");
    assert!(r_opul > 0.85 && r_opul > r_grim, "Opulent Gloves ({r_opul:.3}) > Grim ({r_grim:.3})");

    // 4. Meta ratio matches name ratio identically for Focus / Boots / Gloves
    let meta_sek = ItemMeta { slot_id: SLOT_BOOTS, base_es: 83, ..ItemMeta::default() };
    assert!(is_top_tier_base(&meta_sek));
    assert!((base_tier_ratio_for_meta(&meta_sek).unwrap() - 1.0).abs() < 1e-9);
}

#[test]
fn wave4a_empirical_stratum_ratio_tracks_exact_market_ratios_and_signals_none_when_sparse() {
    let mk_scep = |id: &str, m: u8, sp: f64, price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Sceptre {id}"),
        base_type: "Rattling Sceptre".into(),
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
        int_attr: 0.0,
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
        eff_res_score: 40.0,
        fractured: false,
        crafted: false,
        desecrated: false,
        corrupted: false,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.1}d"),
        indexed_utc: String::new(),
        key_stats: format!("+{m} Minion · {sp:.0} Spirit"),
        source_query: "test".into(),
        ..Default::default()
    };

    // Synthetic market where +4 Minion is EXACTLY 3.2x +3 Minion across overlapping Spirit [110..140]
    let val = LiveSurfaceValuator::from_listings(
        "Sceptre",
        vec![
            mk_scep("m4_1", 4, 110.0, 32.0),
            mk_scep("m4_2", 4, 125.0, 48.0),
            mk_scep("m4_3", 4, 140.0, 64.0),
            mk_scep("m3_1", 3, 110.0, 10.0),
            mk_scep("m3_2", 3, 125.0, 15.0),
            mk_scep("m3_3", 3, 140.0, 20.0),
        ],
    );
    let k4 = StratumKey {
        minion_skills: 4,
        base_tier: SCEPTRE_TIER_RATTLING,
        ..Default::default()
    };
    let k3 = StratumKey {
        minion_skills: 3,
        base_tier: SCEPTRE_TIER_RATTLING,
        ..Default::default()
    };
    let ratio_4_over_3 = val
        .empirical_stratum_ratio(k4, k3)
        .expect("populated overlapping strata must yield empirical ratio");
    assert!(
        (ratio_4_over_3 - 3.2).abs() < 0.05,
        "expected empirical +4/+3 ratio ~3.20, got {ratio_4_over_3:.3}"
    );
    let ratio_3_over_4 = val
        .empirical_stratum_ratio(k3, k4)
        .expect("reverse ratio must also exist");
    assert!(
        (ratio_3_over_4 - (1.0 / 3.2)).abs() < 0.02,
        "expected reverse ratio ~0.3125, got {ratio_3_over_4:.4}"
    );

    // Unpopulated +4 stratum (only +3 exists): empirical_stratum_ratio returns None AND
    // eval_state_checked returns None (delegating to GBDT instead of inventing static 2.5x!)
    let val_sparse = LiveSurfaceValuator::from_listings(
        "Sceptre",
        vec![
            mk_scep("m3_1", 3, 110.0, 10.0),
            mk_scep("m3_2", 3, 125.0, 15.0),
            mk_scep("m3_3", 3, 140.0, 20.0),
        ],
    );
    assert!(val_sparse.empirical_stratum_ratio(k4, k3).is_none());
    let st_m4 = CraftState::from_slice(&[pack_mod(0, FAM_MINION, 1, 78, 4, 0)]);
    let meta_scep = ItemMeta {
        slot_id: SLOT_SCEPTRE,
        ilvl: 82,
        sceptre_base_tier: SCEPTRE_TIER_RATTLING,
        ..ItemMeta::default()
    };
    assert!(
        val_sparse.eval_state_checked(&st_m4, &meta_scep).is_none(),
        "unpopulated +4 Minion stratum MUST return None (GBDT fallback), never static 2.5x!"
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
fn wave4b_helmet_hysteria_plus1_minion_never_blends_with_plus2_minion() {
    use poe2_craft_solver::{
        CraftSolverEngine, Poe2Db, SolverPrices, TrainRow, train_bank,
    };

    let mk_helm = |id: &str, sk: u8, es: f64, m: u8, res: f64, price: f64, q: &str| {
        SurfaceListing {
            id: id.into(),
            name: format!("Helm {id}"),
            base_type: "Skycrown Tiara".into(),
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
            ele_res: res,
            chaos_res: 0.0,
            int_attr: 25.0,
            rarity: 15.0,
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
            spirit: 0.0,
            quality: 20,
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
            key_stats: format!("{es:.0} ES · +{m} Minion"),
            source_query: q.into(),
            ..Default::default()
        }
    };

    // Live Helmet surface matching real market: cheap 2S 0-Minion (~2c = 0.07d) + expensive
    // 2S +2 Minion (12..25d), and ZERO +1 Minion listings!
    let val = LiveSurfaceValuator::from_listings(
        "Helmet (INT)",
        vec![
            mk_helm("z1", 2, 240.0, 0, 70.0, 0.05, "h_2s_es220_noskill"),
            mk_helm("z2", 2, 255.0, 0, 80.0, 0.06, "h_2s_es220_noskill"),
            mk_helm("z3", 2, 270.0, 0, 85.0, 0.07, "h_2s_es220_noskill"),
            mk_helm("z4", 2, 290.0, 0, 95.0, 0.10, "h_2s_es220_noskill"),
            mk_helm("m2_1", 2, 311.0, 2, 50.0, 12.0, "h_2s_m2_es300"),
            mk_helm("m2_2", 2, 340.0, 2, 55.0, 15.0, "h_2s_m2_es300"),
            mk_helm("m2_3", 2, 400.0, 2, 60.0, 20.0, "h_2s_m2_es300"),
            mk_helm("m2_4", 2, 460.0, 2, 60.0, 25.0, "h_2s_m2_es300"),
        ],
    );
    let meta_2s = ItemMeta {
        slot_id: SLOT_HELMET,
        base_es: 81,
        ilvl: 82,
        sockets: 2,
        actual_sockets: 2,
        quality: 20,
        actual_quality: 20,
        ..ItemMeta::default()
    };
    let st_m1 = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 3, 45, 31, FLG_FRAC),
        pack_mod(0, FAM_PCT_ES, 1, 70, 40, 0),
        pack_mod(1, FAM_MINION, 1, 41, 1, FLG_CRAFTED),
        pack_mod(1, FAM_GOOD_RARITY, 1, 40, 18, 0),
    ]);
    // 1. Unobserved +1 Minion MUST return None (NO fake 0.75*m0 + 0.25*m2 blend!).
    assert!(
        val.eval_state_checked(&st_m1, &meta_2s).is_none(),
        "unobserved +1 Minion Helmet MUST return None (GBDT fallback), never blend 0.25 * m2!"
    );

    // 2. Unobserved +2 Minion (when only 0-Minion exists) MUST return None (no static 2.20x!).
    let val_zero_only = LiveSurfaceValuator::from_listings(
        "Helmet (INT)",
        vec![
            mk_helm("z1", 2, 240.0, 0, 70.0, 0.05, "h_2s_es220_noskill"),
            mk_helm("z2", 2, 260.0, 0, 80.0, 0.07, "h_2s_es220_noskill"),
            mk_helm("z3", 2, 290.0, 0, 90.0, 0.10, "h_2s_es220_noskill"),
        ],
    );
    let st_m2 = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 78, 78, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
        pack_mod(1, FAM_MINION, 1, 41, 2, 0),
    ]);
    assert!(
        val_zero_only.eval_state_checked(&st_m2, &meta_2s).is_none(),
        "unobserved +2 Minion Helmet MUST return None, never static 2.20x!"
    );

    // 3. Full Expectimax solve on Rapture Horn (with an inflated synthetic GBDT predicting
    //    0.50d for 0-Minion and 2.50d for +1/+2 Minion — reproducing the exact live trap!).
    let mut rows = Vec::new();
    for i in 0..30 {
        let es = 180.0 + (i as f64) * 10.0;
        let mut f0 = vec![0.0; poe2_craft_solver::gbdt::N_BASE_FEATURES];
        f0[0] = es;
        f0[11] = 0.0; // minion_lvl = 0
        f0[24] = 2.0; // sockets
        rows.push(TrainRow {
            slot_id: SLOT_HELMET,
            features: f0.clone(),
            y: 0.45 + (i as f64) * 0.01,
            w: 1.0,
            is_live: true,
        });
        let mut f2 = f0;
        f2[11] = 2.0; // minion_lvl = 2
        rows.push(TrainRow {
            slot_id: SLOT_HELMET,
            features: f2,
            y: 8.0 + (i as f64) * 0.3,
            w: 1.0,
            is_live: true,
        });
    }
    let bank = train_bank(&rows, false).bank;

    let helmet_db_json = r#"{
      "Helmet (INT)": {
        "prefixes": [
          {
            "family": "BaseEnergyShield",
            "tags": ["defences", "energy_shield"],
            "tiers": [
              {"ilvl": 78, "weight": 1000, "str": "+(72-86) to maximum Energy Shield"},
              {"ilvl": 55, "weight": 1000, "str": "+(45-55) to maximum Energy Shield"}
            ]
          },
          {
            "family": "EnergyShieldPercent",
            "tags": ["defences", "energy_shield"],
            "tiers": [
              {"ilvl": 75, "weight": 1000, "str": "(85-100)% increased Energy Shield"},
              {"ilvl": 50, "weight": 1000, "str": "(55-68)% increased Energy Shield"}
            ]
          },
          {
            "family": "MaximumLife",
            "tags": ["life"],
            "tiers": [
              {"ilvl": 54, "weight": 1000, "str": "+(80-99) to maximum Life"}
            ]
          }
        ],
        "suffixes": [
          {
            "family": "MinionGemLevel",
            "tags": ["minion", "gem"],
            "tiers": [
              {"ilvl": 41, "weight": 200, "str": "+2 to Level of all Minion Skills"},
              {"ilvl": 1, "weight": 300, "str": "+1 to Level of all Minion Skills"}
            ]
          },
          {
            "family": "FireResistance",
            "tags": ["elemental", "fire", "resistance"],
            "tiers": [
              {"ilvl": 75, "weight": 1000, "str": "+(41-45)% to Fire Resistance"},
              {"ilvl": 40, "weight": 1000, "str": "+(26-30)% to Fire Resistance"}
            ]
          },
          {
            "family": "Intelligence",
            "tags": ["attribute"],
            "tiers": [
              {"ilvl": 55, "weight": 1000, "str": "+(25-27) to Intelligence"}
            ]
          },
          {
            "family": "ItemRarity",
            "tags": ["drop"],
            "tiers": [
              {"ilvl": 40, "weight": 500, "str": "(15-18)% increased Rarity of Items found"}
            ]
          }
        ],
        "perfect_essence": [
          {
            "gen": "Suffix",
            "ilvl": 65,
            "name": "Essence of Hysteria",
            "family": "MinionGemLevel",
            "is_alloy": false,
            "tags": ["minion", "gem"],
            "str": "+1 to Level of all Minion Skills"
          }
        ]
      }
    }"#;
    let pdb = Poe2Db::load_from_str(helmet_db_json).expect("valid synthetic Helmet (INT) poe2db");
    let mut prices = SolverPrices::test_fixture();
    // Match live Essence of Hysteria (~23c / 27.5cpd = 0.84d)
    prices.cpd = 27.5;
    prices
        .prices_chaos
        .insert("Essence of Hysteria".to_string(), 23.0);
    let mut eng = CraftSolverEngine::from_parts(Some(bank), pdb, prices);

    const RAPTURE_HORN: &str = "\
Item Class: Helmets
Rarity: Rare
Rapture Horn
Skycrown Tiara
--------
Quality: +20% (augmented)
Energy Shield: 224 (augmented)
--------
Requires: Level 65, 87 (augmented) Int
--------
Sockets: S S 
--------
Item Level: 82
--------
36% increased Armour, Evasion and Energy Shield (rune)
--------
{ Fractured Prefix Modifier \"Celestial\" (Tier: 3) — Mana, Energy Shield }
31(27-32)% increased Energy Shield
+24(21-26) to maximum Mana
{ Prefix Modifier \"Robust\" (Tier: 5) — Life }
+91(80-99) to maximum Life
{ Prefix Modifier \"Pope's\" (Tier: 1) — Life, Energy Shield }
40(39-42)% increased Energy Shield
+43(42-49) to maximum Life
{ Suffix Modifier \"of the Sage\" (Tier: 4) — Attribute }
+27(25-27) to Intelligence
{ Desecrated Suffix Modifier \"of the Furnace\" (Tier: 4) — Elemental, Fire, Resistance }
+29(26-30)% to Fire Resistance
{ Suffix Modifier \"of Archaeology\" (Tier: 1) }
18(15-18)% increased Rarity of Items found
--------
Fractured Item";

    let rep = eng
        .solve_item_with_valuator(RAPTURE_HORN, 3, &val)
        .expect("solve Rapture Horn");
    let top = rep.ranked_lines.first().expect("ranked_lines non-empty");
    assert_eq!(
        top.kind, "STOP",
        "Rapture Horn #1 MUST be STOP / Vendor for Gold (NEVER Essence of Hysteria!), got {} ({}, gain={:+.2}d)",
        top.kind, top.short_name, top.gain_d
    );
    if let Some(hyst) = rep
        .ranked_lines
        .iter()
        .find(|m| m.short_name.contains("Hysteria") || m.action.contains("Hysteria"))
    {
        assert!(
            hyst.gain_d < -0.10,
            "Essence of Hysteria on Rapture Horn MUST be cleanly negative EV, got gain={:+.2}d",
            hyst.gain_d
        );
    }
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
fn low_es_left_tail_body_armour_returns_none_instead_of_extrapolating_endgame_stratum() {
    let mk_body = |id: &str, base: &str, socks: u8, es: f64, price: f64, q: u8, src: &str| {
        let mut l = make_listing(id, es, 0, false, 30.0, price);
        l.base_type = base.into();
        l.sockets = socks;
        l.quality = q;
        l.source_query = src.into();
        l
    };
    let listings = vec![
        mk_body("b1", "Enlightened Robe", 3, 940.0, 22.0, 20, "b_es920"),
        mk_body("b2", "Enlightened Robe", 3, 980.0, 34.0, 20, "b_es920"),
        mk_body("b3", "Enlightened Robe", 3, 1020.0, 48.0, 20, "b_es920"),
        mk_body("b4", "Enlightened Robe", 3, 1060.0, 62.0, 20, "b_es1050"),
        mk_body("v1", "Vile Robe", 3, 210.0, 12.0, 26, "b_3s_q25_base"),
        mk_body("v2", "Vile Robe", 3, 215.0, 13.0, 26, "b_3s_q25_base"),
        mk_body("v3", "Vile Robe", 3, 220.0, 14.0, 26, "b_3s_q25_base"),
    ];
    let val = LiveSurfaceValuator::from_listings("Body Armour (INT)", listings);

    // Bricked 450 ES 3S Enlightened Robe (< 0.72 * 940 = 676.8) MUST return None
    let enl_es = lookup_base("Enlightened Robe")
        .map(|b| b.es.round() as i32)
        .unwrap_or(140);
    let meta_enlightened = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: enl_es,
        ilvl: 81,
        sockets: 3,
        actual_sockets: 3,
        quality: 20,
        actual_quality: 20,
        ..ItemMeta::default()
    };
    let st_bricked = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 4, 50, 45, 0),
        pack_mod(1, FAM_GOOD_RES, 4, 40, 22, 0),
    ]);
    assert!(
        val.eval_state_checked(&st_bricked, &meta_enlightened).is_none(),
        "bricked 450 ES 3S Enlightened Robe must return None instead of extrapolating 940+ ES stratum"
    );

    // Near-anchor ES (>= 0.72 * 940 = 676.8) still evaluates smoothly via near-anchor decay
    let st_mid = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 78, 125, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 115, 0),
    ]);
    assert!(
        projected_es(&st_mid, &meta_enlightened, false) as f64 >= 680.0,
        "test fixture st_mid should project >= 680 ES"
    );
    assert!(
        val.eval_state_checked(&st_mid, &meta_enlightened).is_some(),
        "in-band near-anchor 3S Enlightened Robe must still evaluate on surface"
    );

    // Clean 3S Q25+ Vile Robe base retains live clean_base_floor_div even with 0 ES mods
    let meta_vile_clean = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 196,
        ilvl: 82,
        sockets: 3,
        actual_sockets: 3,
        quality: 26,
        actual_quality: 26,
        ..ItemMeta::default()
    };
    let v_clean = val
        .eval_state_checked(&CraftState::empty(), &meta_vile_clean)
        .expect("clean 3S Q26 Vile Robe must retain base floor");
    assert!(
        v_clean.1 >= val.clean_base_floor_div() - 0.01,
        "clean 3S Q26 Vile Robe ({}) must retain clean_base_floor_div ({})",
        v_clean.1,
        val.clean_base_floor_div()
    );
}

#[test]
fn body_armour_3s_mid_tier_queries_and_bugs_2_4_5_6_regressions() {
    use poe2_craft_solver::solver::SolverPrices;
    use poe2_craft_solver::{CraftSolverEngine, Poe2Db};

    // 1. Bug #6: body_armour_int_query_specs MUST include explicit 3S mid-tier finished queries
    //    (`b_3s_es800` and `b_3s_spirit45_es650`) with rarity=rare, sockets>=3, corrupted=false.
    let specs = body_armour_int_query_specs();
    let q_es800 = specs
        .iter()
        .find(|s| s.tag == "b_3s_es800")
        .expect("Body Armour (INT) specs must include b_3s_es800");
    assert_eq!(
        q_es800.body["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
        "rare"
    );
    assert_eq!(
        q_es800.body["query"]["filters"]["equipment_filters"]["filters"]["rune_sockets"]["min"],
        3
    );
    assert_eq!(
        q_es800.body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
        800
    );
    assert_eq!(
        q_es800.body["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
        "false"
    );

    let q_sp650 = specs
        .iter()
        .find(|s| s.tag == "b_3s_spirit45_es650")
        .expect("Body Armour (INT) specs must include b_3s_spirit45_es650");
    assert_eq!(
        q_sp650.body["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
        "rare"
    );
    assert_eq!(
        q_sp650.body["query"]["filters"]["equipment_filters"]["filters"]["rune_sockets"]["min"],
        3
    );
    assert_eq!(
        q_sp650.body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
        650
    );
    assert_eq!(
        q_sp650.body["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
        "false"
    );

    // Build realistic offline 3S Vile Robe Live Surface reflecting live Trade2 tiers:
    // - Clean unfractured 3S Q25+ Vile Robe base floor: 18d
    // - Mid-tier 3S 800-860 ES (0 Spirit): 3-8d (fractured/finished)
    // - Mid-tier 3S 650-780 ES + 45+ Spirit: 10-20d
    // - Endgame 3S 860+ ES + 45+ Spirit: 90-165d
    // - Endgame 3S 1050+ ES (0 Spirit): 55-75d
    let mk_body = |id: &str, es: f64, sp: f64, res: f64, price: f64, q: u8, frac: bool, src: &str| {
        let mut l = make_listing(id, es, 0, false, res, price);
        l.base_type = "Vile Robe".into();
        l.sockets = 3;
        l.quality = q;
        l.spirit = sp;
        l.fractured = frac;
        l.source_query = src.into();
        l
    };
    let listings = vec![
        mk_body("base1", 210.0, 0.0, 0.0, 18.0, 25, false, "b_3s_q25_base"),
        mk_body("base2", 215.0, 0.0, 0.0, 18.0, 26, false, "b_3s_q25_base"),
        mk_body("base3", 220.0, 0.0, 0.0, 19.0, 26, false, "b_3s_q25_base"),
        mk_body("base4", 225.0, 0.0, 0.0, 20.0, 27, false, "b_3s_q25_base"),
        mk_body("m0_1", 810.0, 0.0, 40.0, 3.0, 20, true, "b_3s_es800"),
        mk_body("m0_2", 830.0, 0.0, 45.0, 4.5, 22, true, "b_3s_es800"),
        mk_body("m0_3", 845.0, 0.0, 50.0, 6.0, 25, true, "b_3s_es800"),
        mk_body("m0_4", 865.0, 0.0, 55.0, 8.0, 25, true, "b_3s_es800"),
        mk_body("e0_1", 1050.0, 0.0, 60.0, 55.0, 25, true, "b_es1050"),
        mk_body("e0_2", 1065.0, 0.0, 65.0, 62.0, 25, true, "b_es1050"),
        mk_body("e0_3", 1080.0, 0.0, 70.0, 72.0, 26, true, "b_es1050"),
        mk_body("sp1_1", 670.0, 46.0, 45.0, 10.0, 22, true, "b_3s_spirit45_es650"),
        mk_body("sp1_2", 710.0, 48.0, 50.0, 14.0, 24, true, "b_3s_spirit45_es650"),
        mk_body("sp1_3", 745.0, 46.0, 55.0, 16.0, 25, true, "b_3s_spirit45_es650"),
        mk_body("sp1_4", 780.0, 50.0, 60.0, 22.0, 25, true, "b_3s_spirit45_es650"),
        mk_body("sp1_5", 870.0, 50.0, 65.0, 95.0, 25, true, "b_spirit45_es860"),
        mk_body("sp1_6", 880.0, 52.0, 70.0, 110.0, 25, true, "b_spirit45_es860"),
        mk_body("sp2_1", 730.0, 58.0, 50.0, 24.0, 25, true, "b_3s_spirit45_es650"),
        mk_body("sp2_2", 865.0, 60.0, 60.0, 150.0, 25, true, "b_spirit45_es860"),
        mk_body("sp2_3", 885.0, 59.0, 65.0, 160.0, 25, true, "b_spirit45_es860"),
        mk_body("sp2_4", 900.0, 60.0, 70.0, 170.0, 26, true, "b_spirit45_es860"),
    ];
    let val = LiveSurfaceValuator::from_listings("Body Armour (INT)", listings);

    // Verify Bug #6 realistic mid-tier pricing on 3S fractured robes
    let meta_3s_frac = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 171,
        ilvl: 80,
        sockets: 3,
        actual_sockets: 3,
        quality: 25,
        actual_quality: 25,
        actual_rune_es_inc: 54,
        fractured_item: true,
        ..ItemMeta::default()
    };
    let st_835 = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 79, 93, 0),
        pack_mod(0, FAM_PCT_ES, 2, 65, 99, FLG_DESEC),
        pack_mod(1, FAM_GOOD_RES, 3, 60, 31, FLG_FRAC),
    ]);
    let (_, v_835) = val.eval_state(&st_835, &meta_3s_frac);
    assert!(
        v_835 <= 12.0,
        "3S fractured 835 ES robe must anchor on mid-tier b_3s_es800 comps (<=12d), got {v_835:.2}d"
    );
    let st_743_sp46 = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 2, 70, 82, FLG_FRAC),
        pack_mod(0, FAM_PCT_ES, 3, 55, 82, 0),
        pack_mod(0, FAM_GOOD_SPIRIT, 5, 45, 46, 0),
        pack_mod(1, FAM_GOOD_RES, 2, 71, 40, 0),
    ]);
    let (_, v_743_sp) = val.eval_state(&st_743_sp46, &meta_3s_frac);
    assert!(
        v_743_sp <= 24.0,
        "3S fractured ~743 ES +46 Spirit robe must anchor on mid-tier b_3s_spirit45_es650 (<=24d), got {v_743_sp:.2}d"
    );

    let synth_db = Poe2Db::load_from_str(
        r#"{
          "_meta": {"version": "body-regressions"},
          "Body Armour (INT)": {
            "prefix": [
              {"family": "IncreasedLife", "tiers": [
                {"ilvl": 80, "weight": 2000, "weight_known": true, "str": "+(225—250) to maximum Life", "name": "Vigorous"},
                {"ilvl": 54, "weight": 4000, "weight_known": true, "str": "+(100—119) to maximum Life", "name": "Stalwart"}
              ]},
              {"family": "BaseLocalDefences", "tiers": [
                {"ilvl": 79, "weight": 1000, "weight_known": true, "str": "+(91—96) to maximum Energy Shield", "name": "Unfaltering"},
                {"ilvl": 54, "weight": 2000, "weight_known": true, "str": "+(61—73) to maximum Energy Shield", "name": "Dazzling"},
                {"ilvl": 25, "weight": 2000, "weight_known": true, "str": "+(48—60) to maximum Energy Shield", "name": "Glowing"}
              ]},
              {"family": "DefencesPercent", "tiers": [
                {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(101—110)% increased Energy Shield", "name": "Unassailable"},
                {"ilvl": 54, "weight": 2000, "weight_known": true, "str": "(68—79)% increased Energy Shield", "name": "Resolute"}
              ]},
              {"family": "BaseLocalDefencesAndLife", "tiers": [
                {"ilvl": 78, "weight": 1000, "weight_known": true, "str": "(39—42)% increased Energy Shield+(42—49) to maximum Life", "name": "Seraphim's"},
                {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "(33—38)% increased Energy Shield+(33—41) to maximum Life", "name": "Cherub's"},
                {"ilvl": 40, "weight": 2000, "weight_known": true, "str": "(21—26)% increased Energy Shield+(20—25) to maximum Life", "name": "Acolyte's"}
              ]},
              {"family": "BaseSpirit", "tiers": [
                {"ilvl": 78, "weight": 500, "weight_known": true, "str": "+(57—61) to Spirit", "name": "Empress'"},
                {"ilvl": 54, "weight": 1000, "weight_known": true, "str": "+(51—53) to Spirit", "name": "Countess'"},
                {"ilvl": 35, "weight": 1000, "weight_known": true, "str": "+(43—46) to Spirit", "name": "Noble's"}
              ]},
              {"family": "Thorns", "tiers": [
                {"ilvl": 35, "weight": 4000, "weight_known": true, "str": "20 to 30 Physical Thorns damage", "name": "Spiny"}
              ]}
            ],
            "suffix": [
              {"family": "FireResistance", "tiers": [{"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of the Furnace"}]},
              {"family": "ColdResistance", "tiers": [{"ilvl": 22, "weight": 2000, "weight_known": true, "str": "+(21—25)% to Cold Resistance", "name": "of the Yeti"}]},
              {"family": "Intelligence", "tiers": [{"ilvl": 40, "weight": 2000, "weight_known": true, "str": "+(21—24) to Intelligence", "name": "of the Philosopher"}]},
              {"family": "StunThreshold", "tiers": [{"ilvl": 15, "weight": 4000, "weight_known": true, "str": "+(30—49) to Stun Threshold", "name": "of the Oyster"}]},
              {"family": "AttributeRequirements", "tiers": [{"ilvl": 20, "weight": 4000, "weight_known": true, "str": "30% reduced Attribute Requirements", "name": "of Ease"}]}
            ],
            "desecrated_prefix": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecLife", "str": "+(30—40) to maximum Life", "lord": ""}
            ],
            "perfect_essence": [
              {"gen": "prefix", "ilvl": 72, "name": "Perfect Essence of Ruin", "family": "PhysicalDamageTakenAsChaos", "str": "(10—15)% of Physical Damage from Hits taken as Chaos Damage"}
            ]
          }
        }"#,
    )
    .expect("parse body regression db");

    let prices = SolverPrices::from_iter(
        28.0,
        300.0,
        [
            ("Chaos Orb", 1.0),
            ("Orb of Annulment", 10.0),
            ("Incurable Hide", 11.0),
            ("Undying Hide", 160.0),
            ("Preserved Rib", 12.0),
            ("Ancient Rib", 70.0),
            ("Omen of Sinistral Necromancy", 1.0),
            ("Omen of Dextral Necromancy", 1.0),
            ("Omen of Abyssal Echoes", 48.0),
            ("Omen of Light", 320.0),
            ("Perfect Essence of Ruin", 1.0),
            ("Greater Exalted Orb", 1.0),
            ("Armourer's Scrap", 0.2),
            ("Greater Iron Rune", 1.0),
        ],
    );
    let mut engine = CraftSolverEngine::from_parts(None, synth_db, prices);

    // 2. Bug #2: Unfractured 3S Q25% Vile Robe with bricked [Desec] mod retains clean base floor
    //    minus tiny Chaos scrub cost, and Chaos Orb strictly beats Incurable Hide (NEVER fracturing!).
    let desec_vile = "\
Item Class: Body Armours
Rarity: Rare
Test Desec Robe
Vile Robe
--------
Quality: +25% (augmented)
Energy Shield: 400 (augmented)
--------
Sockets: S S S
--------
Item Level: 80
--------
{ Prefix Modifier \"Seraphim's\" (Tier: 1) }
41(39-42)% increased Energy Shield
+49(42-49) to maximum Life
{ Prefix Modifier \"Countess'\" (Tier: 3) }
+51(51-53) to Spirit
{ Desecrated Prefix Modifier \"Glowing\" (Tier: 5) }
+56(48-60) to maximum Energy Shield (desecrated)
{ Suffix Modifier \"of the Oyster\" (Tier: 1) }
+266(254-304) to Stun Threshold
{ Suffix Modifier \"of Ease\" (Tier: 2) }
30% reduced Attribute Requirements
{ Suffix Modifier \"of the Yeti\" (Tier: 5) }
+25(21-25)% to Cold Resistance";

    let rep_b2 = engine
        .solve_item_with_valuator(desec_vile, 3, &val)
        .expect("solve bug 2 desec vile");
    assert!(
        rep_b2.current_value_d >= 17.5,
        "Unfractured [Desec] 3S Q25% Vile Robe Sell must stay near clean base floor (>=17.5d), got {:.2}d",
        rep_b2.current_value_d
    );
    let chaos_b2 = rep_b2
        .ranked_lines
        .iter()
        .find(|m| m.kind == "CHAOS_1C")
        .expect("Chaos Orb (1c) must be offered on unfractured bricked [Desec] Vile Robe");
    let hide_b2 = rep_b2
        .ranked_lines
        .iter()
        .find(|m| m.kind == "HIDE_35")
        .expect("HIDE_35 present");
    assert!(
        chaos_b2.ev_d > hide_b2.ev_d,
        "Chaos Orb ({:.2}d) must strictly beat Incurable Hide ({:.2}d) on unfractured bricked [Desec] base",
        chaos_b2.ev_d,
        hide_b2.ev_d
    );
    assert_ne!(
        rep_b2.ranked_lines[0].kind, "HIDE_35",
        "Solver must NEVER recommend fracturing a bricked unfractured [Desec] base with Incurable Hide"
    );

    // 3. Bug #4: Unfractured 3S Vile Robe with Veiled Desecrated Prefix -> FREE Unveil (No Echo)
    //    MUST strictly beat Sell As-Is (NEVER recommend selling an unrevealed veiled item!).
    let veiled_vile = "\
Item Class: Body Armours
Rarity: Rare
Test Veiled Robe
Vile Robe
--------
Quality: +25% (augmented)
Energy Shield: 331 (augmented)
--------
Sockets: S S S
--------
Item Level: 80
--------
{ Prefix Modifier \"Glowing\" (Tier: 9) }
+28(25-30) to maximum Energy Shield
{ Prefix Modifier \"Cherub's\" (Tier: 2) }
33(33-38)% increased Energy Shield
+33(33-41) to maximum Life
{ Desecrated Prefix Modifier }
Desecrated Prefix
{ Suffix Modifier \"of Ease\" (Tier: 1) }
35% reduced Attribute Requirements
{ Suffix Modifier \"of the Oyster\" (Tier: 4) }
+40(30-49) to Stun Threshold
{ Suffix Modifier \"of the Philosopher\" (Tier: 5) }
+19(17-20) to Intelligence";

    let rep_b4 = engine
        .solve_item_with_valuator(veiled_vile, 3, &val)
        .expect("solve bug 4 veiled vile");
    assert_eq!(
        rep_b4.ranked_lines[0].kind, "UNVEIL_NO_ECHO",
        "Free Unveil (No Echo) MUST be #1 on Veiled unfractured Vile Robe, got: {} ({:.2}d)",
        rep_b4.ranked_lines[0].kind,
        rep_b4.ranked_lines[0].ev_d
    );

    // 4. Bug #5: Unfractured low-ES 3S Q25% Vile Robe (T7 Life + T5 Spirit + T4 Hybrid + lone T2 Fire Res):
    //    (a) Sell >= 17.5d (clean base floor, NOT 3.82d!),
    //    (b) 2x Incurable Hide EV is realistic (<= 22d, NOT 37.86d!),
    //    (c) #1 is Chaos Orb (CHAOS_1C), NOT HIDE_2X_P!
    let low_es_vile = "\
Item Class: Body Armours
Rarity: Rare
Test LowES Robe
Vile Robe
--------
Quality: +25% (augmented)
Energy Shield: 267 (augmented)
--------
Sockets: S S S
--------
Item Level: 80
--------
{ Prefix Modifier \"Stalwart\" (Tier: 7) }
+114(100-119) to maximum Life
{ Prefix Modifier \"Noble's\" (Tier: 5) }
+46(43-46) to Spirit
{ Prefix Modifier \"Acolyte's\" (Tier: 4) }
25(21-26)% increased Energy Shield
+22(20-25) to maximum Life
{ Suffix Modifier \"of the Oyster\" (Tier: 8) }
+39(30-49) to Stun Threshold
{ Suffix Modifier \"of the Philosopher\" (Tier: 4) }
+23(21-24) to Intelligence
{ Suffix Modifier \"of the Furnace\" (Tier: 2) }
+40(36-40)% to Fire Resistance";

    let rep_b5 = engine
        .solve_item_with_valuator(low_es_vile, 3, &val)
        .expect("solve bug 5 low-ES vile");
    assert!(
        rep_b5.current_value_d >= 17.5,
        "Clean unfractured 3S Q25% Vile Robe Sell must stay at base floor (>=17.5d), got {:.2}d",
        rep_b5.current_value_d
    );
    if let Some(h2) = rep_b5.ranked_lines.iter().find(|m| m.kind == "HIDE_2X_P") {
        assert!(
            h2.ev_d <= 22.0,
            "2x Hide EV on bricked 3S Vile Robe must be realistic (<=22d, not 37.86d!), got {:.2}d",
            h2.ev_d
        );
    }
    assert_eq!(
        rep_b5.ranked_lines[0].kind, "CHAOS_1C",
        "Chaos Orb (1c) MUST be #1 on bricked unfractured 3S Q25% Vile Robe, got: {} ({:.2}d)",
        rep_b5.ranked_lines[0].kind,
        rep_b5.ranked_lines[0].ev_d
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
fn gloves_1s_never_borrows_2s_horror_and_high_es_1s_never_collapses_to_zero() {
    // 1. gloves_int_query_specs MUST include g1_nohorror_es220 for high-ES 1S gloves
    let specs = gloves_int_query_specs();
    assert!(
        specs.iter().any(|s| s.tag == "g1_nohorror_es220"),
        "gloves_int_query_specs must include g1_nohorror_es220 for finished 1S gloves"
    );

    let mk_g = |id: &str, socks: u8, horror: bool, es: f64, res: f64, price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Gloves {id}"),
        base_type: "Sirenscale Gloves".into(),
        ilvl: 81,
        sockets: socks,
        ms: 0,
        has_horror: horror,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: es,
        proj_es: es,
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
        quality: 20,
        eff_res_score: res,
        fractured: false,
        crafted: horror,
        desecrated: false,
        corrupted: false,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.2}d"),
        indexed_utc: String::new(),
        key_stats: format!("{socks}S {es:.0} ES"),
        source_query: "test".into(),
        ..Default::default()
    };

    // Reproduce the exact stale Gale Grip surface:
    // - 2S Horror at 240-260 ES = 25d-32d
    // - 2S non-Horror at 220-260 ES = 6d-9d
    // - 1S non-Horror truncated at 165-205 ES = 0.03d-0.06d junk (zero 220+ ES 1S comps!)
    let val_trunc = LiveSurfaceValuator::from_listings(
        "Gloves (INT)",
        vec![
            mk_g("h1", 2, true, 235.0, 60.0, 24.0),
            mk_g("h2", 2, true, 245.0, 65.0, 27.0),
            mk_g("h3", 2, true, 255.0, 70.0, 30.0),
            mk_g("h4", 2, true, 265.0, 75.0, 34.0),
            mk_g("n2_1", 2, false, 220.0, 60.0, 5.5),
            mk_g("n2_2", 2, false, 235.0, 75.0, 6.5),
            mk_g("n2_3", 2, false, 245.0, 85.0, 7.5),
            mk_g("n2_4", 2, false, 260.0, 95.0, 9.0),
            mk_g("n1_1", 1, false, 165.0, 10.0, 0.03),
            mk_g("n1_2", 1, false, 180.0, 20.0, 0.03),
            mk_g("n1_3", 1, false, 195.0, 30.0, 0.04),
            mk_g("n1_4", 1, false, 205.0, 40.0, 0.06),
        ],
    );

    // Gale Grip: i81 1S Sirenscale Gloves, 237 ES proj, T2 86% ES + T2 +43 Flat | T1 Int + T2 Cold + T1 AtkSpd
    let meta_1s = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_es: 57,
        ilvl: 81,
        sockets: 1,
        actual_sockets: 1,
        quality: 20,
        actual_quality: 20,
        ..ItemMeta::default()
    };
    let st_gale = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 2, 75, 86, 0),
        pack_mod(0, FAM_FLAT_ES, 2, 75, 43, 0),
        pack_mod(1, FAM_GOOD_INT, 1, 80, 32, FLG_FRAC),
        pack_mod(1, FAM_GOOD_RES, 2, 75, 39, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 75, 14, 0),
    ]);
    let st_gale_horror = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 2, 75, 86, 0),
        pack_mod(0, FAM_FLAT_ES, 2, 75, 43, 0),
        pack_mod(1, FAM_GOOD_INT, 1, 80, 32, FLG_FRAC),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        pack_mod(1, FAM_ATK_SPEED, 1, 75, 14, 0),
    ]);

    let (_, fair_1s) = val_trunc
        .eval_state_checked(&st_gale, &meta_1s)
        .expect("high-ES 1S glove covered by 2S non-Horror scales cleanly via one_socket_ratio");
    let (_, fair_1s_horror) = val_trunc
        .eval_state_checked(&st_gale_horror, &meta_1s)
        .expect("1S Horror evaluates off 1S/2S non-Horror, never 2S Horror");

    assert!(
        fair_1s >= 1.5,
        "237 ES T1 Int + T1 AtkSpd + T2 Res 1S Gloves must NOT collapse to 0.00d, got {fair_1s:.2}d"
    );
    assert!(
        fair_1s_horror <= fair_1s * 1.30 && fair_1s_horror < 6.0,
        "1S Horror ({fair_1s_horror:.2}d) must NEVER borrow 25d+ 2S Horror comps (1S non-Horror = {fair_1s:.2}d)!"
    );

    // Matching comps on 1S Horror must NEVER show 2S Horror comps!
    let comps_1s_h = val_trunc.matching_comps(&st_gale_horror, &meta_1s, 4);
    assert!(
        comps_1s_h.iter().all(|c| !(c.sockets >= 2 && c.has_horror)),
        "1S Horror matching_comps must NEVER return 2S Horror comps: {comps_1s_h:?}"
    );

    // When 2S non-Horror is also absent (only 1S truncated junk + 2S Horror), 237 ES 1S MUST return None (GBDT fallback)!
    let val_only_2s_h = LiveSurfaceValuator::from_listings(
        "Gloves (INT)",
        vec![
            mk_g("h1", 2, true, 235.0, 60.0, 24.0),
            mk_g("h2", 2, true, 245.0, 65.0, 27.0),
            mk_g("h3", 2, true, 255.0, 70.0, 30.0),
            mk_g("h4", 2, true, 265.0, 75.0, 34.0),
            mk_g("n1_1", 1, false, 165.0, 10.0, 0.03),
            mk_g("n1_2", 1, false, 180.0, 20.0, 0.03),
            mk_g("n1_3", 1, false, 195.0, 30.0, 0.04),
            mk_g("n1_4", 1, false, 205.0, 40.0, 0.06),
        ],
    );
    assert!(
        val_only_2s_h.eval_state_checked(&st_gale, &meta_1s).is_none(),
        "237 ES 1S glove above truncated 205 ES 1S stratum with no 2S non-Horror MUST return None (GBDT fallback)"
    );
    assert!(
        val_only_2s_h.eval_state_checked(&st_gale_horror, &meta_1s).is_none(),
        "1S Horror glove with no 2S non-Horror MUST return None (never borrow 25d+ 2S Horror!)"
    );
}

#[test]
fn dread_caress_greater_exalt_suffix_prep_dominates_dextral_crystallisation_horror() {
    // Dread Caress: i82 2S Vaal Gloves, P2/3 (T1 94% ES, T4 +91 Life, P3 OPEN) |
    // S2/3 ([F,T2] +28 Int, T1 18% Rarity, S3 OPEN).
    // `Omen of Dextral Exaltation + Greater Exalt` fills S3 -> `0-Omen Essence of Horror` ->
    // `0-Omen Preserved Rib -> Unveil` into P3: saves BOTH Dextral Crystallisation AND Sinistral
    // Necromancy (~0.60d saved) AND preserves T1 18% Rarity 50% of the time (strictly dominating
    // `Dextral Crystallisation + Essence of Horror`!).
    let mk_g = |id: &str, socks: u8, horror: bool, es: f64, res: f64, price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Gloves {id}"),
        base_type: "Vaal Gloves".into(),
        ilvl: 82,
        sockets: socks,
        ms: 0,
        has_horror: horror,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: es,
        proj_es: es,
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
        quality: 20,
        eff_res_score: res,
        fractured: false,
        crafted: horror,
        desecrated: false,
        corrupted: false,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.2}d"),
        indexed_utc: String::new(),
        key_stats: format!("{socks}S {es:.0} ES"),
        source_query: "test".into(),
        ..Default::default()
    };
    let val = LiveSurfaceValuator::from_listings(
        "Gloves (INT)",
        vec![
            // 2S Horror Gloves across 160..300 ES (rising sharply with ES + suffix score)
            mk_g("h1", 2, true, 165.0, 20.0, 6.0),
            mk_g("h2", 2, true, 175.0, 65.0, 9.0),
            mk_g("h3", 2, true, 210.0, 25.0, 12.0),
            mk_g("h4", 2, true, 225.0, 65.0, 16.0),
            mk_g("h5", 2, true, 255.0, 30.0, 20.0),
            mk_g("h6", 2, true, 265.0, 75.0, 26.0),
            mk_g("h7", 2, true, 290.0, 75.0, 32.0),
            // 2S non-Horror Gloves
            mk_g("n1", 2, false, 165.0, 45.0, 3.0),
            mk_g("n2", 2, false, 195.0, 60.0, 4.5),
            mk_g("n3", 2, false, 230.0, 65.0, 7.0),
            mk_g("n4", 2, false, 265.0, 75.0, 10.0),
        ],
    );

    let poe2db = poe2_craft_solver::Poe2Db::load_from_str(
        r#"{
          "_meta": {"version": "dread-caress-regression"},
          "Gloves (INT)": {
            "prefix": [
              {"family": "DefencesPercent", "tiers": [
                {"ilvl": 75, "weight": 1000, "weight_known": true, "str": "(92—100)% increased Energy Shield", "name": "Seraphim's"},
                {"ilvl": 54, "weight": 2000, "weight_known": true, "str": "(68—79)% increased Energy Shield", "name": "Resolute"}
              ]},
              {"family": "BaseLocalDefences", "tiers": [
                {"ilvl": 79, "weight": 1000, "weight_known": true, "str": "+(45—51) to maximum Energy Shield", "name": "Unfaltering"},
                {"ilvl": 54, "weight": 2000, "weight_known": true, "str": "+(31—39) to maximum Energy Shield", "name": "Dazzling"}
              ]},
              {"family": "IncreasedLife", "tiers": [
                {"ilvl": 54, "weight": 2000, "weight_known": true, "str": "+(80—99) to maximum Life", "name": "Vigorous"}
              ]},
              {"family": "IncreasedMana", "tiers": [
                {"ilvl": 35, "weight": 3000, "weight_known": true, "str": "+(60—79) to maximum Mana", "name": "Cobalt"}
              ]}
            ],
            "suffix": [
              {"family": "Intelligence", "tiers": [
                {"ilvl": 70, "weight": 1000, "weight_known": true, "str": "+(27—30) to Intelligence", "name": "of the Genius"}
              ]},
              {"family": "ItemFoundRarity", "tiers": [
                {"ilvl": 40, "weight": 1000, "weight_known": true, "str": "(15—18)% increased Rarity of Items found", "name": "of Excavation"}
              ]},
              {"family": "FireResistance", "tiers": [
                {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Fire Resistance", "name": "of the Furnace"}
              ]},
              {"family": "ColdResistance", "tiers": [
                {"ilvl": 60, "weight": 1000, "weight_known": true, "str": "+(36—40)% to Cold Resistance", "name": "of the Yeti"}
              ]},
              {"family": "StunThreshold", "tiers": [
                {"ilvl": 35, "weight": 4000, "weight_known": true, "str": "+(30—49) to Stun Threshold", "name": "of the Oyster"}
              ]},
              {"family": "LifeRegen", "tiers": [
                {"ilvl": 35, "weight": 4000, "weight_known": true, "str": "Regenerate (8—12) Life per second", "name": "of the Hydra"}
              ]}
            ],
            "desecrated_prefix": [
              {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecFlatES", "str": "+(42—48) to maximum Energy Shield", "lord": ""},
              {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecHybES", "str": "(38—44)% increased Energy Shield+(20—24) to maximum Life", "lord": ""},
              {"ilvl": 65, "weight": 1000, "weight_known": true, "family": "DesecMana", "str": "+(50—65) to maximum Mana", "lord": ""}
            ],
            "perfect_essence": [
              {"gen": "suffix", "ilvl": 1, "name": "Essence of Horror", "family": "SocketedAugmentEffect", "str": "60% increased effect of Socketed Augments"}
            ]
          }
        }"#,
    )
    .expect("parse dread caress db");
    let pr = poe2_craft_solver::SolverPrices {
        cpd: 27.5,
        ex_per_div: 300.0,
        ..Default::default()
    }
    .with_price("Essence of Horror", 17.3)
        .with_price("Omen of Dextral Crystallisation", 5.2)
        .with_price("Omen of Sinistral Necromancy", 11.3)
        .with_price("Omen of Dextral Exaltation", 1.2)
        .with_price("Greater Exalted Orb", 0.3)
        .with_price("Preserved Rib", 0.7)
        .with_price("Omen of Abyssal Echoes", 14.0);
    let mut engine = poe2_craft_solver::CraftSolverEngine::from_parts(None, poe2db, pr);

    let dread_caress = "\
Item Class: Gloves
Rarity: Rare
Dread Caress
Vaal Gloves
--------
Quality: +20% (augmented)
Energy Shield: 120 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Seraphim's\" (Tier: 1) }
94(92-100)% increased Energy Shield
{ Prefix Modifier \"Vigorous\" (Tier: 4) }
+91(80-99) to maximum Life
{ Suffix Modifier \"of the Genius\" (Tier: 2) }
+28(27-30) to Intelligence (fractured)
{ Suffix Modifier \"of Excavation\" (Tier: 1) }
18(15-18)% increased Rarity of Items found
--------
Fractured Item";

    let rep = engine
        .solve_item_with_valuator(dread_caress, 3, &val)
        .expect("solve Dread Caress");

    let exalt_s = rep
        .ranked_lines
        .iter()
        .find(|m| m.kind == "EXALT_S" && m.action.contains("Greater Exalt"))
        .expect("Greater Exalt [+SUFFIX] must be ranked on Dread Caress");
    let horror = rep
        .ranked_lines
        .iter()
        .find(|m| m.kind == "ESSENCE_RARE" && m.action.contains("Horror"))
        .expect("Dextral Crystallisation + Horror must be ranked on Dread Caress");

    assert!(
        exalt_s.ev_d > horror.ev_d + 0.30,
        "Greater Exalt [+SUFFIX] ({:.2}d) MUST strictly dominate Dextral Crystallisation + Horror ({:.2}d) on Dread Caress (saves ~0.60d omens + 50% keeps T1 Rarity!)",
        exalt_s.ev_d,
        horror.ev_d
    );
    assert_eq!(
        rep.ranked_lines[0].kind, "EXALT_S",
        "#1 move on Dread Caress MUST be Greater Exalt [+SUFFIX], got: {} ({:.2}d)",
        rep.ranked_lines[0].action,
        rep.ranked_lines[0].ev_d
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
fn gloves_hybrid_surfaces_supported_and_generate_exact_equipment_filters() {
    assert_eq!(SUPPORTED_SURFACE_SLOTS.len(), 19);
    for alias in [
        "Gloves (STR/INT)",
        "gloves_str_int",
        "Gloves (DEX/INT)",
        "gloves_dex_int",
    ] {
        assert!(
            is_live_surface_supported(alias),
            "expected live surface support for {alias}"
        );
    }
    assert!(SUPPORTED_SURFACE_SLOTS.contains(&"Gloves (STR/INT)"));
    assert!(SUPPORTED_SURFACE_SLOTS.contains(&"Gloves (DEX/INT)"));

    let str_specs = gloves_hybrid_query_specs("str_int");
    assert_eq!(str_specs.len(), 5);
    for spec in &str_specs {
        let q = &spec.body["query"];
        assert_eq!(q["status"]["option"], "securable");
        assert_eq!(
            q["filters"]["type_filters"]["filters"]["category"]["option"],
            "armour.gloves"
        );
        assert_eq!(
            q["filters"]["type_filters"]["filters"]["rarity"]["option"],
            "nonunique"
        );
        assert_eq!(
            q["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
            "false"
        );
        let eq = &q["filters"]["equipment_filters"]["filters"];
        assert_eq!(
            eq["ar"]["min"], 1,
            "Gloves (STR/INT) query {} must require ar.min=1 so pure-INT Vaal Gloves never pollute it",
            spec.tag
        );
        assert_eq!(
            eq["ev"]["max"], 0,
            "Gloves (STR/INT) query {} must require ev.max=0",
            spec.tag
        );
        let stat_count: usize = q["stats"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["filters"].as_array().map(|a| a.len()).unwrap_or(0))
            .sum();
        assert!(
            stat_count <= 4,
            "query {} exceeded 4 stat filters ({stat_count})",
            spec.tag
        );
    }

    let dex_specs = gloves_hybrid_query_specs("dex_int");
    assert_eq!(dex_specs.len(), 5);
    for spec in &dex_specs {
        let eq = &spec.body["query"]["filters"]["equipment_filters"]["filters"];
        assert_eq!(
            eq["ev"]["min"], 1,
            "Gloves (DEX/INT) query {} must require ev.min=1 so pure-INT Vaal Gloves never pollute it",
            spec.tag
        );
        assert_eq!(
            eq["ar"]["max"], 0,
            "Gloves (DEX/INT) query {} must require ar.max=0",
            spec.tag
        );
    }
}

#[test]
fn gloves_str_int_108_es_horror_not_crushed_by_pure_int_clamp() {
    let mk_hyb = |id: &str, socks: u8, horror: bool, es: f64, res: f64, price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Hybrid Gloves {id}"),
        base_type: "Gleaming Cuffs".into(),
        ilvl: 81,
        sockets: socks,
        ms: 0,
        has_horror: horror,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: es,
        proj_es: es,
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
        quality: 20,
        eff_res_score: res,
        fractured: false,
        crafted: horror,
        desecrated: false,
        corrupted: false,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.2}d"),
        indexed_utc: String::new(),
        key_stats: format!("{socks}S {es:.0} ES"),
        source_query: if es < 60.0 {
            "g2_hyb_i80_base_floor".into()
        } else {
            "g2_hyb_horror_es70".into()
        },
        ..Default::default()
    };

    let val = LiveSurfaceValuator::from_listings(
        "Gloves (STR/INT)",
        vec![
            mk_hyb("h1", 2, true, 90.0, 50.0, 14.0),
            mk_hyb("h2", 2, true, 102.0, 60.0, 18.0),
            mk_hyb("h3", 2, true, 110.0, 65.0, 22.0),
            mk_hyb("h4", 2, true, 125.0, 75.0, 28.0),
            mk_hyb("h5", 2, true, 140.0, 80.0, 35.0),
            mk_hyb("n2_1", 2, false, 88.0, 50.0, 4.0),
            mk_hyb("n2_2", 2, false, 100.0, 60.0, 5.5),
            mk_hyb("n2_3", 2, false, 112.0, 70.0, 7.0),
            mk_hyb("n2_4", 2, false, 126.0, 75.0, 9.0),
            mk_hyb("b1", 2, false, 40.0, 0.0, 0.5),
            mk_hyb("b2", 2, false, 45.0, 0.0, 0.6),
        ],
    );

    // Gleaming Cuffs (STR/INT): base_ar > 0, base_ev == 0, base_es = 24, 2S Q20 -> ~108 ES proj with Horror
    let meta_gleaming = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ar: 62,
        base_ev: 0,
        base_es: 24,
        ilvl: 81,
        sockets: 2,
        actual_sockets: 2,
        quality: 20,
        actual_quality: 20,
        ..ItemMeta::default()
    };
    let meta_pure_int = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ar: 0,
        base_ev: 0,
        base_es: 57,
        ilvl: 81,
        sockets: 2,
        ..ItemMeta::default()
    };
    let meta_dex_int = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ar: 0,
        base_ev: 62,
        base_es: 24,
        ilvl: 81,
        sockets: 2,
        ..ItemMeta::default()
    };
    assert!(val.covers_item(&meta_gleaming));
    assert!(!val.covers_item(&meta_pure_int));
    assert!(!val.covers_item(&meta_dex_int));

    // 2S Horror Gleaming Cuffs (~108 ES projected: (24 + 14) * 1.2 * (1 + 0.80 + 0.56) = 107.6 ES)
    let st_108 = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_ES, 1, 75, 80, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 75, 14, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_GOOD_INT, 2, 75, 25, 0),
    ]);
    let s_stats = LiveSurfaceValuator::extract_state_stats(&st_108, &meta_gleaming);
    assert!(s_stats.has_horror, "st_108 must have Horror flag set");
    assert!(
        (104.0..=114.0).contains(&s_stats.proj_es),
        "expected ~108 proj_es on Gleaming Cuffs, got {:.1}",
        s_stats.proj_es
    );

    let (fast_d, fair_d) = val
        .eval_state_checked(&st_108, &meta_gleaming)
        .expect("108 ES Gleaming Cuffs evaluates cleanly on Gloves (STR/INT) surface");
    assert!(
        (16.0..=28.0).contains(&fair_d),
        "108 ES 2S Horror Gleaming Cuffs must NOT be crushed by pure-INT <220 ES clamp (expected ~18-24d, got fast={fast_d:.2}d fair={fair_d:.2}d)"
    );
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
fn hybrid_gloves_parser_accepts_ar_es_and_ev_es_while_pure_int_still_rejects() {
    let str_int_glove = serde_json::json!({
        "id": "hg1",
        "item": {
            "name": "Kraken Palm",
            "baseType": "Gleaming Cuffs",
            "ilvl": 82,
            "corrupted": false,
            "sockets": [{}, {}],
            "properties": [{ "name": "Quality", "values": [["+20%", 1]] }],
            "extended": { "ar": 195, "ev": 0, "es": 108 },
            "explicitMods": [
                "82% increased Armour and Energy Shield",
                "+14 to maximum Energy Shield",
                "+41% to Fire Resistance"
            ],
            "craftedMods": ["100% increased effect of Socketed Augmentations"]
        },
        "listing": { "indexed": "2026-12-23T00:00:00Z", "price": { "amount": 18.0, "currency": "divine" } }
    });
    let dex_int_glove = serde_json::json!({
        "id": "hg2",
        "item": {
            "name": "Wraith Grasp",
            "baseType": "Sombre Gloves",
            "ilvl": 81,
            "corrupted": false,
            "sockets": [{}],
            "properties": [{ "name": "Quality", "values": [["+20%", 1]] }],
            "extended": { "ar": 0, "ev": 180, "es": 92 },
            "explicitMods": [
                "78% increased Evasion and Energy Shield",
                "+35% to Cold Resistance"
            ]
        },
        "listing": { "indexed": "2026-12-23T00:00:00Z", "price": { "amount": 3.0, "currency": "divine" } }
    });

    let parsed_str = parse_trade2_surface_entry(&str_int_glove, 28.0, 250.0, "g2_hyb_horror_es70")
        .expect("g2_hyb_horror_es70 must accept STR/INT hybrid gloves with ar > 0");
    assert!(parsed_str.has_horror);
    assert_eq!(parsed_str.sockets, 2);
    assert!(
        (105.0..=125.0).contains(&parsed_str.proj_es),
        "expected ~108-114 proj_es on Gleaming Cuffs with 82% AR/ES + 14 flat ES + 2S Horror, got {}",
        parsed_str.proj_es
    );

    let parsed_dex = parse_trade2_surface_entry(&dex_int_glove, 28.0, 250.0, "g1_hyb_nohorror_es80")
        .expect("g1_hyb_nohorror_es80 must accept DEX/INT hybrid gloves with ev > 0");
    assert!(
        (30.0..=45.0).contains(&parsed_dex.proj_es),
        "expected ~35 proj_es on Sombre Gloves (base 15 ES) with 78% EV/ES + 1S Q20, got {}",
        parsed_dex.proj_es
    );
    assert!(
        parse_trade2_surface_entry(&str_int_glove, 28.0, 250.0, "g2_horror_es140").is_none(),
        "Pure-INT g2_horror_es140 must still reject STR/INT hybrid gloves with ar > 0"
    );
    assert!(
        parse_trade2_surface_entry(&dex_int_glove, 28.0, 250.0, "g1_nohorror_es160").is_none(),
        "Pure-INT g1_nohorror_es160 must still reject DEX/INT hybrid gloves with ev > 0"
    );
}

// =========================================================================
// Wave B2 Regression & Accuracy Test Suite
// =========================================================================

fn wave_b2_temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "poe2-wave-b2-{tag}-{}-{}",
        std::process::id(),
        now_epoch_millis()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

#[test]
fn wave_b2_rate_limit_lockfile_min_pace_and_65s_max_wait() {
    let dir = wave_b2_temp_dir("rl");
    let rl_path = dir.join("trade2_rate_limit.json");
    let lock_path = rate_limit_lock_path(&rl_path);

    // 1. RAII lockfile creation and cleanup on drop
    {
        let guard = Trade2RateLimitLock::acquire(&rl_path);
        assert!(guard.is_acquired());
        assert!(lock_path.exists(), "trade2_rate_limit.lock must exist while held");
    }
    assert!(!lock_path.exists(), "trade2_rate_limit.lock must be removed on Drop");

    // 2. Stale lock recovery (> stale_after)
    fs::write(&lock_path, "pid=999999 ts_ms=1").unwrap();
    std::thread::sleep(Duration::from_millis(15));
    {
        let guard = Trade2RateLimitLock::acquire_with_stale(&rl_path, Duration::from_millis(5));
        assert!(guard.is_acquired(), "stale lockfile must be recovered automatically");
    }
    assert!(!lock_path.exists());

    // 3. `min_pace_ms` is ACTUALLY enforced between back-to-back calls (fixes `let _ = min_pace_ms;`)
    let t0 = Instant::now();
    let w1 = wait_for_rate_limit_with_max(&rl_path, 70, WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS)
        .expect("first call succeeds immediately");
    assert_eq!(w1, 0);
    let w2 = wait_for_rate_limit_with_max(&rl_path, 70, WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS)
        .expect("second call enforces min_pace_ms");
    assert!(w2 >= 30, "second call must wait for reserved min_pace_ms, got {w2}ms");
    assert!(
        t0.elapsed() >= Duration::from_millis(55),
        "elapsed time must honor min_pace_ms, got {:?}",
        t0.elapsed()
    );

    // 4. Configurable max wait: 30s interactive rejects 45s cooldown, while 65s warm allows <=65s & rejects 75s
    let now_ms = now_epoch_millis();
    save_trade2_rate_limit(
        &rl_path,
        &Trade2RateLimitState {
            next_allowed_epoch_ms: now_ms + 45_000,
            retry_after_epoch_ms: 0,
            ..Default::default()
        },
    );
    let interactive_err = wait_for_rate_limit(&rl_path, 1000)
        .expect_err("30s interactive wait must reject 45s window cooldown");
    assert!(interactive_err.to_string().contains("cooldown"));

    save_trade2_rate_limit(
        &rl_path,
        &Trade2RateLimitState {
            next_allowed_epoch_ms: now_ms + 75_000,
            retry_after_epoch_ms: 0,
            ..Default::default()
        },
    );
    let warm_err = wait_for_rate_limit_with_max(&rl_path, 1000, WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS)
        .expect_err("65s warm wait must reject 75s cooldown");
    assert!(warm_err.to_string().contains("cooldown"));
    assert_eq!(WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS, 65_000);
    assert_eq!(INTERACTIVE_RATE_LIMIT_MAX_WAIT_MS, 30_000);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn wave_b2_resumable_warming_completeness_and_obsolete_tag_pruning() {
    let dir = wave_b2_temp_dir("resume");
    let surf_path = dir.join("live_surface_boots_int.json");
    let active = active_spec_tags("Boots (INT)").expect("Boots (INT) active spec tags");
    assert_eq!(active.len(), 7);
    let now_s = 1_800_000_000u64;

    // 1. Partially warmed 2/7 Boots surface + 1 obsolete tag + 1 zero-fetched tag
    let partial = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Boots (INT)".into(),
        slot_id: SLOT_BOOTS,
        fetched_at_utc: "2026-12-23T00:00:00Z".into(),
        fetched_at_epoch_s: now_s - 600,
        chaos_per_div: 25.0,
        ex_per_div: 250.0,
        queries: vec![
            SurfaceQueryMeta {
                tag: active[0].into(),
                total_matches: 100,
                fetched_count: 25,
                search_id: "s0".into(),
                fetched_at_epoch_s: now_s - 600,
            },
            SurfaceQueryMeta {
                tag: active[1].into(),
                total_matches: 80,
                fetched_count: 0, // 0-fetched MUST be retried!
                search_id: "s1".into(),
                fetched_at_epoch_s: now_s - 600,
            },
            SurfaceQueryMeta {
                tag: active[2].into(),
                total_matches: 50,
                fetched_count: 20,
                search_id: "s2".into(),
                fetched_at_epoch_s: now_s - 30_000, // > 6h stale MUST be refreshed!
            },
            SurfaceQueryMeta {
                tag: "legacy_obsolete_tag".into(),
                total_matches: 40,
                fetched_count: 15,
                search_id: "s_old".into(),
                fetched_at_epoch_s: now_s - 600,
            },
        ],
        listings: vec![
            SurfaceListing {
                id: "keep_0".into(),
                source_query: active[0].into(),
                proj_es: 220.0,
                ms: 35,
                price_div: 8.0,
                ..Default::default()
            },
            SurfaceListing {
                id: "drop_obsolete".into(),
                source_query: "legacy_obsolete_tag".into(),
                proj_es: 210.0,
                ms: 35,
                price_div: 7.0,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    save_live_surface_atomic(&surf_path, &partial).unwrap();

    // Partial 2/7 surface MUST NOT poison `load_fresh_live_surface`!
    assert!(
        load_fresh_live_surface(&surf_path, now_s, LIVE_SURFACE_TTL_SECS).is_none(),
        "partially warmed 2/7 surface must NOT pass load_fresh_live_surface"
    );
    let loaded_partial = load_live_surface(&surf_path).expect("load_live_surface still reads it");
    assert!(!loaded_partial.is_complete());
    assert_eq!(loaded_partial.missing_tags_count, 5);

    // Resumable selector skips ONLY fresh active tags with fetched_count > 0!
    let skip = select_resumable_tags(
        Some(&loaded_partial),
        &active,
        now_s,
        LIVE_SURFACE_STALE_WARN_SECS,
        false,
    );
    assert!(skip.contains(active[0]), "fresh fetched>0 active tag must be skipped");
    assert!(!skip.contains(active[1]), "0-fetched tag must NOT be skipped");
    assert!(!skip.contains(active[2]), "stale >6h tag must NOT be skipped");
    assert!(!skip.contains("legacy_obsolete_tag"), "obsolete tag must NOT be skipped");

    let skip_force = select_resumable_tags(
        Some(&loaded_partial),
        &active,
        now_s,
        LIVE_SURFACE_STALE_WARN_SECS,
        true,
    );
    assert!(skip_force.is_empty(), "--force must skip zero tags");

    // Merge + prune strips obsolete tags from both listings and queries
    let (merged_l, merged_q) = merge_and_prune_surface(
        &[],
        &[],
        Some(&loaded_partial),
        &HashSet::new(),
        &active,
    );
    assert!(merged_l.iter().all(|l| l.source_query != "legacy_obsolete_tag"));
    assert!(merged_q.iter().all(|q| q.tag != "legacy_obsolete_tag"));
    assert_eq!(merged_l.len(), 1);

    // Complete 7/7 surface passes `load_fresh_live_surface`
    let mut complete_surf = loaded_partial.clone();
    complete_surf.queries = active
        .iter()
        .map(|t| SurfaceQueryMeta {
            tag: (*t).into(),
            total_matches: 50,
            fetched_count: 15,
            search_id: "ok".into(),
            fetched_at_epoch_s: now_s - 600,
        })
        .collect();
    complete_surf.refresh_completeness();
    assert!(complete_surf.is_complete());
    assert_eq!(complete_surf.missing_tags_count, 0);
    save_live_surface_atomic(&surf_path, &complete_surf).unwrap();
    assert!(
        load_fresh_live_surface(&surf_path, now_s, LIVE_SURFACE_TTL_SECS).is_some(),
        "complete 7/7 fresh surface must load from load_fresh_live_surface"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn wave_b2_survivorship_fair_q_38_and_listing_age_decay_weighting() {
    // 1. Lowered survivorship-calibrated fair_q = 0.38 on Boots/Crossbow/2H Sword/Bow/Quarterstaff
    for slot in [
        SLOT_BOOTS,
        SLOT_CROSSBOW,
        SLOT_TWO_HAND_SWORD,
        SLOT_BOW,
        SLOT_QUARTERSTAFF,
    ] {
        assert!(
            (slot_fair_quantile(slot) - 0.38).abs() < 1e-9,
            "slot {slot} fair_q must be 0.38, got {}",
            slot_fair_quantile(slot)
        );
    }

    // 2. ISO-8601 timestamp parsing & exact age-decay buckets
    let ref_ts = parse_iso8601_utc_secs("2026-12-23T12:00:00Z").expect("parse RFC3339");
    let ts_6h = parse_iso8601_utc_secs("2026-12-23T06:00:00Z");
    let ts_48h = parse_iso8601_utc_secs("2026-12-21T12:00:00Z");
    let ts_5d = parse_iso8601_utc_secs("2026-12-18T12:00:00Z");
    assert_eq!(listing_age_weight(ts_6h, ref_ts), 1.0);
    assert_eq!(listing_age_weight(ts_48h, ref_ts), 0.75);
    assert_eq!(listing_age_weight(ts_5d, ref_ts), 0.50);
    assert_eq!(listing_age_weight(None, ref_ts), 0.85);

    // 3. Stale 5-day-old overpriced listings get downweighted relative to fresh <=24h listings
    let mk_boot = |id: &str, price: f64, indexed: &str| {
        let mut l = make_listing(id, 240.0, 35, true, 40.0, price);
        l.indexed_utc = indexed.into();
        l.indexed_utc_secs = parse_iso8601_utc_secs(indexed);
        l
    };
    let make_surf = |listings: Vec<SurfaceListing>| LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: "Test".into(),
        slot_key: "Boots (INT)".into(),
        slot_id: SLOT_BOOTS,
        fetched_at_utc: "2026-12-23T12:00:00Z".into(),
        fetched_at_epoch_s: ref_ts as u64,
        chaos_per_div: 25.0,
        ex_per_div: 250.0,
        listings,
        ..Default::default()
    };

    // Case A: 2 fresh cheap listings (10d, <=24h) + 3 stale overpriced listings (18d, 5 days old)
    let val_stale_high = LiveSurfaceValuator::from_surface(make_surf(vec![
        mk_boot("f1", 10.0, "2026-12-23T08:00:00Z"),
        mk_boot("f2", 10.5, "2026-12-23T09:00:00Z"),
        mk_boot("s1", 18.0, "2026-12-18T00:00:00Z"),
        mk_boot("s2", 18.5, "2026-12-18T00:00:00Z"),
        mk_boot("s3", 19.0, "2026-12-18T00:00:00Z"),
    ]));
    // Case B: identical prices, except the 18d listings are FRESH and 10d are stale
    let val_fresh_high = LiveSurfaceValuator::from_surface(make_surf(vec![
        mk_boot("f1", 10.0, "2026-12-18T00:00:00Z"),
        mk_boot("f2", 10.5, "2026-12-18T00:00:00Z"),
        mk_boot("s1", 18.0, "2026-12-23T08:00:00Z"),
        mk_boot("s2", 18.5, "2026-12-23T09:00:00Z"),
        mk_boot("s3", 19.0, "2026-12-23T10:00:00Z"),
    ]));

    let meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 78,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let st = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 75, 40, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 60, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
    ]);
    let (_, fair_stale_high) = val_stale_high.eval_state(&st, &meta);
    let (_, fair_fresh_high) = val_fresh_high.eval_state(&st, &meta);
    assert!(
        fair_stale_high < fair_fresh_high - 1.5,
        "stale 5-day-old 18d listings must be downweighted vs fresh 10d listings: stale_high={fair_stale_high:.2}d vs fresh_high={fair_fresh_high:.2}d"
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
fn wave_b2_focus_cast_speed_spell_crit_coverage_never_prices_1c() {
    // 1. Focus queries include dedicated Cast Speed + Spell Crit lanes (<=4 stat filters)
    let specs = focus_query_specs();
    assert!(specs.iter().any(|s| s.tag == "f_es360_cast_crit"));
    assert!(specs.iter().any(|s| s.tag == "f_s1_cast_crit"));
    for s in &specs {
        let cnt: usize = s.body["query"]["stats"]
            .as_array()
            .map(|gs| gs.iter().map(|g| g["filters"].as_array().map_or(0, |f| f.len())).sum())
            .unwrap_or(0);
        assert!(cnt <= 4, "Focus query '{}' exceeds 4-filter cap (got {cnt})", s.tag);
    }

    // 2. Parser extracts Cast Speed, Spell Crit Chance, Spell Crit Damage distinctly
    let focus_json = serde_json::json!({
        "id": "fc1",
        "item": {
            "name": "Glyph Ward",
            "baseType": "Sacred Focus",
            "ilvl": 82,
            "corrupted": false,
            "sockets": [{"group": 0}],
            "extended": { "es": 410 },
            "explicitMods": [
                "+58 to maximum Energy Shield",
                "95% increased Energy Shield",
                "26% increased Cast Speed",
                "96% increased Critical Hit Chance for Spells",
                "38% increased Critical Spell Damage Bonus"
            ]
        },
        "listing": { "indexed": "2026-12-23T06:00:00Z", "price": { "amount": 8.0, "currency": "divine" } }
    });
    let sl = parse_trade2_surface_entry(&focus_json, 28.0, 250.0, "f_es360_cast_crit")
        .expect("parse Cast+Crit Focus");
    assert_eq!(sl.cast_speed, 26.0);
    assert_eq!(sl.spell_crit_chance, 96.0);
    assert_eq!(sl.spell_crit_damage, 38.0);
    assert!(sl.eff_res_score >= 150.0, "eff_res_score={}", sl.eff_res_score);

    // 3. `12_focus` (455 proj ES + T1 Cast Speed + T1 Spell Crit) NEVER prices at 0.03d (1c!)
    let dead_1c_foci: Vec<SurfaceListing> = (0..6)
        .map(|i| SurfaceListing {
            id: format!("d{i}"),
            name: format!("Dead Focus {i}"),
            base_type: "Sacred Focus".into(),
            ilvl: 82,
            sockets: 1,
            listed_es: 440.0 + (i as f64) * 5.0,
            proj_es: 440.0 + (i as f64) * 5.0,
            eff_res_score: 0.0,
            price_div: 0.03,
            price_label: "1c".into(),
            source_query: "f_es400_noskill".into(),
            ..Default::default()
        })
        .collect();
    let val_dead = LiveSurfaceValuator::from_listings("Focus", dead_1c_foci.clone());
    let meta = ItemMeta {
        slot_id: SLOT_FOCUS,
        base_es: 112,
        ilvl: 82,
        sockets: 1,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_12_focus = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 75, 58, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 105, 0),
        pack_mod(1, FAM_CAST_SPEED, 1, 75, 26, 0),
        pack_mod(1, FAM_CRIT_CHANCE, 1, 75, 96, 0),
        pack_mod(1, FAM_CRIT_MULTI, 1, 75, 38, 0),
    ]);
    assert!(
        val_dead.eval_state_checked(&st_12_focus, &meta).is_none(),
        "12_focus (455 ES + T1 Cast Speed + T1 Spell Crit) must return None on 1c dead-suffix surface, NEVER 0.03d!"
    );

    // Once `f_es360_cast_crit` comps are populated alongside the 1c dead Foci, 12_focus prices accurately!
    let mut mixed = dead_1c_foci;
    for i in 0..4 {
        let mut c = sl.clone();
        c.id = format!("cc{i}");
        c.proj_es = 445.0 + (i as f64) * 6.0;
        c.price_div = 6.5 + (i as f64) * 1.0;
        mixed.push(c);
    }
    let val_warm = LiveSurfaceValuator::from_listings("Focus", mixed.clone());
    let (_, fair) = val_warm
        .eval_state_checked(&st_12_focus, &meta)
        .expect("12_focus prices cleanly when Cast+Crit comps are populated");
    assert!(
        fair >= 5.0,
        "12_focus with Cast+Crit comps must price realistically (~6-9d), got {fair:.2}d"
    );

    // 4. Full CraftSolverEngine solve on `12_focus` (Woe Chant: 455 proj ES + T1 Cast Speed +
    // T1 Spell Crit) MUST NOT emit `"Unmodeled T1/T2 mods"` when backed by Cast+Crit comps,
    // MUST report live `local_k_comps > 0`, and MUST match Cast+Crit comps (not 1c dead Foci)!
    let woe_chant_txt = "\
Item Class: Foci
Rarity: Rare
Woe Chant
Tasalian Focus
--------
Quality: +20% (augmented)
Energy Shield: 355 (augmented)
--------
Requires: Level 75, 145 Int
--------
Item Level: 82
--------
{ Prefix Modifier \"Incandescent\" (Tier: 1) — Defences }
+86(81-90) to maximum Energy Shield
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Defences }
96(92-100)% increased Energy Shield
{ Suffix Modifier \"of Prestidigitation\" (Tier: 1) — Caster, Speed }
26(25-27)% increased Cast Speed
{ Suffix Modifier \"of Ruin\" (Tier: 1) — Caster, Critical }
57(54-59)% increased Critical Hit Chance for Spells
{ Suffix Modifier \"of the Hearth\" (Tier: 5) }
19(18-22)% increased Mana Regeneration Rate";
    let mut engine = poe2_craft_solver::CraftSolverEngine::load_optional(None, None);
    let rep = engine
        .solve_item_with_valuator(woe_chant_txt, 2, &val_warm)
        .expect("solve Woe Chant with warm Focus surface");
    assert!(
        !rep.warnings.iter().any(|w| w.contains("Unmodeled T1/T2")),
        "Focus with modeled Cast Speed + Spell Crit + live comps must NOT emit Unmodeled T1/T2 warning, got: {:?}",
        rep.warnings
    );
    assert!(
        rep.local_k_comps >= 3,
        "LiveSurfaceValuator must supply local_k_comps >= 3, got {}",
        rep.local_k_comps
    );
    assert!(
        rep.current_value_d >= 5.0,
        "Woe Chant with Cast+Crit comps must price realistically (~6-9d), got {:.2}d",
        rep.current_value_d
    );
    let parsed_wc = engine.parse_item(woe_chant_txt).expect("parse Woe Chant");
    let (wc_root, wc_meta) = poe2_craft_solver::state_from_parsed(&parsed_wc);
    let matched = val_warm.matching_comps(&wc_root, &wc_meta, 4);
    assert!(
        !matched.is_empty() && matched.iter().all(|c| c.price_div >= 5.0),
        "matching_comps for caster Focus must surface Cast+Crit comps, got: {:?}",
        matched
            .iter()
            .map(|c| (&c.id, c.price_div))
            .collect::<Vec<_>>()
    );
}

#[test]
fn wave_b2_gloves_str_surface_queries_parsing_coverage_and_valuation() {
    // 1. Registered in SUPPORTED_SURFACE_SLOTS & query specs valid (<=4 stat filters, pure STR)
    assert!(SUPPORTED_SURFACE_SLOTS.contains(&"Gloves (STR)"));
    assert!(is_live_surface_supported("Gloves (STR)"));
    assert!(is_live_surface_supported("gloves_str"));
    let specs = gloves_str_query_specs();
    for tag in [
        "gstr_melee2_2s",
        "gstr_melee2_as",
        "gstr_ar_life_res",
        "gstr_horror_2s",
        "gstr_2s_i80_base",
    ] {
        assert!(specs.iter().any(|s| s.tag == tag), "missing STR glove spec '{tag}'");
    }
    for s in &specs {
        let eq = &s.body["query"]["filters"]["equipment_filters"]["filters"];
        assert!(eq["ar"]["min"].as_u64().unwrap_or(0) >= 1, "STR gloves must require ar>=1");
        assert_eq!(eq["ev"]["max"].as_u64(), Some(0), "STR gloves must exclude ev");
        assert_eq!(eq["es"]["max"].as_u64(), Some(0), "STR gloves must exclude es");
        let cnt: usize = s.body["query"]["stats"]
            .as_array()
            .map(|gs| gs.iter().map(|g| g["filters"].as_array().map_or(0, |f| f.len())).sum())
            .unwrap_or(0);
        assert!(cnt <= 4, "STR glove query '{}' exceeds 4-filter cap (got {cnt})", s.tag);
    }

    // 2. Parse Massive Mitts (+2 Melee, Horror, Life, AS, Eldra Culling Strike) & reject EV/ES leaks
    let mitts_json = serde_json::json!({
        "id": "gs1",
        "item": {
            "name": "Brimstone Fists",
            "baseType": "Massive Mitts",
            "ilvl": 82,
            "corrupted": false,
            "sockets": [{"group": 0}, {"group": 1}],
            "extended": { "ar": 420 },
            "explicitMods": [
                "+45 to Armour",
                "80% increased Armour",
                "+88 to maximum Life",
                "+2 to Level of all Melee Skills",
                "14% increased Attack Speed"
            ],
            "craftedMods": ["60% increased effect of Socketed Augments"],
            "fracturedMods": ["Critical Strikes have Culling Strike"]
        },
        "listing": { "indexed": "2026-12-23T06:00:00Z", "price": { "amount": 18.0, "currency": "divine" } }
    });
    let sl = parse_trade2_surface_entry(&mitts_json, 28.0, 250.0, "gstr_melee2_2s")
        .expect("parse Massive Mitts");
    assert_eq!(sl.melee_skills, 2);
    assert!(sl.has_horror);
    assert!(sl.has_eldra_cull);
    assert_eq!(sl.max_life, 88.0);
    assert_eq!(sl.atk_speed, 14.0);
    assert!(sl.proj_es >= 550.0, "Q20 + 2S Horror Iron AR projection, got {}", sl.proj_es);

    // Hybrid AR/ES leak into gstr_* is rejected cleanly
    let leak_json = serde_json::json!({
        "id": "leak1",
        "item": {
            "name": "Leak Cuffs",
            "baseType": "Gleaming Cuffs",
            "ilvl": 82,
            "extended": { "ar": 120, "es": 80 },
            "explicitMods": ["+2 to Level of all Melee Skills"]
        },
        "listing": { "indexed": "2026-12-23T06:00:00Z", "price": { "amount": 2.0, "currency": "divine" } }
    });
    assert!(parse_trade2_surface_entry(&leak_json, 28.0, 250.0, "gstr_melee2_2s").is_none());

    // 3. Valuation & coverage for `10_gloves_str_melee2_horror_2s`
    let mut comps = Vec::new();
    for i in 0..4 {
        let mut c = sl.clone();
        c.id = format!("m2h_{i}");
        c.proj_es = 540.0 + (i as f64) * 35.0;
        c.price_div = 14.0 + (i as f64) * 3.0;
        comps.push(c);
    }
    for i in 0..4 {
        let mut c = sl.clone();
        c.id = format!("m0h_{i}");
        c.melee_skills = 0;
        c.proj_es = 540.0 + (i as f64) * 35.0;
        c.price_div = 4.0 + (i as f64) * 0.8;
        c.source_query = "gstr_horror_2s".into();
        comps.push(c);
    }
    let val = LiveSurfaceValuator::from_listings("Gloves (STR)", comps);
    let meta_str = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ar: 187,
        base_es: 0,
        base_ev: 0,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let meta_int = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ar: 0,
        base_es: 54,
        base_ev: 0,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    assert!(val.covers_item(&meta_str), "Gloves (STR) surface must cover Massive Mitts");
    assert!(!val.covers_item(&meta_int), "Gloves (STR) surface must NOT cover pure-INT gloves");

    let st_m2_h = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 1, 75, 45, 0),
        pack_mod(0, FAM_PCT_AR, 1, 75, 80, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 88, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 75, 14, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let st_m0_h = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 1, 75, 45, 0),
        pack_mod(0, FAM_PCT_AR, 1, 75, 80, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 88, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 75, 14, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let (_, v_m2) = val
        .eval_state_checked(&st_m2_h, &meta_str)
        .expect("Massive Mitts +2 Melee + Horror must evaluate live");
    let (_, v_m0) = val
        .eval_state_checked(&st_m0_h, &meta_str)
        .expect("Massive Mitts +0 Melee + Horror must evaluate live");
    assert!(
        v_m2 > v_m0 + 6.0,
        "+2 Melee 2S Horror STR Gloves ({v_m2:.2}d) must strongly outvalue +0 Melee ({v_m0:.2}d)"
    );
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
fn wave_c_warm_fetch_pacing_50pct_headroom_and_interrupted_meta_guard() {
    // 1. Warm pacing constants stay safely above unauth Cloudflare/GGG fetch burst thresholds.
    const {
        assert!(WARM_SEARCH_MIN_PACE_MS >= 5_000);
        assert!(WARM_FETCH_MIN_PACE_MS >= 3_600);
    }

    // 2. 50% headroom pacing engages at 25/50 on GGG's 50:300:300 fetch window (>= 12s/fetch).
    let mut hdrs: HashMap<&str, &str> = HashMap::new();
    hdrs.insert("x-rate-limit-ip", "12:4:10,16:12:300,50:300:300,1000:21600:1800");
    hdrs.insert("x-rate-limit-ip-state", "1:4:0,2:12:0,25:300:0,120:21600:0");
    let (_, pace_50pct) =
        parse_rate_limit_header_pairs(Some("ip"), None, |k| hdrs.get(k).copied());
    assert!(
        pace_50pct >= 12_000,
        "25/50 (50%) on 50:300:300 fetch bucket must pace >= 12s, got {pace_50pct}ms"
    );

    // 3. Interrupted re-warm with 0 fetched listings must preserve prior populated query metadata.
    let prev = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Belt".into(),
        slot_id: SLOT_BELT,
        fetched_at_utc: "2026-12-23T10:00:00Z".into(),
        fetched_at_epoch_s: 1_700_000_000,
        chaos_per_div: 26.0,
        ex_per_div: 300.0,
        queries: vec![SurfaceQueryMeta {
            tag: "bl_sevira_ring".into(),
            total_matches: 100,
            fetched_count: 20,
            search_id: "old_id".into(),
            fetched_at_epoch_s: 1_700_000_000,
        }],
        listings: vec![SurfaceListing {
            id: "old_belt_1".into(),
            source_query: "bl_sevira_ring".into(),
            price_div: 2.0,
            ..Default::default()
        }],
        clean_base_floor_by_base: HashMap::new(),
        complete: false,
        missing_tags_count: 0,
    };
    let completed = HashSet::new();
    let (merged_l, merged_q) = merge_surface_with_previous(&[], &[], Some(&prev), &completed);
    assert_eq!(merged_l.len(), 1);
    assert_eq!(merged_q.len(), 1);
    assert_eq!(merged_q[0].fetched_count, 20);
}

#[test]
fn wave_d_body_int_eldra_no_es_recharge_eval_cache_spike() {
    use poe2_craft_solver::solver::{ACT_ELDRA, ACT_UNVEIL_FM, Action, run_expectimax_with_valuator, transitions};
    use poe2_craft_solver::state::FAM_DEAD_S;

    let poe2db_json = r#"{
        "Body Armour (INT)": {
            "prefix": [
                {"family": "BaseLocalDefences", "tags": ["defences"], "tiers": [
                    {"ilvl": 79, "weight": 200, "str": "+(91-96) to maximum Energy Shield"}
                ]},
                {"family": "DefencesPercent", "tags": ["defences"], "tiers": [
                    {"ilvl": 75, "weight": 200, "str": "(101-110)% increased Energy Shield"}
                ]}
            ],
            "suffix": [
                {"family": "FireResistance", "tags": ["resistance"], "tiers": [
                    {"ilvl": 82, "weight": 1000, "str": "+(41-45)% to Fire Resistance"}
                ]},
                {"family": "ColdResistance", "tags": ["resistance"], "tiers": [
                    {"ilvl": 82, "weight": 1000, "str": "+(41-45)% to Cold Resistance"}
                ]},
                {"family": "LightningResistance", "tags": ["resistance"], "tiers": [
                    {"ilvl": 82, "weight": 1000, "str": "+(41-45)% to Lightning Resistance"}
                ]},
                {"family": "ChaosResistance", "tags": ["resistance"], "tiers": [
                    {"ilvl": 81, "weight": 500, "str": "+(24-27)% to Chaos Resistance"}
                ]},
                {"family": "EnergyShieldRechargeRate", "tags": ["defences"], "tiers": [
                    {"ilvl": 75, "weight": 1000, "str": "(20-26)% increased Energy Shield Recharge Rate"}
                ]},
                {"family": "PoisonDuration", "tags": ["ailment"], "tiers": [
                    {"ilvl": 76, "weight": 3000, "str": "(45-50)% reduced Poison Duration on you"}
                ]}
            ],
            "bloodmark": [
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "", "tags": ["conquerors_ezomyte_mod"], "str": "Grants Skill: Withering Presence"},
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "", "tags": ["conquerors_ezomyte_mod"], "str": "Grants Skill: Heart of Ice"},
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "CorruptedBlood", "tags": ["conquerors_ezomyte_mod"], "str": "Corrupted Blood cannot be inflicted on you"},
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "", "tags": ["conquerors_ezomyte_mod"], "str": "(15-20)% of Elemental Damage taken Recouped as Life"},
                {"gen": "suffix", "ilvl": 65, "weight": 1, "weight_known": false, "family": "MaximumEnergyShieldAsPercentageOfLife", "tags": ["conquerors_ezomyte_mod"], "str": "Gain (5-10)% of maximum Life as Extra maximum Energy Shield"}
            ]
        }
    }"#;
    let poe2db = poe2_craft_solver::Poe2Db::load_from_str(poe2db_json).expect("load body db");

    // Populate 3S Vile Robe +50 Spirit surface stratum spanning eff_res 60..120 (80d..160d).
    let mut listings = Vec::new();
    for (i, &(es, res, price)) in [
        (865.0, 62.0, 78.0),
        (870.0, 72.0, 82.0),
        (874.0, 79.0, 84.0),
        (872.0, 87.0, 88.0),
        (878.0, 92.0, 94.0),
        (870.0, 98.0, 108.0),
        (868.0, 106.0, 118.0),
        (872.0, 112.0, 126.0),
        (876.0, 118.0, 134.0),
        (880.0, 124.0, 145.0),
    ]
    .iter()
    .enumerate()
    {
        listings.push(SurfaceListing {
            id: format!("vb_{i}"),
            base_type: "Vile Robe".into(),
            ilvl: 82,
            sockets: 3,
            quality: 26,
            spirit: 51.0,
            proj_es: es,
            listed_es: es,
            ele_res: res,
            eff_res_score: res,
            price_div: price,
            source_query: "b_spirit45_es860".into(),
            ..Default::default()
        });
    }
    let val = LiveSurfaceValuator::from_listings("Body Armour (INT)", listings);

    // 09_vile_robe_whittle_dextral_stack: 3S Q26% Vile Robe, T1 Flat ES + T1 %ES + Desec T2 Spirit | T1 Fire + T1 Cold + dead Poison Dur
    let meta = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 221,
        ilvl: 82,
        sockets: 3,
        actual_sockets: 3,
        quality: 26,
        actual_quality: 26,
        ..ItemMeta::default()
    };
    let root = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 79, 94, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 106, 0),
        pack_mod(0, FAM_GOOD_SPIRIT, 2, 46, 51, FLG_DESEC),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 43, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 44, 0),
        pack_mod(1, FAM_DEAD_S, 2, 76, 0, 0),
    ]);
    let (pools, _) = poe2db.build_mod_pools("Body Armour (INT)", 82);
    let pr = poe2_craft_solver::SolverPrices::test_fixture();

    // Direct 1-step exact average of Bloodvial of Eldra reveal outcomes (60% DECOMP, 20% Life-as-ES, 20% CB)
    let eldra_act = Action {
        kind: ACT_ELDRA,
        grade_perfect: false,
        target_idx: 5,
        cost_d: 0.25,
    };
    let mut p1 = Vec::new();
    let mut p2 = Vec::new();
    let mut t1 = Vec::new();
    transitions(&root, &eldra_act, &meta, &pools, &mut p1, &mut p2, &mut t1);
    let mut t2 = Vec::new();
    transitions(
        &t1[0].1,
        &Action {
            kind: ACT_UNVEIL_FM,
            grade_perfect: false,
            target_idx: -1,
            cost_d: 0.0,
        },
        &meta,
        &pools,
        &mut p1,
        &mut p2,
        &mut t2,
    );
    let exact_unveil_avg: f64 = t2
        .iter()
        .map(|&(p, s)| p * val.eval_state_checked(&s, &meta).expect("body surface").1)
        .sum();

    // Expectimax depth=1 MUST match exact_unveil_avg (within finishing cost & rounding) — NEVER jump +25d from ES Recharge eval_cache collision!
    let rep_d1 = run_expectimax_with_valuator(root, meta, &pr, &pools, &val, 1);
    let eldra_line = rep_d1
        .ranked_lines
        .iter()
        .find(|l| l.kind == "ELDRA")
        .expect("ELDRA ranked line");
    let gross_eldra_d1 = eldra_line.ev_d + eldra_line.cost_d;
    assert!(
        (gross_eldra_d1 - exact_unveil_avg).abs() < 1.5,
        "Body Eldra depth-1 gross EV ({gross_eldra_d1:.2}d) must match exact 5-outcome unveil average ({exact_unveil_avg:.2}d) without ES Recharge eval_cache collision!"
    );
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
fn wave_h_str_gloves_attack_speed_differentiation() {
    // Mirror the live `gstr_melee2_horror_2s` surface where cheapest comps have `atk_speed == 0`
    // and AR spans 350..941: keeping T1 15% Attack Speed alongside +2 Melee + Horror MUST be
    // strictly valued higher than removing T1 Attack Speed!
    let mut comps = Vec::new();
    for i in 0..8 {
        let ar = 480.0 + (i as f64) * 65.0;
        let life = if i % 2 == 0 { 140.0 } else { 40.0 };
        let res = compute_str_gloves_suffix_score(life, 20.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, false);
        comps.push(SurfaceListing {
            id: format!("m2h_{i}"),
            name: format!("Horror Mitts {i}"),
            base_type: "Vaal Mitts".into(),
            ilvl: 81,
            sockets: 2,
            has_horror: true,
            crafted: true,
            melee_skills: 2,
            max_life: life,
            atk_speed: 0.0,
            proj_es: ar,
            listed_es: ar,
            listed_ar: ar,
            eff_res_score: res,
            price_div: 30.0 + (i as f64) * 4.0,
            source_query: "gstr_melee2_horror_2s".into(),
            ..Default::default()
        });
    }
    let val = LiveSurfaceValuator::from_listings("Gloves (STR)", comps);

    // `10_gloves_str_melee2_horror_2s` (Vaal Mitts base_ar=179, T1 +180 AR, T1 96% AR, T1 +152 Life)
    let meta_str = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ar: 179,
        base_es: 0,
        base_ev: 0,
        ilvl: 78,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_with_as = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 1, 75, 180, 0),
        pack_mod(0, FAM_PCT_AR, 1, 75, 96, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 152, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 75, 15, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let st_no_as = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 1, 75, 180, 0),
        pack_mod(0, FAM_PCT_AR, 1, 75, 96, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 152, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let (_, v_with_as) = val
        .eval_state_checked(&st_with_as, &meta_str)
        .expect("2S +2 Melee + Horror + T1 AS STR Gloves must stay on live surface");
    let (_, v_no_as) = val
        .eval_state_checked(&st_no_as, &meta_str)
        .expect("2S +2 Melee + Horror + 0 AS STR Gloves must stay on live surface");
    assert!(
        v_with_as > v_no_as + 5.0,
        "Keeping T1 15% Attack Speed ({v_with_as:.2}d) must strictly beat losing AS ({v_no_as:.2}d) on Gloves (STR)"
    );
}

#[test]
fn mega_audit_bugs_2b_and_3_body_res_clamp_and_str_gloves_no_as_double_count() {
    use poe2_craft_solver::state::{FAM_DEAD_S, FAM_HYB_ES_FLAT};
    // 1. Bug #2b: Body Armour (INT) 1080 ES 3S with triple T1 Res (ResScore 139) vs 55..68d comps (med 58d)
    //    MUST NOT extrapolate to 2.5x comps (~144d); stays realistic (~70..90d).
    let mut body_comps = Vec::new();
    for (i, (es, res_sc, price)) in [
        (1055.0, 67.0, 55.0),
        (1062.0, 69.0, 55.0),
        (1078.0, 70.0, 58.0),
        (1086.0, 72.0, 65.0),
        (1098.0, 74.0, 68.0),
    ]
    .into_iter()
    .enumerate()
    {
        body_comps.push(SurfaceListing {
            id: format!("b1080_{i}"),
            name: format!("Vile Comp {i}"),
            base_type: "Vile Robe".into(),
            ilvl: 82,
            sockets: 3,
            listed_es: es,
            proj_es: es,
            ele_res: res_sc,
            eff_res_score: res_sc,
            price_div: price,
            source_query: "b3_es1050".into(),
            ..Default::default()
        });
    }
    let body_val = LiveSurfaceValuator::from_listings("Body Armour (INT)", body_comps);
    let body_meta = ItemMeta {
        slot_id: SLOT_BODY,
        base_es: 171,
        ilvl: 82,
        sockets: 3,
        actual_sockets: 3,
        quality: 25,
        actual_quality: 25,
        ..ItemMeta::default()
    };
    let c4_state = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 79, 93, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 104, 0),
        pack_mod(0, FAM_HYB_ES_FLAT, 1, 78, 39, 0),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 78, 26, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 77, 44, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 77, 43, 0),
    ]);
    let (_, c4_fair) = body_val
        .eval_state_checked(&c4_state, &body_meta)
        .expect("C4 1080 ES 3S Vile Robe must stay on live surface");
    assert!(
        (65.0..=92.0).contains(&c4_fair),
        "C4 1080 ES 3S Vile Robe vs 55-68d comps must price realistically (65..92d), got {c4_fair:.2}d"
    );

    // 2. Bug #3a: `gstr_melee2_as` query MUST require sockets>=2, ilvl>=75, and <=4 stat filters
    let gstr_specs = gloves_str_query_specs();
    let gstr_as = gstr_specs
        .iter()
        .find(|s| s.tag == "gstr_melee2_as")
        .expect("gstr_melee2_as spec");
    assert!(
        gstr_as.body["query"]["filters"]["equipment_filters"]["filters"]["rune_sockets"]["min"]
            .as_u64()
            .is_some_and(|v| v >= 2),
        "gstr_melee2_as must require sockets >= 2"
    );
    assert!(
        gstr_as.body["query"]["filters"]["misc_filters"]["filters"]["ilvl"]["min"]
            .as_u64()
            .is_some_and(|v| v >= 75),
        "gstr_melee2_as must require ilvl >= 75"
    );
    let gstr_as_stat_cnt: usize = gstr_as.body["query"]["stats"]
        .as_array()
        .map(|gs| gs.iter().map(|g| g["filters"].as_array().map_or(0, |f| f.len())).sum())
        .unwrap_or(0);
    assert!(
        gstr_as_stat_cnt <= 4,
        "gstr_melee2_as must stay <= 4 unauth stat filters, got {gstr_as_stat_cnt}"
    );

    // 3. Bug #3b: `compute_str_gloves_suffix_score` must NOT double-count `atk_speed`,
    //    and D1 Horror-miss brick (2S no-Melee + Horror vs 2.0d med comps) + D1 As-Is (vs 8-10d comps)
    //    must both price realistically without 10x / 3x extrapolation!
    let sc0 = compute_str_gloves_suffix_score(152.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, false);
    let sc15 = compute_str_gloves_suffix_score(152.0, 0.0, 0.0, 0.0, 0.0, 15.0, 0.0, 0.0, false);
    assert!(
        (sc0 - sc15).abs() < 1e-9,
        "Gloves (STR) eff_res must NOT include atk_speed (already modeled by as_mult): sc0={sc0}, sc15={sc15}"
    );

    let mut gstr_comps = Vec::new();
    for (i, (ar, res_sc, price)) in [
        (401.0, 6.0, 8.0),
        (449.0, 44.0, 10.0),
        (490.0, 15.0, 8.0),
        (491.0, 40.0, 8.0),
        (527.0, 13.0, 10.0),
        (740.0, 35.0, 12.0),
    ]
    .into_iter()
    .enumerate()
    {
        gstr_comps.push(SurfaceListing {
            id: format!("m2_{i}"),
            name: format!("Melee Mitts {i}"),
            base_type: "Vaal Mitts".into(),
            ilvl: 82,
            sockets: 2,
            melee_skills: 2,
            has_horror: false,
            proj_es: ar,
            listed_es: ar,
            listed_ar: ar,
            eff_res_score: res_sc,
            price_div: price,
            source_query: "gstr_melee2_2s".into(),
            ..Default::default()
        });
    }
    for (i, (ar, res_sc, price)) in [
        (515.0, 36.0, 1.0),
        (522.0, 20.0, 1.5),
        (563.0, 0.0, 2.0),
        (622.0, 88.0, 2.5),
        (683.0, 23.0, 4.0),
        (760.0, 30.0, 3.5),
    ]
    .into_iter()
    .enumerate()
    {
        gstr_comps.push(SurfaceListing {
            id: format!("m0h_{i}"),
            name: format!("Horror Brick {i}"),
            base_type: "Vaal Mitts".into(),
            ilvl: 82,
            sockets: 2,
            melee_skills: 0,
            has_horror: true,
            crafted: true,
            proj_es: ar,
            listed_es: ar,
            listed_ar: ar,
            eff_res_score: res_sc,
            price_div: price,
            source_query: "gstr_horror_2s".into(),
            ..Default::default()
        });
    }
    let gstr_val = LiveSurfaceValuator::from_listings("Gloves (STR)", gstr_comps);
    let d1_meta = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ar: 179,
        base_es: 0,
        base_ev: 0,
        ilvl: 80,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let d1_as_is = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 1, 75, 180, 0),
        pack_mod(0, FAM_PCT_AR, 1, 75, 96, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 152, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 75, 15, 0),
        pack_mod(1, FAM_DEAD_S, 2, 60, 8, 0),
    ]);
    let d1_brick = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 1, 75, 180, 0),
        pack_mod(0, FAM_PCT_AR, 1, 75, 96, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 152, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 75, 15, 0),
        pack_mod(1, FAM_DEAD_S, 2, 60, 8, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let (_, as_is_fair) = gstr_val
        .eval_state_checked(&d1_as_is, &d1_meta)
        .expect("D1 As-Is on live surface");
    let (_, brick_fair) = gstr_val
        .eval_state_checked(&d1_brick, &d1_meta)
        .expect("D1 Horror-miss brick on live surface");
    assert!(
        (10.0..=17.5).contains(&as_is_fair),
        "D1 As-Is vs 8-10d comps must price realistically (10..17.5d), got {as_is_fair:.2}d"
    );
    assert!(
        (1.5..=5.5).contains(&brick_fair),
        "D1 Horror-miss brick vs 2.0d med comps must price realistically (1.5..5.5d, NOT 20.7d!), got {brick_fair:.2}d"
    );
}

#[test]
fn astrids_creativity_drops_2s_tempest_nails_from_2s_horror_to_1s_stratum() {
    let mk_glove = |id: &str, socks: u8, has_horror: bool, es: f64, res: f64, price: f64| {
        SurfaceListing {
            id: id.into(),
            name: format!("Glove {id}"),
            base_type: "Vaal Gloves".into(),
            ilvl: 82,
            sockets: socks,
            has_horror,
            crafted: has_horror,
            listed_es: es,
            proj_es: es,
            ele_res: res,
            eff_res_score: res,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.1}d"),
            key_stats: format!("{socks}S · {es:.0} ES"),
            source_query: format!("g_{socks}s_h{}", u8::from(has_horror)),
            ..Default::default()
        }
    };

    // Realistic Gloves (INT) surface:
    // - 2S Horror at 270..340 ES sells for 20..30d
    // - 1S Horror & 1S No-Horror at 220..300 ES sells for 1.5..2.8d
    let mut comps = Vec::new();
    for (i, (es, price)) in [
        (270.0, 20.0),
        (290.0, 23.0),
        (310.0, 26.0),
        (330.0, 29.0),
        (345.0, 32.0),
    ]
    .into_iter()
    .enumerate()
    {
        comps.push(mk_glove(&format!("s2h_{i}"), 2, true, es, 60.0, price));
    }
    for (i, (es, price)) in [
        (220.0, 1.5),
        (240.0, 1.8),
        (260.0, 2.1),
        (280.0, 2.5),
        (300.0, 2.8),
    ]
    .into_iter()
    .enumerate()
    {
        comps.push(mk_glove(&format!("s1h_{i}"), 1, true, es, 60.0, price));
        comps.push(mk_glove(&format!("s1n_{i}"), 1, false, es, 60.0, price * 0.95));
    }

    let val = LiveSurfaceValuator::from_listings("Gloves (INT)", comps);
    let meta_2s = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_es: 62,
        ilvl: 82,
        sockets: 2,
        actual_sockets: 2,
        quality: 20,
        actual_quality: 20,
        ..ItemMeta::default()
    };

    // 2S Tempest Nails after Greater Essence of Enhancement (Crafted) -> Astrid's Creativity -> Horror:
    // Astrid's consumes 1 socket permanently (2S -> 1S effective Iron Rune socket)!
    let st_2s_horror = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 78, 48, 0),
        pack_mod(0, FAM_PCT_ES, 3, 55, 72, FLG_CRAFTED),
        pack_mod(1, FAM_GOOD_RES, 1, 75, 42, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let st_astrid_horror = st_2s_horror.with_astrid_socketed();
    assert_eq!(st_astrid_horror.eff_astrids_rune_sockets(&meta_2s), 1);

    let stats_2s = LiveSurfaceValuator::extract_state_stats(&st_2s_horror, &meta_2s);
    let stats_astrid = LiveSurfaceValuator::extract_state_stats(&st_astrid_horror, &meta_2s);
    assert_eq!(stats_2s.eff_sockets, 2);
    assert_eq!(
        stats_astrid.eff_sockets, 1,
        "Astrid's Creativity on 2S gloves must drop eff_sockets from 2 -> 1"
    );

    let (_, fair_2s) = val
        .eval_state_checked(&st_2s_horror, &meta_2s)
        .expect("true 2S Horror eval");
    let (_, fair_astrid) = val
        .eval_state_checked(&st_astrid_horror, &meta_2s)
        .expect("Astrid 2S->1S Horror eval");
    assert!(
        fair_2s >= 18.0,
        "true 2S Horror gloves should score in 2S Horror stratum (~20-30d), got {fair_2s:.2}d"
    );
    assert!(
        fair_astrid <= 3.5,
        "Astrid's Creativity -> Horror on 2S Tempest Nails MUST drop into 1S stratum (~2d), NOT 2S Horror (20-30d)! got {fair_astrid:.2}d"
    );

    let astrid_comps = val.matching_comps(&st_astrid_horror, &meta_2s, 5);
    assert!(!astrid_comps.is_empty());
    assert!(
        astrid_comps.iter().all(|c| c.sockets == 1),
        "matching_comps after Astrid's Creativity must return 1S comps, got: {:?}",
        astrid_comps
            .iter()
            .map(|c| (c.sockets, c.price_div))
            .collect::<Vec<_>>()
    );
}

#[test]
fn unified_search_sliding_windows_min_spacing_429_persistence_and_multi_rule_fallback() {
    use crate::live_comps::load_trade2_rate_limit;

    // 1. Backwards-compatible deserialization of legacy trade2_rate_limit.json (missing recent_search_epochs_ms)
    let legacy: Trade2RateLimitState = serde_json::from_str(
        r#"{"next_allowed_epoch_ms":1234,"retry_after_epoch_ms":5678,"recent_fetch_epochs_ms":[100]}"#,
    )
    .expect("legacy trade2_rate_limit.json must deserialize cleanly");
    assert_eq!(legacy.next_allowed_epoch_ms, 1234);
    assert_eq!(legacy.retry_after_epoch_ms, 5678);
    assert!(legacy.recent_search_epochs_ms.is_empty());
    assert_eq!(legacy.recent_fetch_epochs_ms, vec![100]);

    // 2. Pure search sliding-window planner enforces >= 4.5s spacing, <= 3/12s, <= 9/65s, <= 30/310s
    let base_now = 1_800_000_000_000u64;

    // 2a. Minimum 4.5s spacing after a single recent search
    let mut rl_space = Trade2RateLimitState {
        recent_search_epochs_ms: vec![base_now - 1_000],
        ..Default::default()
    };
    let (w_space, _) = plan_search_slot_at(&mut rl_space, base_now, SEARCH_MIN_PACE_MS);
    assert_eq!(
        w_space,
        SEARCH_MIN_PACE_MS - 1_000,
        "must enforce >= 4,500ms spacing between any two Trade2 searches"
    );

    // 2b. Short window: 3 searches within last 12s -> 4th must wait until oldest expires (>12s)
    let mut rl_short = Trade2RateLimitState {
        recent_search_epochs_ms: vec![base_now - 10_000, base_now - 6_000, base_now - 2_000],
        ..Default::default()
    };
    let (w_short, _) = plan_search_slot_at(&mut rl_short, base_now, 0);
    assert!(
        w_short >= 2_250,
        "4th search in 12s must wait for oldest (now-10s) to exit 12s window, got {w_short}ms"
    );

    // 2c. Medium window: 9 searches within last 65s -> 10th must wait for oldest to exit 65s window
    let mut rl_mid = Trade2RateLimitState {
        recent_search_epochs_ms: (0..SEARCH_MID_MAX_HITS)
            .map(|i| base_now - 60_000 + (i as u64) * 5_000)
            .collect(),
        ..Default::default()
    };
    let (w_mid, _) = plan_search_slot_at(&mut rl_mid, base_now, SEARCH_MIN_PACE_MS);
    assert!(
        w_mid >= 5_250,
        "10th search in 65s must wait for oldest (now-60s) to exit 65s window, got {w_mid}ms"
    );

    // 2d. Long window: 30 searches within last 310s -> 31st must wait for oldest to exit 310s window
    let mut rl_long = Trade2RateLimitState {
        recent_search_epochs_ms: (0..SEARCH_LONG_MAX_HITS)
            .map(|i| base_now - 290_000 + (i as u64) * 8_000)
            .collect(),
        ..Default::default()
    };
    let (w_long, _) = plan_search_slot_at(&mut rl_long, base_now, SEARCH_MIN_PACE_MS);
    assert!(
        w_long >= 20_250,
        "31st search in 310s must wait for oldest (now-290s) to exit 310s window, got {w_long}ms"
    );

    // 3. Multi-rule header parsing (`x-rate-limit-rules: ip,account`) AND fallback when omitted!
    let mut hdrs_both = HashMap::new();
    hdrs_both.insert("x-rate-limit-ip", "5:10:60,15:60:120");
    hdrs_both.insert("x-rate-limit-ip-state", "1:10:0,2:60:0");
    hdrs_both.insert("x-rate-limit-account", "10:60:120");
    hdrs_both.insert("x-rate-limit-account-state", "9:60:0");
    let (_, pace_explicit) =
        parse_rate_limit_header_pairs(Some("ip,account"), None, |k| hdrs_both.get(k).copied());
    assert!(
        pace_explicit >= 60_000,
        "explicit ip,account must honor saturated account 60s window, got {pace_explicit}ms"
    );
    let (_, pace_omitted) =
        parse_rate_limit_header_pairs(None, None, |k| hdrs_both.get(k).copied());
    assert!(
        pace_omitted >= 60_000,
        "missing x-rate-limit-rules must fall back to BOTH ip and account rules, got {pace_omitted}ms"
    );

    // 4. `record_response_headers` on 429 persists `retry_after_epoch_ms` with +5s safety margin
    //    and blocks subsequent search & fetch callers immediately without issuing HTTP!
    let dir = wave_b2_temp_dir("unified_429");
    let rl_path = dir.join("trade2_rate_limit.json");
    let mut hmap = ureq::http::HeaderMap::new();
    hmap.insert("retry-after", "600".parse().unwrap());
    hmap.insert("x-rate-limit-rules", "ip,account".parse().unwrap());
    hmap.insert("x-rate-limit-ip", "5:10:60,15:60:120,60:300:600".parse().unwrap());
    hmap.insert("x-rate-limit-ip-state", "5:10:600,15:60:600,60:300:600".parse().unwrap());

    let (ra, _) = record_response_headers(&rl_path, &hmap, true);
    assert_eq!(ra, Some(600));

    let rem = remaining_cooldown_secs(&rl_path);
    assert!(
        (603..=606).contains(&rem),
        "429 Retry-After: 600 must persist with +5s safety margin (~605s), got {rem}s"
    );
    assert_eq!(format_cooldown_duration(605), "10m 5s");
    assert_eq!(format_cooldown_duration(42), "42s");

    let t0 = Instant::now();
    let search_err = wait_for_search_rate_limit_with_max(&rl_path, 30_000)
        .expect_err("active 605s 429 cooldown must immediately reject search caller");
    assert!(
        search_err.to_string().contains("429 cooldown"),
        "unexpected search err: {search_err}"
    );
    let fetch_err = wait_for_fetch_rate_limit_with_max(&rl_path, FETCH_MIN_PACE_MS, 30_000)
        .expect_err("active 605s 429 cooldown must immediately reject fetch caller");
    assert!(
        fetch_err.to_string().contains("429 cooldown"),
        "unexpected fetch err: {fetch_err}"
    );
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "429 cooldown rejection must be immediate (zero sleep), took {:?}",
        t0.elapsed()
    );

    // Verify search call records its slot into `recent_search_epochs_ms` on clean state
    let clean_path = dir.join("clean_rl.json");
    let w = wait_for_search_rate_limit_with_max(&clean_path, 1_000)
        .expect("first clean search succeeds immediately");
    assert_eq!(w, 0);
    let st_after = load_trade2_rate_limit(&clean_path);
    assert_eq!(st_after.recent_search_epochs_ms.len(), 1);
    assert!(
        st_after.next_allowed_epoch_ms >= st_after.recent_search_epochs_ms[0] + SEARCH_MIN_PACE_MS,
        "first search must reserve >= 4,500ms next_allowed spacing for cross-process callers"
    );
    let second_err = wait_for_search_rate_limit_with_max(&clean_path, 1_000)
        .expect_err("immediate second search with max_wait=1s must fail because >= 4.5s spacing is reserved");
    assert!(
        second_err.to_string().contains("cooldown"),
        "unexpected second err: {second_err}"
    );

    let _ = fs::remove_dir_all(&dir);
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
fn multi_hour_rate_limit_windows_cap_near_limit_pace_while_honoring_penalties() {
    // Regression: GGG's `trade-history` (15:10800:3600) and `trade-search` (600:21600:3600) carry
    // multi-hour windows (3h / 6h). When `used + 1 >= max_hits` WITHOUT an active penalty, capping
    // near-limit pace to <= 600s avoids falsely locking out for 3-6 hours, while explicit
    // `active_penalty_s` / `Retry-After` and short/mid 60s/300s windows are still honored in full.
    let mut hdrs_3h_near = HashMap::new();
    hdrs_3h_near.insert("x-rate-limit-account", "5:60:60,10:600:120,15:10800:3600");
    hdrs_3h_near.insert("x-rate-limit-account-state", "1:60:0,2:600:0,14:10800:0");
    let (_, pace_near) =
        parse_rate_limit_header_pairs(Some("account"), None, |k| hdrs_3h_near.get(k).copied());
    assert_eq!(
        pace_near, 600_000,
        "14/15 on 10800s window must cap near-limit pace at 600s (not 10800s = 3h), got {pace_near}ms"
    );

    let mut hdrs_3h_penalty = HashMap::new();
    hdrs_3h_penalty.insert("x-rate-limit-account", "15:10800:3600");
    hdrs_3h_penalty.insert("x-rate-limit-account-state", "16:10800:3600");
    let (ra_pen, pace_pen) = parse_rate_limit_header_pairs(
        Some("account"),
        Some("3600"),
        |k| hdrs_3h_penalty.get(k).copied(),
    );
    assert_eq!(ra_pen, Some(3600));
    assert_eq!(
        pace_pen, 3_600_000,
        "explicit active penalty (3600s) must still be honored in full, got {pace_pen}ms"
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
fn perf_regression_hot_loop_eval_zero_string_allocs_and_10k_ring_leaves_fast() {
    // 1. Structural static guard: NO `eval_*` hot-loop evaluator in `slot_eval.rs` may allocate
    //    heap Strings or per-leaf Vecs via `.to_ascii_lowercase()`, `.to_lowercase()`,
    //    `.minion_mod_count()`, `.has_minion_ring_mod()`, `.has_minion_belt_mod()`,
    //    `Vec::with_capacity(`, or `.to_vec(`!
    //    (Previously caused ~3.5M String allocs + per-leaf Vec allocs and multi-second Ring solves.)
    let src = include_str!("slot_eval.rs");
    let eval_start = src
        .find("fn eval_in_stratum(")
        .expect("locate first eval_*_stratum in slot_eval.rs");
    let eval_end = src
        .find("pub fn matching_comps(")
        .expect("locate matching_comps boundary in slot_eval.rs");
    let hot_region = &src[eval_start..eval_end];
    for forbidden in [
        ".to_ascii_lowercase(",
        ".to_lowercase(",
        ".minion_mod_count(",
        ".has_minion_ring_mod(",
        ".has_minion_belt_mod(",
        "Vec::with_capacity(",
        ".to_vec(",
    ] {
        assert!(
            !hot_region.contains(forbidden),
            "PERF REGRESSION: `slot_eval.rs` hot-loop eval_* region must NOT call `{forbidden}` — precompute per-listing metadata in `from_surface` or use stack TopK64!"
        );
    }

    // 2. End-to-end release-mode latency budget: 10,000 Ring leaf evaluations over a 200-listing
    //    Minion Ring surface MUST stay strictly under 100ms (< 10 us/leaf, down from ~250us/leaf).
    let listings: Vec<SurfaceListing> = (0..200)
        .map(|i| SurfaceListing {
            id: format!("perf_rg_{i}"),
            name: format!("Perf Ring {i}"),
            base_type: if i % 5 == 0 {
                "Gold Ring".into()
            } else {
                "Ruby Ring".into()
            },
            ilvl: 80,
            minion_score: 120.0 + (i % 100) as f64,
            minion_crit_chance: 25.0 + (i % 20) as f64,
            minion_crit_damage: 18.0 + (i % 12) as f64,
            minion_dmg: if i % 3 == 0 { 22.0 + (i % 6) as f64 } else { 0.0 },
            minion_speed: if i % 4 == 0 { 7.0 + (i % 4) as f64 } else { 0.0 },
            minion_life: if i % 3 == 1 { 18.0 + (i % 8) as f64 } else { 0.0 },
            ele_res: 20.0 + (i % 40) as f64,
            rarity: (i % 20) as f64,
            proj_es: 130.0 + (i % 120) as f64,
            eff_res_score: 150.0 + (i % 120) as f64,
            price_div: 0.2 + (i % 30) as f64 * 0.5,
            source_query: "rg_minion_crit".into(),
            key_stats: "i80 · Minions have 35% increased Critical Hit Chance · Minions have 24% increased Critical Damage Bonus".into(),
            ..Default::default()
        })
        .collect();
    let val = LiveSurfaceValuator::from_listings("Ring", listings);
    let st = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_RARITY, 1, 47, 16, 0),
        pack_mod(1, FAM_CRIT_CHANCE, 1, 76, 7, 0),
        pack_mod(1, FAM_CRIT_MULTI, 1, 78, 5, 0),
        pack_mod(1, FAM_GOOD_RES, 4, 40, 28, 0),
    ]);
    let meta = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 80,
        ..ItemMeta::default()
    };

    let t0 = Instant::now();
    let mut acc = 0.0f64;
    for _ in 0..10_000 {
        if let Some((fast, fair)) = val.eval_state_checked(&st, &meta) {
            acc += fast + fair;
        }
    }
    let elapsed = t0.elapsed();
    assert!(acc > 0.0, "perf benchmark must produce finite non-zero valuations");
    #[cfg(not(debug_assertions))]
    assert!(
        elapsed < Duration::from_millis(100),
        "PERF REGRESSION: 10,000 Ring leaf evals over 200 comps took {:?} (budget < 100ms = 10us/leaf)",
        elapsed
    );
    #[cfg(debug_assertions)]
    assert!(
        elapsed < Duration::from_secs(5),
        "PERF REGRESSION (debug): 10,000 Ring leaf evals took {:?}",
        elapsed
    );
}

#[test]
fn perf_regression_multi_slot_10k_leaf_budgets_and_end_to_end_solves() {
    use poe2_craft_solver::state::{
        FAM_FLAT_ES, FAM_GOOD_INT, FAM_GOOD_RES_T1, FAM_GOOD_SPIRIT, FAM_HORROR, FAM_MINION,
        FAM_MS, FAM_PCT_ES, FAM_SPELL_LVL, FLG_CRAFTED, SCEPTRE_TIER_RATTLING, SLOT_AMULET,
        SLOT_BODY, SLOT_BOOTS, SLOT_FOCUS, SLOT_GLOVES, SLOT_HELMET, SLOT_SCEPTRE,
    };

    // 1. Multi-slot 10,000-leaf latency budgets across 8 major slots in release mode.
    let bench_slot = |label: &str,
                      val: &LiveSurfaceValuator,
                      st: &CraftState,
                      meta: &ItemMeta,
                      release_budget_ms: u64| {
        let t0 = Instant::now();
        let mut acc = 0.0f64;
        for _ in 0..10_000 {
            if let Some((f, m)) = val.eval_state_checked(st, meta) {
                acc += f + m;
            }
        }
        let elapsed = t0.elapsed();
        assert!(acc > 0.0, "{label} must return finite non-zero valuation");
        #[cfg(not(debug_assertions))]
        assert!(
            elapsed < Duration::from_millis(release_budget_ms),
            "PERF REGRESSION [{label}]: 10,000 leaf evals took {:?} (budget < {release_budget_ms}ms)",
            elapsed
        );
        #[cfg(debug_assertions)]
        let _ = (elapsed, release_budget_ms);
    };

    // Boots (INT)
    let val_boots = LiveSurfaceValuator::from_listings(
        "Boots (INT)",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("pb_{i}"),
                base_type: "Sekhema Sandals".into(),
                ilvl: 82,
                sockets: 2,
                ms: 35,
                has_horror: true,
                proj_es: 180.0 + (i % 100) as f64,
                eff_res_score: 40.0 + (i % 80) as f64,
                price_div: 4.0 + (i % 25) as f64 * 0.8,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Boots (INT)",
        &val_boots,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(0, FAM_FLAT_ES, 1, 75, 45, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_BOOTS,
            base_es: 62,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        },
        60,
    );

    // Gloves (INT)
    let val_gloves = LiveSurfaceValuator::from_listings(
        "Gloves (INT)",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("pg_{i}"),
                base_type: "Sirenscale Gloves".into(),
                ilvl: 82,
                sockets: 2,
                has_horror: true,
                proj_es: 220.0 + (i % 120) as f64,
                eff_res_score: 40.0 + (i % 80) as f64,
                price_div: 5.0 + (i % 25) as f64 * 0.9,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Gloves (INT)",
        &val_gloves,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 75, 55, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_GLOVES,
            base_es: 54,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        },
        60,
    );

    // Body Armour (INT)
    let val_body = LiveSurfaceValuator::from_listings(
        "Body Armour (INT)",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("pbd_{i}"),
                base_type: "Vile Robe".into(),
                ilvl: 82,
                sockets: 3,
                quality: 26,
                proj_es: 780.0 + (i % 180) as f64,
                eff_res_score: 40.0 + (i % 80) as f64,
                price_div: 12.0 + (i % 30) as f64 * 1.2,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Body Armour (INT)",
        &val_body,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 75, 110, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_BODY,
            base_es: 221,
            ilvl: 82,
            sockets: 3,
            quality: 26,
            actual_quality: 26,
            ..ItemMeta::default()
        },
        60,
    );

    // Helmet (INT)
    let val_helm = LiveSurfaceValuator::from_listings(
        "Helmet (INT)",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("ph_{i}"),
                base_type: "Ancestral Tiara".into(),
                ilvl: 82,
                sockets: 2,
                minion_skills: 2,
                proj_es: 340.0 + (i % 140) as f64,
                eff_res_score: 35.0 + (i % 70) as f64,
                price_div: 4.0 + (i % 25) as f64 * 0.7,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Helmet (INT)",
        &val_helm,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 75, 70, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
            pack_mod(1, FAM_MINION, 1, 41, 2, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_HELMET,
            base_es: 109,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        },
        60,
    );

    // Amulet
    let val_amulet = LiveSurfaceValuator::from_listings(
        "Amulet",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("pa_{i}"),
                base_type: "Solar Amulet".into(),
                ilvl: 82,
                minion_skills: 3,
                spirit: 40.0 + (i % 25) as f64,
                proj_es: 40.0 + (i % 25) as f64,
                eff_res_score: 60.0 + (i % 80) as f64,
                price_div: 8.0 + (i % 25) as f64 * 1.1,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Amulet",
        &val_amulet,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 48, 0),
            pack_mod(1, FAM_MINION, 1, 75, 3, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 82,
            quality: 20,
            ..ItemMeta::default()
        },
        60,
    );

    // Focus
    let val_focus = LiveSurfaceValuator::from_listings(
        "Focus",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("pf_{i}"),
                base_type: "Tasalian Focus".into(),
                ilvl: 82,
                spell_skills: 2,
                proj_es: 280.0 + (i % 140) as f64,
                eff_res_score: 50.0 + (i % 80) as f64,
                price_div: 4.0 + (i % 20) as f64 * 0.8,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Focus",
        &val_focus,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 75, 70, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 90, 0),
            pack_mod(1, FAM_SPELL_LVL, 1, 75, 2, 0),
            pack_mod(1, FAM_GOOD_INT, 1, 75, 30, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_FOCUS,
            base_es: 112,
            ilvl: 82,
            sockets: 1,
            quality: 20,
            ..ItemMeta::default()
        },
        60,
    );

    // Sceptre
    let val_sceptre = LiveSurfaceValuator::from_listings(
        "Sceptre",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("ps_{i}"),
                base_type: "Rattling Sceptre".into(),
                ilvl: 82,
                minion_skills: 4,
                spirit: 135.0 + (i % 50) as f64,
                proj_es: 135.0 + (i % 50) as f64,
                eff_res_score: 30.0 + (i % 60) as f64,
                price_div: 6.0 + (i % 20) as f64 * 1.0,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Sceptre",
        &val_sceptre,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_MINION, 1, 78, 4, 0),
            pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 45, 0),
            pack_mod(1, FAM_GOOD_INT, 1, 75, 28, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_SCEPTRE,
            ilvl: 82,
            sockets: 1,
            quality: 20,
            sceptre_base_tier: SCEPTRE_TIER_RATTLING,
            ..ItemMeta::default()
        },
        60,
    );

    // 2. End-to-end depth-3 Expectimax solve latency budget on 2S ES Gloves & 2-open-affix Ring.
    let gloves_txt = concat!(
        "Item Class: Gloves\n",
        "Rarity: Rare\n",
        "Gloom Grip\n",
        "Sirenscale Gloves\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Energy Shield: 245 (augmented)\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Dazzling\" (Tier: 1) }\n",
        "+54(49-56) to maximum Energy Shield\n",
        "{ Prefix Modifier \"Unassailable\" (Tier: 1) }\n",
        "96(92-100)% increased Energy Shield\n",
        "{ Suffix Modifier \"of Tzteosh\" (Tier: 1) }\n",
        "+42(41-45)% to Fire Resistance\n",
    );
    let mut eng = poe2_craft_solver::CraftSolverEngine::load_optional(None, None);
    eng.set_prices(poe2_craft_solver::SolverPrices::test_fixture());
    let t_gloves = Instant::now();
    let rep_g = eng
        .solve_item_with_valuator(gloves_txt, 3, &val_gloves)
        .expect("solve 2S ES gloves");
    let gloves_elapsed = t_gloves.elapsed();
    assert!(!rep_g.ranked_lines.is_empty());
    #[cfg(not(debug_assertions))]
    assert!(
        gloves_elapsed < Duration::from_millis(500),
        "PERF REGRESSION: depth-3 2S ES Gloves solve took {:?} (budget < 500ms)",
        gloves_elapsed
    );
    #[cfg(debug_assertions)]
    let _ = gloves_elapsed;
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
          {"name": "Essence of the Breach", "side": "prefix", "family": "MaximumQuality", "ilvl": 1, "str": "+20% to Maximum Quality"}
        ],
        "desecrated_prefix": [
          {"family": "AmanamuMinionDamage", "lord": "Amanamu", "tiers": [
            {"ilvl": 65, "weight": 500, "weight_known": false, "str": "Minions deal (15—25)% increased Damage if you've Hit Recently", "name": "Amanamu's"}
          ]}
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
