//! Live surface unit & regression tests for Armour and Offhand slots
//! (Boots, Gloves INT/STR/Hybrid, Helmet, Focus, Body Armour).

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

    assert_eq!(SUPPORTED_SURFACE_SLOTS.len(), 25);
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
    // 1. Unobserved +1 Minion MUST stay grounded near m==0 (NO fake 0.25*m2 blend AND NO
    //    GBDT escape to 3.09d on 1S Ancestral Tiara!).
    let (_, m1_fair) = val
        .eval_state_checked(&st_m1, &meta_2s)
        .expect("+1 Minion Helmet must stay grounded on Live Surface near m==0");
    assert!(
        m1_fair <= 0.40,
        "unobserved +1 Minion Helmet MUST stay near m==0 (<= 0.40d), never blend 0.25*m2 or escape to GBDT, got {m1_fair:.2}d"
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
    let (_, bricked_fair) = val
        .eval_state_checked(&st_bricked, &meta_enlightened)
        .expect("bricked 450 ES 3S Enlightened Robe must stay grounded via lower-OOD decay");
    assert!(
        bricked_fair <= 1.25,
        "bricked 450 ES 3S Enlightened Robe must decay steeply below 940 ES 22d floor (<= 1.25d), got {bricked_fair:.2}d"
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
fn gloves_hybrid_surfaces_supported_and_generate_exact_equipment_filters() {
    assert_eq!(SUPPORTED_SURFACE_SLOTS.len(), 25);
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
    assert_eq!(dex_specs.len(), 8);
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
        assert!(
            eq["es"]["min"].as_u64().unwrap_or(0) >= 1,
            "Gloves (DEX/INT) query {} must require es.min>=1 so pure-DEX gloves never pollute it",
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
fn hybrid_melee_gloves_and_eves_boots_surfaces_queries_parsing_and_valuation() {
    // 1. All 3 hybrid discovery lanes are registered & query-legal (<=4 stat filters)
    for slot in ["Gloves (DEX/INT)", "Gloves (STR/DEX)", "Boots (DEX/INT)"] {
        assert!(SUPPORTED_SURFACE_SLOTS.contains(&slot), "missing slot {slot}");
        assert!(is_live_surface_supported(slot));
    }

    // Gloves (STR/DEX) specs: ar>=1, ev>=1, es==0
    let sd_specs = gloves_str_dex_query_specs();
    assert_eq!(sd_specs.len(), 6);
    for s in &sd_specs {
        let eq = &s.body["query"]["filters"]["equipment_filters"]["filters"];
        assert!(eq["ar"]["min"].as_u64().unwrap_or(0) >= 1);
        assert!(eq["ev"]["min"].as_u64().unwrap_or(0) >= 1);
        assert_eq!(eq["es"]["max"].as_u64(), Some(0));
    }

    // Boots (DEX/INT) specs: ev>=1, es>=1, ar==0
    let bdi_specs = boots_dex_int_query_specs();
    assert_eq!(bdi_specs.len(), 6);
    for s in &bdi_specs {
        let eq = &s.body["query"]["filters"]["equipment_filters"]["filters"];
        assert!(eq["ev"]["min"].as_u64().unwrap_or(0) >= 1);
        assert!(eq["es"]["min"].as_u64().unwrap_or(0) >= 1);
        assert_eq!(eq["ar"]["max"].as_u64(), Some(0));
    }

    // 2. Gloves (STR/DEX) parsing: projects AR+EV symmetrically and rejects pure-STR/AR+ES leaks
    let cultist_json = serde_json::json!({
        "id": "sd1",
        "item": {
            "name": "Woe Grips",
            "baseType": "Cultist Gauntlets",
            "ilvl": 82,
            "corrupted": false,
            "sockets": [{"group": 0}, {"group": 1}],
            "extended": { "ar": 195, "ev": 195 },
            "explicitMods": [
                "80% increased Armour and Evasion",
                "+85 to maximum Life",
                "+2 to Level of all Melee Skills",
                "12% increased Attack Speed"
            ],
            "craftedMods": ["60% increased effect of Socketed Augments"]
        },
        "listing": { "indexed": "2026-12-24T12:00:00Z", "price": { "amount": 32.0, "currency": "divine" } }
    });
    let sl_sd = parse_trade2_surface_entry(&cultist_json, 24.0, 298.0, "gstrdex_melee2_horror_2s")
        .expect("parse Cultist Gauntlets");
    assert_eq!(sl_sd.melee_skills, 2);
    assert!(sl_sd.has_horror);
    assert!(sl_sd.proj_es >= 350.0, "expected projected AR+EV >= 350, got {}", sl_sd.proj_es);

    let pure_str_leak = serde_json::json!({
        "id": "sd_leak",
        "item": {
            "name": "Leak Mitts",
            "baseType": "Massive Mitts",
            "ilvl": 82,
            "extended": { "ar": 350 },
            "explicitMods": ["+2 to Level of all Melee Skills"]
        },
        "listing": { "indexed": "2026-12-24T12:00:00Z", "price": { "amount": 5.0, "currency": "divine" } }
    });
    assert!(parse_trade2_surface_entry(&pure_str_leak, 24.0, 298.0, "gstrdex_melee2_horror_2s").is_none());

    // Valuation for Gloves (STR/DEX): +2 Melee + Horror strictly beats +0 Melee + Horror
    let mut sd_comps = Vec::new();
    for i in 0..4 {
        let mut c = sl_sd.clone();
        c.id = format!("sd_m2h_{i}");
        c.proj_es = 440.0 + (i as f64) * 30.0;
        c.price_div = 28.0 + (i as f64) * 6.0;
        sd_comps.push(c);
    }
    for i in 0..4 {
        let mut c = sl_sd.clone();
        c.id = format!("sd_m0h_{i}");
        c.melee_skills = 0;
        c.proj_es = 440.0 + (i as f64) * 30.0;
        c.price_div = 3.0 + (i as f64) * 0.5;
        c.source_query = "gstrdex_horror_2s".into();
        sd_comps.push(c);
    }
    let val_sd = LiveSurfaceValuator::from_listings("Gloves (STR/DEX)", sd_comps);
    let meta_sd = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ar: 80,
        base_ev: 80,
        base_es: 0,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    assert!(val_sd.covers_item(&meta_sd));
    let st_sd_m2_h = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_AR_EV, 1, 75, 80, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 85, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 75, 12, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let st_sd_m0_h = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_AR_EV, 1, 75, 80, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 85, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 75, 12, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let (_, fair_sd_m2) = val_sd.eval_state_checked(&st_sd_m2_h, &meta_sd).unwrap();
    let (_, fair_sd_m0) = val_sd.eval_state_checked(&st_sd_m0_h, &meta_sd).unwrap();
    assert!(
        fair_sd_m2 >= 24.0 && fair_sd_m2 > fair_sd_m0 * 4.0,
        "Gloves (STR/DEX) +2 Melee + Horror must value >=24d vs +0 Melee ({fair_sd_m2:.2}d vs {fair_sd_m0:.2}d)"
    );

    // 3. Gloves (DEX/INT) +2 Melee + Horror must NOT average into 2d +0 Melee or get crushed at <100 ES
    let mk_di = |id: &str, m: u8, hor: bool, es: f64, price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Vaal Wraps {id}"),
        base_type: "Vaal Wraps".into(),
        ilvl: 82,
        sockets: 2,
        has_horror: hor,
        listed_es: es,
        proj_es: es,
        listed_ev: es * 2.5,
        ele_res: 40.0,
        melee_skills: m,
        atk_speed: if m >= 2 { 10.0 } else { 0.0 },
        quality: 20,
        eff_res_score: 60.0,
        crafted: hor,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.1}d"),
        source_query: if m >= 2 && hor {
            "g2_hyb_melee2_horror".into()
        } else if m >= 2 {
            "g2_hyb_melee2_nohorror".into()
        } else {
            "g2_hyb_horror_es70".into()
        },
        ..Default::default()
    };
    let val_di = LiveSurfaceValuator::from_listings(
        "Gloves (DEX/INT)",
        vec![
            mk_di("m2h_1", 2, true, 65.0, 32.0),
            mk_di("m2h_2", 2, true, 78.0, 42.0),
            mk_di("m2h_3", 2, true, 92.0, 55.0),
            mk_di("m2h_4", 2, true, 110.0, 75.0),
            mk_di("m2n_1", 2, false, 65.0, 6.0),
            mk_di("m2n_2", 2, false, 78.0, 8.0),
            mk_di("m2n_3", 2, false, 92.0, 10.0),
            mk_di("m0h_1", 0, true, 75.0, 2.0),
            mk_di("m0h_2", 0, true, 88.0, 2.5),
            mk_di("m0h_3", 0, true, 102.0, 3.0),
            mk_di("m0h_4", 0, true, 118.0, 4.0),
        ],
    );
    let meta_di = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ev: 64,
        base_es: 24,
        base_ar: 0,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_di_m2_h = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 80, 0),
        pack_mod(0, FAM_FLAT_ATK, 1, 75, 22, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 75, 10, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let st_di_m2_nh = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 80, 0),
        pack_mod(0, FAM_FLAT_ATK, 1, 75, 22, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 75, 10, 0),
    ]);
    let (_, fair_di_h) = val_di.eval_state_checked(&st_di_m2_h, &meta_di).unwrap();
    let (_, fair_di_nh) = val_di.eval_state_checked(&st_di_m2_nh, &meta_di).unwrap();
    assert!(
        fair_di_h >= 28.0 && fair_di_h > fair_di_nh * 2.5,
        "Gloves (DEX/INT) +2 Melee + Horror must value >=28d even at <100 ES (got Horror={fair_di_h:.2}d vs NoHorror={fair_di_nh:.2}d)"
    );

    // 4. Boots (DEX/INT) parsing + 35% MS Horror valuation at proj_es ~105 (NOT crushed by pure-INT <150 clamp!)
    let wanderer_json = serde_json::json!({
        "id": "bdi1",
        "item": {
            "name": "Gale Stride",
            "baseType": "Wanderer Shoes",
            "ilvl": 82,
            "corrupted": false,
            "sockets": [{"group": 0}, {"group": 1}],
            "extended": { "ev": 280, "es": 98 },
            "explicitMods": [
                "35% increased Movement Speed",
                "80% increased Evasion and Energy Shield",
                "+38% to Fire Resistance",
                "+22% to Chaos Resistance"
            ],
            "craftedMods": ["60% increased effect of Socketed Augments"]
        },
        "listing": { "indexed": "2026-12-24T12:00:00Z", "price": { "amount": 18.0, "currency": "divine" } }
    });
    let sl_bdi = parse_trade2_surface_entry(&wanderer_json, 24.0, 298.0, "bdi_2s_ms35_horror_es55")
        .expect("parse Wanderer Shoes");
    assert_eq!(sl_bdi.ms, 35);
    assert!(sl_bdi.has_horror);
    assert!(sl_bdi.proj_es >= 95.0, "expected EV/ES boot proj_es >= 95, got {}", sl_bdi.proj_es);

    // Pure-INT boots leak into bdi_* must be rejected
    let pure_int_boot_leak = serde_json::json!({
        "id": "bdi_leak",
        "item": {
            "name": "Leak Sandals",
            "baseType": "Sekhema Sandals",
            "ilvl": 82,
            "extended": { "es": 220 },
            "explicitMods": ["35% increased Movement Speed"]
        },
        "listing": { "indexed": "2026-12-24T12:00:00Z", "price": { "amount": 20.0, "currency": "divine" } }
    });
    assert!(parse_trade2_surface_entry(&pure_int_boot_leak, 24.0, 298.0, "bdi_2s_ms35_horror_es55").is_none());

    let mut bdi_comps = Vec::new();
    for i in 0..5 {
        let mut c = sl_bdi.clone();
        c.id = format!("bdi_h_{i}");
        c.proj_es = 85.0 + (i as f64) * 18.0;
        c.price_div = 10.0 + (i as f64) * 4.5;
        bdi_comps.push(c);
    }
    for i in 0..4 {
        let mut c = sl_bdi.clone();
        c.id = format!("bdi_b_{i}");
        c.ms = 0;
        c.has_horror = false;
        c.crafted = false;
        c.proj_es = 55.0;
        c.price_div = 0.42;
        c.source_query = "bdi_2s_i82_base".into();
        bdi_comps.push(c);
    }
    let val_bdi = LiveSurfaceValuator::from_listings("Boots (DEX/INT)", bdi_comps);
    let meta_bdi = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_ev: 112,
        base_es: 43,
        base_ar: 0,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    assert!(val_bdi.covers_item(&meta_bdi));
    let st_bdi_35_h = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_PCT_EV_ES, 1, 75, 80, 0),
        pack_mod(1, FAM_GOOD_RES, 1, 75, 38, 0),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 22, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let (_, fair_bdi) = val_bdi.eval_state_checked(&st_bdi_35_h, &meta_bdi).unwrap();
    assert!(
        fair_bdi >= 13.0,
        "Boots (DEX/INT) 35% MS + Horror at ~115 ES must NOT be crushed by pure-INT <150 ES clamp (got {fair_bdi:.2}d)"
    );
    let (_, base_bdi) = val_bdi.eval_state_checked(&CraftState::empty(), &meta_bdi).unwrap();
    assert!(
        (0.30..=0.55).contains(&base_bdi),
        "Boots (DEX/INT) clean 2S i82 base floor expected ~0.42d, got {base_bdi:.2}d"
    );

    // 5. Regression: a single 350d Chaos-Res outlier in an 8-comp stratum MUST NOT hijack
    //    StratumEmpiricalModel or eval_in_stratum_mf to >120d via Void Flux!
    let mut outlier_comps = vec![
        mk_di("o1", 2, true, 49.0, 30.0),
        mk_di("o2", 2, true, 80.0, 34.0),
        mk_di("o3", 2, true, 45.0, 35.0),
        mk_di("o4", 2, true, 174.0, 59.0),
        mk_di("o5", 2, true, 95.0, 90.0),
        mk_di("o6", 2, true, 51.0, 160.0),
        mk_di("o7", 2, true, 49.0, 210.0),
    ];
    let mut lone_chaos = mk_di("o8_chaos", 2, true, 54.0, 350.0);
    lone_chaos.chaos_res = 24.0;
    lone_chaos.eff_res_score = 103.4;
    outlier_comps.push(lone_chaos);
    let val_out = LiveSurfaceValuator::from_listings("Gloves (DEX/INT)", outlier_comps);
    let st_flux_chaos = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 82, 0),
        pack_mod(0, FAM_FLAT_ATK, 1, 75, 18, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 24, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let (_, fair_flux) = val_out.eval_state_checked(&st_flux_chaos, &meta_di).unwrap();
    assert!(
        (30.0..=110.0).contains(&fair_flux),
        "lone 350d Chaos-Res outlier in 8-comp stratum must NOT hijack Void Flux valuation (got {fair_flux:.2}d)"
    );
}

#[test]
fn gloves_str_dex_gale_hold_no_lowball_trim_cliff_and_monotonic_prefixes() {
    // 1. Direct unit check on `robust_weighted_quantiles_cfg`:
    //    When the 2 cheapest comps (`25d`, `30d`) carry the majority (~69%) of total kernel weight
    //    alongside 4 distant expensive comps (`97d`, `100d`, `270d`, `288d`), flipping from n=5 -> n=6
    //    MUST NOT delete them as "lowball snipes" (preventing a 5x discontinuous cliff!).
    let pts_5 = [
        (25.0, 0.598),
        (30.0, 0.346),
        (97.0, 0.066),
        (100.0, 0.085),
        (270.0, 0.230),
    ];
    let pts_6 = [
        (25.0, 0.598),
        (30.0, 0.346),
        (97.0, 0.066),
        (100.0, 0.085),
        (270.0, 0.230),
        (288.0, 0.045),
    ];
    let (_, fair_5) = robust_weighted_quantiles_cfg(&pts_5, false, 0.42);
    let (_, fair_6) = robust_weighted_quantiles_cfg(&pts_6, false, 0.42);
    assert!(
        (24.0..=35.0).contains(&fair_5) && (24.0..=35.0).contains(&fair_6),
        "Dominant 25-30d neighborhood must NOT jump to 120d when 6th 3%-weight comp enters: n=5={fair_5:.2}d, n=6={fair_6:.2}d"
    );

    // 2. Realistic live-captured Gloves (STR/DEX) 2S +2 Melee + Horror surface (19 comps):
    //    Top-end Life/Double-Flat gloves (125..325d) sit at lower AR+EV (318..381) while budget
    //    single-flat AR/EV gloves (25..30d) sit at 335..588 AR+EV.
    #[allow(clippy::too_many_arguments)]
    let mk_sd = |id: &str,
                 proj: f64,
                 life: f64,
                 flat: f64,
                 atk_spd: f64,
                 ele: f64,
                 chaos: f64,
                 attr: f64,
                 rarity: f64,
                 price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Gauntlets {id}"),
        base_type: "Blacksteel Gauntlets".into(),
        ilvl: 81,
        sockets: 2,
        melee_skills: 2,
        has_horror: true,
        crafted: true,
        listed_es: proj * 0.65,
        proj_es: proj,
        max_life: life,
        flat_atk_dmg: flat,
        atk_speed: atk_spd,
        ele_res: ele,
        chaos_res: chaos,
        int_attr: attr,
        rarity,
        eff_res_score: compute_str_gloves_suffix_score(
            life, ele, chaos, attr, rarity, atk_spd, 0.0, flat, false,
        ),
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.0}d"),
        source_query: "gstrdex_melee2_horror_2s".into(),
        ..Default::default()
    };

    let comps = vec![
        mk_sd("c01", 588.0, 0.0, 24.0, 0.0, 13.0, 13.0, 0.0, 0.0, 25.0),
        mk_sd("c02", 335.0, 0.0, 14.0, 0.0, 0.0, 0.0, 25.0, 0.0, 25.0),
        mk_sd("c03", 432.0, 0.0, 23.0, 0.0, 0.0, 0.0, 0.0, 16.0, 30.0),
        mk_sd("c04", 268.0, 0.0, 47.0, 0.0, 0.0, 20.0, 0.0, 0.0, 40.0),
        mk_sd("c05", 352.0, 158.0, 13.0, 0.0, 38.0, 0.0, 0.0, 0.0, 78.0),
        mk_sd("c06", 335.0, 0.0, 42.0, 0.0, 29.0, 0.0, 0.0, 0.0, 80.0),
        mk_sd("c07", 381.0, 175.0, 28.0, 0.0, 0.0, 0.0, 29.0, 0.0, 92.0),
        mk_sd("c08", 483.0, 0.0, 45.0, 14.0, 0.0, 0.0, 0.0, 0.0, 97.0),
        mk_sd("c09", 447.0, 137.0, 0.0, 0.0, 0.0, 0.0, 35.0, 0.0, 100.0),
        mk_sd("c10", 352.0, 0.0, 68.0, 0.0, 0.0, 0.0, 0.0, 0.0, 125.0),
        mk_sd("c11", 318.0, 0.0, 65.0, 0.0, 31.0, 0.0, 0.0, 0.0, 150.0),
        mk_sd("c12", 369.0, 0.0, 72.0, 0.0, 34.0, 0.0, 0.0, 0.0, 158.0),
        mk_sd("c13", 318.0, 0.0, 68.0, 0.0, 13.0, 13.0, 0.0, 0.0, 160.0),
        mk_sd("c14", 371.0, 33.0, 53.0, 0.0, 17.0, 17.0, 0.0, 0.0, 200.0),
        mk_sd("c15", 369.0, 0.0, 57.0, 16.0, 0.0, 0.0, 0.0, 0.0, 258.0),
        mk_sd("c16", 605.0, 129.0, 14.0, 0.0, 0.0, 0.0, 0.0, 0.0, 270.0),
        mk_sd("c17", 437.0, 178.0, 17.0, 0.0, 0.0, 0.0, 0.0, 0.0, 288.0),
        mk_sd("c18", 369.0, 143.0, 37.0, 16.0, 0.0, 0.0, 0.0, 0.0, 325.0),
        mk_sd("c19", 1023.0, 150.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 399.0),
    ];

    let val = LiveSurfaceValuator::from_listings("Gloves (STR/DEX)", comps);
    let meta = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ar: 103,
        base_ev: 94,
        base_es: 0,
        ilvl: 80,
        sockets: 2,
        actual_sockets: 2,
        quality: 20,
        fractured_item: true,
        extra_flat_ev: 56, // simulates secondary +56 EV on Flexible (+69 AR / +56 EV)
        ..ItemMeta::default()
    };
    let meta_no_arev = ItemMeta {
        extra_flat_ev: 0,
        ..meta
    };

    // Gale Hold as-is: T2 AR/EV + T3 10-17 Phys (14) + Acc + [F] 13 Dex + +2 Melee + Horror
    let st_as_is = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 2, 60, 69, 0),
        pack_mod(0, FAM_DEAD_P, 5, 35, 163, 0),
        pack_mod(0, FAM_FLAT_ATK, 3, 55, 14, 0),
        pack_mod(1, FAM_GOOD_INT, 7, 15, 13, FLG_FRAC),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    // Removing T2 AR/EV (replaced by dead prefix) must NEVER jump UP in value!
    let st_lost_arev = CraftState::from_slice(&[
        pack_mod(0, FAM_DEAD_P, 5, 35, 163, 0),
        pack_mod(0, FAM_FLAT_ATK, 3, 55, 14, 0),
        pack_mod(1, FAM_GOOD_INT, 7, 15, 13, FLG_FRAC),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    // Unveiling a modest Flat Ele prefix (+25 -> total flat 39) must scale smoothly (not jump 5x!)
    let st_add_flat_ele = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 2, 60, 69, 0),
        pack_mod(0, FAM_FLAT_ELE, 2, 65, 25, FLG_DESEC),
        pack_mod(0, FAM_FLAT_ATK, 3, 55, 14, 0),
        pack_mod(1, FAM_GOOD_INT, 7, 15, 13, FLG_FRAC),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    // Unveiling T1 Life (+145) must value clearly above as-is (~85..155d), without exploding to 270d!
    let st_add_t1_life = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 2, 60, 69, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 145, FLG_DESEC),
        pack_mod(0, FAM_FLAT_ATK, 3, 55, 14, 0),
        pack_mod(1, FAM_GOOD_INT, 7, 15, 13, FLG_FRAC),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);

    let (_, v_as_is) = val.eval_state_checked(&st_as_is, &meta).unwrap();
    let (_, v_lost_arev) = val.eval_state_checked(&st_lost_arev, &meta_no_arev).unwrap();
    let (_, v_flat_ele) = val.eval_state_checked(&st_add_flat_ele, &meta).unwrap();
    let (_, v_t1_life) = val.eval_state_checked(&st_add_t1_life, &meta).unwrap();

    assert!(
        (18.0..=32.0).contains(&v_as_is),
        "Gale Hold as-is vs 25-30d twin comps should price 18..32d, got {v_as_is:.2}d"
    );
    assert!(
        v_lost_arev <= v_as_is + 0.5,
        "Losing T2 AR/EV ({v_lost_arev:.2}d) must NOT jump above keeping AR/EV ({v_as_is:.2}d)!"
    );
    assert!(
        v_flat_ele > v_as_is && v_flat_ele <= 70.0,
        "Unveiling modest Flat Ele ({v_flat_ele:.2}d) must beat as-is ({v_as_is:.2}d) without 5x cliff!"
    );
    assert!(
        (75.0..=165.0).contains(&v_t1_life) && v_t1_life > v_flat_ele,
        "Unveiling T1 Life ({v_t1_life:.2}d) must land in 75..165d above Flat Ele ({v_flat_ele:.2}d) without 270d outlier hijack!"
    );
}

#[test]
fn p0_1_p0_5_p1_8_p1_15_p2_21_armour_and_focus_regressions() {
    // 1. P0 #1 — Substring base-type hijacking: Jewelled Gloves, Belted Coat, Ring Mail,
    //    Fists of Stone, Grand Manchettes, Tethering Bands must classify from lookup_base FIRST!
    let mk_raw = |base_type: &str, es: f64, ar: f64, ev: f64, mods: Vec<&str>| {
        serde_json::json!({
            "id": format!("id_{base_type}"),
            "item": {
                "name": "Test Item",
                "baseType": base_type,
                "ilvl": 82,
                "sockets": [],
                "properties": [{"name": "Quality", "values": [["+20%", 1]]}],
                "corrupted": false,
                "extended": { "es": es, "ar": ar, "ev": ev },
                "explicitMods": mods
            },
            "listing": { "indexed": "2026-12-25T08:00:00Z", "price": { "amount": 5.0, "currency": "divine" } }
        })
    };
    let jg = parse_trade2_surface_entry(
        &mk_raw("Jewelled Gloves", 60.0, 0.0, 0.0, vec!["80% increased Energy Shield", "+40% to Fire Resistance"]),
        25.0,
        250.0,
        "",
    )
    .expect("Jewelled Gloves must parse as Gloves, NOT Jewel");
    assert!(
        jg.proj_es >= 50.0,
        "Jewelled Gloves must project ES via lookup_base, NOT 0 as a Jewel (got {})",
        jg.proj_es
    );
    assert_eq!(jg.eff_res_score, 40.0, "Jewelled Gloves must use Gloves suffix score");

    let bc = parse_trade2_surface_entry(
        &mk_raw("Belted Coat", 0.0, 0.0, 540.0, vec!["+100 to maximum Life", "+40% to Cold Resistance"]),
        25.0,
        250.0,
        "",
    )
    .expect("Belted Coat must parse as Body Armour, NOT Belt");
    assert_eq!(
        bc.proj_es, 0.0,
        "Belted Coat must NOT score as Belt (would be proj_es=100 from max_life)"
    );
    assert_eq!(
        bc.eff_res_score, 40.0,
        "Belted Coat must use Body Armour suffix score (no 0.45*max_life Belt term)"
    );

    let rm = parse_trade2_surface_entry(
        &mk_raw("Ring Mail", 0.0, 240.0, 220.0, vec!["+100 to maximum Life", "+30% increased Rarity of Items found"]),
        25.0,
        250.0,
        "",
    )
    .expect("Ring Mail must parse as Body Armour, NOT Ring");
    assert_eq!(rm.proj_es, 0.0, "Ring Mail must NOT score as Ring");
    assert_eq!(rm.eff_res_score, 0.0, "Body Armour ignores Rarity/Life in suffix score");

    for glove_base in ["Fists of Stone", "Grand Manchettes", "Tethering Bands"] {
        let g = parse_trade2_surface_entry(
            &mk_raw(
                glove_base,
                40.0,
                90.0,
                0.0,
                vec!["+2 to Level of all Melee Skills", "12% increased Attack Speed"],
            ),
            25.0,
            250.0,
            "",
        )
        .expect("obscure Gloves base must parse as Gloves");
        assert!(
            g.eff_res_score >= 50.0,
            "{glove_base} must use Gloves suffix score (+2 Melee + 12% AS >= 62.4), got {}",
            g.eff_res_score
        );
    }

    // Free Artificer sockets on 0-socket Boots (max 1) and 0-socket Body Armour (max 2)
    let boot_0s = parse_trade2_surface_entry(
        &mk_raw("Luxurious Slippers", 150.0, 0.0, 0.0, vec!["80% increased Energy Shield"]),
        25.0,
        250.0,
        "s1_ms30_es170",
    )
    .unwrap();
    // 73 * (1 + 0.80 + 0.18) * 1.20 = 173.45 -> 173 (with 1 free Artificer socket!)
    assert_eq!(boot_0s.proj_es, 173.0, "0S Boots must floor eff_sockets to 1");

    let body_0s = parse_trade2_surface_entry(
        &mk_raw("Vile Robe", 500.0, 0.0, 0.0, vec!["100% increased Energy Shield"]),
        25.0,
        250.0,
        "b_es500",
    )
    .unwrap();
    let body_base_es = lookup_base("Vile Robe").unwrap().es.round();
    let expected_body_es = (body_base_es * (1.0 + 1.00 + 0.36) * 1.20).round();
    assert_eq!(
        body_0s.proj_es, expected_body_es,
        "0S Body Armour must floor eff_sockets to 2 (2x18% = 36%)"
    );

    // Fallback Q20 scaling when lookup_base misses (synthetic armour & STR gloves bases at Q0)
    let unknown_es = serde_json::json!({
        "id": "unk_es",
        "item": {
            "name": "Mystery Wrap",
            "baseType": "Mythic Unknown Vestment",
            "ilvl": 82,
            "sockets": [{}, {}],
            "corrupted": false,
            "extended": { "es": 500.0 },
            "runeMods": ["18% increased Energy Shield", "18% increased Energy Shield"]
        },
        "listing": { "indexed": "2026-12-25T08:00:00Z", "price": { "amount": 2.0, "currency": "divine" } }
    });
    let u_es = parse_trade2_surface_entry(&unknown_es, 25.0, 250.0, "b_es500").unwrap();
    assert_eq!(u_es.proj_es, 600.0, "Q0 fallback ES must scale by 1.20x");

    let unknown_str_g = serde_json::json!({
        "id": "unk_sg",
        "item": {
            "name": "Mystery Mitts",
            "baseType": "Mythic Unknown Mitts",
            "ilvl": 82,
            "sockets": [{}],
            "corrupted": false,
            "extended": { "ar": 200.0 },
            "runeMods": ["18% increased Armour"]
        },
        "listing": { "indexed": "2026-12-25T08:00:00Z", "price": { "amount": 2.0, "currency": "divine" } }
    });
    let u_sg = parse_trade2_surface_entry(&unknown_str_g, 25.0, 250.0, "gstr_1s").unwrap();
    assert_eq!(u_sg.proj_es, 240.0, "Q0 fallback STR Gloves AR must scale by 1.20x");

    // 2. P0 #5 — eval_focus_state_opt caster-focus loop must use TopK64 + outlier capping
    //    instead of truncating at the first 64 lowest-ES comps!
    let mut focus_listings = Vec::new();
    for i in 0..70 {
        let mut l = make_focus_listing(
            &format!("lo_{i}"),
            0,
            0,
            190.0 + (i as f64),
            10.0,
            0.0,
            1.0,
        );
        l.cast_speed = 16.0;
        l.spell_crit_chance = 55.0;
        l.crit_score = 55.0;
        focus_listings.push(l);
    }
    for (idx, (es, price)) in [
        (445.0, 26.0),
        (450.0, 28.0),
        (454.0, 30.0),
        (458.0, 32.0),
        (462.0, 34.0),
        (455.0, 350.0), // lone troll outlier at exact query ES!
    ]
    .into_iter()
    .enumerate()
    {
        let mut l = make_focus_listing(&format!("hi_{idx}"), 0, 0, es, 10.0, 0.0, price);
        l.cast_speed = 24.0;
        l.spell_crit_chance = 90.0;
        l.crit_score = 90.0;
        focus_listings.push(l);
    }
    let val_foc = LiveSurfaceValuator::from_listings("Focus", focus_listings);
    let meta_foc = ItemMeta {
        slot_id: SLOT_FOCUS,
        base_es: 90,
        ilvl: 82,
        sockets: 1,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_foc = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 80, 90, 0),
        pack_mod(0, FAM_PCT_ES, 1, 80, 95, 0),
        pack_mod(1, FAM_CAST_SPEED, 1, 75, 24, 0),
        pack_mod(1, FAM_CRIT_CHANCE, 1, 75, 90, 0),
    ]);
    let (_, foc_fair) = val_foc
        .eval_state_checked(&st_foc, &meta_foc)
        .expect("455 ES caster Focus must match high-ES comps past index 64");
    assert!(
        (22.0..=42.0).contains(&foc_fair),
        "TopK64 must find the 445..462 ES caster comps (26-34d) & resist 350d troll, got {foc_fair:.2}d"
    );

    // 3. P1 #8a — STR Gloves +2 Melee with low AR (Life + Double-Flat) must NOT be rejected or crushed!
    let mk_str_g = |id: &str, ar: f64, life: f64, flat: f64, price: f64| SurfaceListing {
        id: id.into(),
        base_type: "Titan Mitts".into(),
        ilvl: 82,
        sockets: 2,
        melee_skills: 2,
        has_horror: true,
        proj_es: ar,
        listed_ar: ar,
        max_life: life,
        flat_atk_dmg: flat,
        atk_speed: 14.0,
        eff_res_score: compute_str_gloves_suffix_score(life, 30.0, 0.0, 0.0, 0.0, 14.0, 0.0, flat, false),
        price_div: price,
        source_query: "gstr_2s_melee2".into(),
        ..Default::default()
    };
    let str_g_listings = vec![
        mk_str_g("sg1", 260.0, 120.0, 35.0, 22.0),
        mk_str_g("sg2", 290.0, 125.0, 38.0, 25.0),
        mk_str_g("sg3", 320.0, 130.0, 40.0, 28.0),
        mk_str_g("sg4", 350.0, 130.0, 40.0, 30.0),
    ];
    let val_sg = LiveSurfaceValuator::from_listings("Gloves (STR)", str_g_listings);
    let meta_sg = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ar: 60,
        base_es: 0,
        base_ev: 0,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    // Life + Double-Flat -> low AR (~112 AR vs anchor 290, ratio 0.39 < 0.72!)
    let st_sg_low_ar = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 130, 0),
        pack_mod(0, FAM_FLAT_ATK, 1, 75, 22, 0),
        pack_mod(0, FAM_FLAT_ELE, 1, 75, 18, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_ATK_SPEED, 1, 75, 14, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let (_, sg_fair) = val_sg
        .eval_state_checked(&st_sg_low_ar, &meta_sg)
        .expect("+2 Melee STR Gloves with low AR must NOT be rejected by < 0.72*anchor");
    assert!(
        sg_fair >= 18.0,
        "+2 Melee Life+Double-Flat STR Gloves must NOT be crushed by low_ar_mult, got {sg_fair:.2}d"
    );

    // 4. P1 #8b — Gloves (STR/INT) stratifies +2 Melee AND exempts +2 Melee from low_es_mult!
    let mk_si = |id: &str, melee: u8, es: f64, price: f64| {
        let mut l = make_glove_listing(id, 2, es, true, 40.0, price, "g2_hyb_str_int");
        l.base_type = "Tethering Bands".into();
        l.melee_skills = melee;
        l
    };
    let si_listings = vec![
        mk_si("m0_1", 0, 120.0, 4.0),
        mk_si("m0_2", 0, 130.0, 5.0),
        mk_si("m0_3", 0, 140.0, 6.0),
        mk_si("m0_4", 0, 150.0, 7.0),
        mk_si("m2_1", 2, 95.0, 24.0),
        mk_si("m2_2", 2, 110.0, 28.0),
        mk_si("m2_3", 2, 125.0, 32.0),
        mk_si("m2_4", 2, 140.0, 36.0),
    ];
    let val_si = LiveSurfaceValuator::from_listings("Gloves (STR/INT)", si_listings);
    let meta_si = ItemMeta {
        slot_id: SLOT_GLOVES,
        base_ar: 98,
        base_es: 27,
        base_ev: 0,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_si_m2 = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 110, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let (_, si_m2_fair) = val_si
        .eval_state_checked(&st_si_m2, &meta_si)
        .expect("Gloves (STR/INT) +2 Melee must evaluate");
    assert!(
        si_m2_fair >= 18.0,
        "Gloves (STR/INT) +2 Melee must stratify into +2 Melee (24-36d) and skip low_es_mult, got {si_m2_fair:.2}d"
    );

    // 5. P1 #8c — Boots (DEX/INT) valid low-ES Evasion/Life 35% MS 2S Horror NOT double-crushed!
    let mk_bdi = |id: &str, es: f64, price: f64| {
        let mut l = make_listing(id, es, 35, true, 55.0, price);
        l.base_type = "Fugitive Boots".into();
        l.source_query = "bdi_2s_ms35_horror".into();
        l
    };
    let bdi_listings = vec![
        mk_bdi("b1", 65.0, 12.0),
        mk_bdi("b2", 75.0, 14.0),
        mk_bdi("b3", 90.0, 16.0),
        mk_bdi("b4", 110.0, 19.0),
    ];
    let val_bdi = LiveSurfaceValuator::from_listings("Boots (DEX/INT)", bdi_listings);
    let meta_bdi_low_es = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_ev: 112,
        base_es: 26, // 26 * 1.56 * 1.20 = 49 ES (Evasion+Life prefixes, 0 ES prefix!)
        base_ar: 0,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_bdi_ev_life = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 75, 110, 0),
        pack_mod(0, FAM_PCT_EV, 1, 75, 90, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let (_, bdi_low_fair) = val_bdi
        .eval_state_checked(&st_bdi_ev_life, &meta_bdi_low_es)
        .expect("low-ES EV/Life Boots (DEX/INT) must evaluate");
    assert!(
        bdi_low_fair >= 6.5,
        "Valid EV/Life 35% MS 2S Horror Boots (DEX/INT) at 49 ES must NOT be double-crushed to <3d, got {bdi_low_fair:.2}d"
    );

    // 6. P1 #15a — Thin stratum (n=9) with 1 troll high listing must NOT saturate es_slope!
    let thin_listings = vec![
        make_listing("t1", 180.0, 35, true, 40.0, 10.0),
        make_listing("t2", 185.0, 35, true, 40.0, 10.5),
        make_listing("t3", 190.0, 35, true, 40.0, 11.0),
        make_listing("t4", 195.0, 35, true, 40.0, 11.2),
        make_listing("t5", 200.0, 35, true, 40.0, 11.5),
        make_listing("t6", 205.0, 35, true, 40.0, 11.8),
        make_listing("t7", 210.0, 35, true, 40.0, 12.0),
        make_listing("t8", 215.0, 35, true, 40.0, 12.5),
        make_listing("t_troll", 220.0, 35, true, 40.0, 350.0), // lone troll in n=9!
    ];
    let val_thin = LiveSurfaceValuator::from_listings("Boots (INT)", thin_listings);
    let meta_boot = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 73,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_boot_hi = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 75, 45, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    let (_, thin_fair) = val_thin.eval_state_checked(&st_boot_hi, &meta_boot).unwrap();
    assert!(
        thin_fair <= 25.0,
        "n=9 stratum with 1 troll listing must dampen es_slope and avoid >25d explosion, got {thin_fair:.2}d"
    );

    // 7. P2 #21 — eval_boots_state returns None (for GBDT fallback) when no stratum matches!
    let val_empty_ms = LiveSurfaceValuator::from_listings(
        "Boots (INT)",
        vec![make_listing("only_1s", 170.0, 25, false, 30.0, 1.0)],
    );
    let st_35_horror = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 90, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    assert_eq!(
        val_empty_ms.eval_state_checked(&st_35_horror, &meta_boot),
        None,
        "Boots with no matching stratum must return None (GBDT fallback), NOT Some((0.0, 0.0))"
    );
}

#[test]
fn tower_shield_and_crest_shield_surfaces_queries_parsing_symmetry_and_valuation() {
    use super::super::parse::compute_shield_suffix_score;
    use super::super::queries::{crest_shield_query_specs, tower_shield_query_specs};
    use super::super::slot_eval::{SurfaceSlot, extract_listing_mf, extract_state_mf};
    use crate::paths::live_surface_filename;
    use poe2_craft_solver::state::{
        FAM_ALL_RES, FAM_BOW_PROJ_DMG, FAM_ELDRA_S, FAM_ES_RECHARGE, FAM_FLAT_AR, FAM_GOOD_LIFE,
        FAM_GOOD_RES_T1, FAM_PCT_AR, FAM_PCT_AR_ES, FAM_PHYS_PCT, FAM_SPELL_DMG, FLG_FRAC,
        SLOT_SHIELD,
    };

    // 1. Registration, filenames, and query spec contracts (<=4 stat filters, nonunique, ilvl>=75)
    for (slot, alias, fname) in [
        ("Tower Shield", "tower_shield", "live_surface_tower_shield.json"),
        ("Crest Shield", "crest_shield", "live_surface_crest_shield.json"),
    ] {
        assert!(SUPPORTED_SURFACE_SLOTS.contains(&slot), "missing {slot}");
        assert!(is_live_surface_supported(slot));
        assert!(is_live_surface_supported(alias));
        assert_eq!(live_surface_filename(slot), fname);
    }

    let tsh_specs = tower_shield_query_specs();
    assert_eq!(tsh_specs.len(), 5);
    for tag in [
        "tsh_1s_ar800",
        "tsh_1s_ar1200",
        "tsh_2s_ar700",
        "tsh_2s_life140",
        "tsh_2s_ar1300_life",
    ] {
        assert!(tsh_specs.iter().any(|s| s.tag == tag), "missing Tower Shield spec '{tag}'");
    }
    for s in &tsh_specs {
        assert_eq!(
            s.body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "armour.shield"
        );
        assert_eq!(
            s.body["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
            "nonunique"
        );
        assert_eq!(
            s.body["query"]["filters"]["misc_filters"]["filters"]["ilvl"]["min"],
            75
        );
        assert!(
            s.body["query"]["filters"].get("trade_filters").is_none(),
            "Tower Shield spec '{}' must never use price-floor selection bias",
            s.tag
        );
        let eq = &s.body["query"]["filters"]["equipment_filters"]["filters"];
        assert!(eq["ar"]["min"].as_u64().unwrap_or(0) >= 400);
        assert_eq!(eq["ev"]["max"].as_u64(), Some(0));
        assert_eq!(eq["es"]["max"].as_u64(), Some(0));
    }
    let tsh_end = tsh_specs.iter().find(|s| s.tag == "tsh_2s_ar1300_life").unwrap();
    assert_eq!(
        tsh_end.body["query"]["filters"]["equipment_filters"]["filters"]["ar"]["min"],
        1300
    );
    assert_eq!(
        tsh_end.body["query"]["filters"]["equipment_filters"]["filters"]["rune_sockets"]["min"],
        2
    );

    let csh_specs = crest_shield_query_specs();
    assert_eq!(csh_specs.len(), 5);
    for tag in [
        "csh_1s_es120",
        "csh_1s_es180",
        "csh_2s_es100",
        "csh_2s_life120",
        "csh_2s_es200_life",
    ] {
        assert!(csh_specs.iter().any(|s| s.tag == tag), "missing Crest Shield spec '{tag}'");
    }
    for s in &csh_specs {
        assert_eq!(
            s.body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
            "armour.shield"
        );
        assert_eq!(
            s.body["query"]["filters"]["misc_filters"]["filters"]["ilvl"]["min"],
            75
        );
        assert!(
            s.body["query"]["filters"].get("trade_filters").is_none(),
            "Crest Shield spec '{}' must never use price-floor selection bias",
            s.tag
        );
        let eq = &s.body["query"]["filters"]["equipment_filters"]["filters"];
        assert!(eq["ar"]["min"].as_u64().unwrap_or(0) >= 1);
        assert!(eq["es"]["min"].as_u64().unwrap_or(0) >= 50);
        assert_eq!(eq["ev"]["max"].as_u64(), Some(0));
    }
    let csh_end = csh_specs.iter().find(|s| s.tag == "csh_2s_es200_life").unwrap();
    assert_eq!(
        csh_end.body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
        200
    );
    assert_eq!(
        csh_end.body["query"]["filters"]["equipment_filters"]["filters"]["rune_sockets"]["min"],
        2
    );

    // 2. Parse Tower Shield & Crest Shield Trade2 JSON + leak rejection + MF symmetry
    let tawhoan_json = serde_json::json!({
        "id": "tsh_parse_1",
        "item": {
            "name": "Bastion Bulwark",
            "baseType": "Tawhoan Tower Shield",
            "ilvl": 82,
            "corrupted": false,
            "sockets": [{}, {}],
            "extended": { "ar": 1240, "subcategories": ["shield"] },
            "explicitMods": [
                "+255 to Armour",
                "104% increased Armour",
                "+188 to maximum Life",
                "8% additional Physical Damage Reduction",
                "+46% of Armour also applies to Elemental Damage",
                "+3% to Maximum Fire Resistance"
            ]
        },
        "listing": { "indexed": "2026-12-25T10:00:00Z", "price": { "amount": 22.0, "currency": "divine" } }
    });
    let sl_t = parse_trade2_surface_entry(&tawhoan_json, 25.0, 250.0, "tsh_2s_ar700")
        .expect("parse Tawhoan Tower Shield");
    assert_eq!(sl_t.sockets, 2);
    assert_eq!(sl_t.max_life, 188.0);
    assert_eq!(sl_t.shield_pdr, 8.0);
    assert_eq!(sl_t.armour_to_ele, 46.0);
    assert_eq!(sl_t.ele_res, 45.0, "+3% Max Fire Res -> 45 ele_res equiv");
    assert!(!sl_t.has_eldra_shield);
    // (264 + 255) * (1 + (104 + 36)/100) * 1.20 = 519 * 2.40 * 1.20 = 1495
    assert!(
        (1470.0..=1520.0).contains(&sl_t.proj_es),
        "Tawhoan 2S Q20+Iron AR projection should be ~1495, got {}",
        sl_t.proj_es
    );

    // Verify strict extract_listing_mf <-> extract_state_mf symmetry on Tower Shield!
    let meta_t = ItemMeta {
        slot_id: SLOT_SHIELD,
        base_ar: 264,
        base_es: 0,
        base_ev: 0,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_t = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 1, 75, 255, 0),
        pack_mod(0, FAM_PCT_AR, 1, 75, 104, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 70, 188, 0),
        pack_mod(1, FAM_PHYS_PCT, 1, 77, 8, 0),
        pack_mod(1, FAM_SPELL_DMG, 1, 81, 46, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 81, 45, 0),
    ]);
    let s_t = LiveSurfaceValuator::extract_state_stats(&st_t, &meta_t);
    let mf_list_t = extract_listing_mf(&sl_t, SurfaceSlot::TowerShield, sl_t.proj_es, sl_t.eff_res_score);
    let mf_state_t = extract_state_mf(&s_t, SurfaceSlot::TowerShield);
    for j in 0..mf_list_t.len() {
        assert!(
            (mf_list_t[j] - mf_state_t[j]).abs() < 1e-3,
            "Tower Shield MF axis[{j}] mismatch: listing={} vs state={}",
            mf_list_t[j],
            mf_state_t[j]
        );
    }

    // Parse Crest Shield (AR + 3*ES projection, All Ele Res, ES Recharge, Eldra Bloodmark)
    let crest_json = serde_json::json!({
        "id": "csh_parse_1",
        "item": {
            "name": "Templar Aegis",
            "baseType": "Blacksteel Crest Shield",
            "ilvl": 82,
            "corrupted": false,
            "sockets": [{}, {}],
            "extended": { "ar": 680, "es": 195, "subcategories": ["shield"] },
            "explicitMods": [
                "+138 to Armour",
                "+39 to maximum Energy Shield",
                "104% increased Armour and Energy Shield",
                "+175 to maximum Life",
                "+18% to all Elemental Resistances",
                "25% increased Energy Shield Recharge Rate"
            ],
            "fracturedMods": ["+4% to maximum Block chance"]
        },
        "listing": { "indexed": "2026-12-25T10:00:00Z", "price": { "amount": 30.0, "currency": "divine" } }
    });
    let sl_c = parse_trade2_surface_entry(&crest_json, 25.0, 250.0, "csh_2s_es200_life")
        .expect("parse Blacksteel Crest Shield");
    assert!(sl_c.has_eldra_shield);
    assert_eq!(sl_c.ele_res, 54.0, "+18% all ele res -> 54");
    assert_eq!(sl_c.es_recharge, 25.0);
    // p_ar = (145+138)*2.40*1.20 = 815, p_es = (40+39)*2.40*1.20 = 228 -> 815 + 3*228 = 1499
    assert!(
        (1470.0..=1525.0).contains(&sl_c.proj_es),
        "Crest Shield AR+3*ES projection should be ~1499, got {}",
        sl_c.proj_es
    );

    // Leak rejection: Crest Shield rejected on tsh_*, Tower Shield rejected on csh_*
    assert!(parse_trade2_surface_entry(&crest_json, 25.0, 250.0, "tsh_2s_ar700").is_none());
    assert!(parse_trade2_surface_entry(&tawhoan_json, 25.0, 250.0, "csh_2s_es100").is_none());

    // Desecrated +2% Max Block must NOT set has_eldra_shield (goes to shield_block = 20)
    let desec_block_json = serde_json::json!({
        "id": "tsh_desec_blk",
        "item": {
            "name": "Abyss Wall",
            "baseType": "Tawhoan Tower Shield",
            "ilvl": 82,
            "corrupted": false,
            "sockets": [{}],
            "extended": { "ar": 900, "subcategories": ["shield"] },
            "desecratedMods": ["+2% to maximum Block chance"]
        },
        "listing": { "indexed": "2026-12-25T10:00:00Z", "price": { "amount": 4.0, "currency": "divine" } }
    });
    let sl_db = parse_trade2_surface_entry(&desec_block_json, 25.0, 250.0, "tsh_1s_ar800").unwrap();
    assert!(!sl_db.has_eldra_shield);
    assert_eq!(sl_db.shield_block, 20.0);

    // 3. Tower Shield valuation: covers_item isolation, monotonic AR/Life/MaxRes/PDR/Eldra,
    //    and realistic pricing on our sample `2S 1,450 AR + T1 Life` `Tawhoan Tower Shield`!
    let mut tsh_comps = Vec::new();
    let mk_tsh = |id: &str,
                  socks: u8,
                  ar: f64,
                  life: f64,
                  ele_res: f64,
                  pdr: f64,
                  a2e: f64,
                  eldra: bool,
                  price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Tower {id}"),
        base_type: "Tawhoan Tower Shield".into(),
        ilvl: 82,
        sockets: socks,
        listed_es: ar,
        listed_ar: ar,
        proj_es: ar,
        max_life: life,
        ele_res,
        shield_pdr: pdr,
        armour_to_ele: a2e,
        has_eldra_shield: eldra,
        eff_res_score: compute_shield_suffix_score(life, ele_res, 0.0, 0.0, 0.0, a2e, pdr, 0.0, eldra),
        price_div: price,
        price_amount: price,
        price_currency: "divine".into(),
        price_label: format!("{price:.1}d"),
        source_query: if eldra {
            "tsh_2s_ar1300_life"
        } else if socks >= 2 {
            "tsh_2s_ar700"
        } else {
            "tsh_1s_ar800"
        }
        .into(),
        ..Default::default()
    };
    // 2S non-Eldra cohort spanning 850..1650 AR, Life 0..190, PDR/MaxRes/A2E scaling 4d..28d
    for (i, &(ar, life, res, pdr, a2e, price)) in [
        (850.0, 0.0, 20.0, 0.0, 0.0, 3.0),
        (1000.0, 80.0, 30.0, 0.0, 0.0, 5.0),
        (1150.0, 140.0, 35.0, 0.0, 0.0, 8.0),
        (1300.0, 160.0, 40.0, 0.0, 0.0, 11.0),
        (1420.0, 180.0, 40.0, 0.0, 0.0, 14.0),
        (1480.0, 190.0, 45.0, 0.0, 0.0, 16.0),
        (1520.0, 185.0, 80.0, 6.0, 40.0, 22.0),
        (1600.0, 190.0, 90.0, 8.0, 46.0, 28.0),
        (1650.0, 195.0, 120.0, 8.0, 48.0, 34.0),
    ]
    .iter()
    .enumerate()
    {
        tsh_comps.push(mk_tsh(&format!("t2_{i}"), 2, ar, life, res, pdr, a2e, false, price));
    }
    // 1S non-Eldra cohort (cheaper than 2S)
    for (i, &(ar, price)) in [(900.0, 1.0), (1100.0, 1.8), (1300.0, 3.0), (1450.0, 4.5)]
        .iter()
        .enumerate()
    {
        tsh_comps.push(mk_tsh(&format!("t1_{i}"), 1, ar, 160.0, 35.0, 0.0, 0.0, false, price));
    }
    // 2S Eldra Bloodmark cohort (legal 3-suffix shields: PDR + Armour-to-Ele + Eldra Bloodmark)
    for (i, &(ar, price)) in [(1150.0, 26.0), (1350.0, 34.0), (1500.0, 44.0), (1600.0, 52.0)]
        .iter()
        .enumerate()
    {
        tsh_comps.push(mk_tsh(&format!("te_{i}"), 2, ar, 180.0, 0.0, 7.0, 45.0, true, price));
    }

    let val_tsh = LiveSurfaceValuator::from_listings("Tower Shield", tsh_comps);
    let meta_crest = ItemMeta {
        slot_id: SLOT_SHIELD,
        base_ar: 145,
        base_es: 40,
        base_ev: 0,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    assert!(val_tsh.covers_item(&meta_t));
    assert!(!val_tsh.covers_item(&meta_crest), "Tower Shield surface must NOT cover Crest Shield");

    // Sample `2S 1,450 AR + T1 Life` Tawhoan Tower Shield (proj AR = (264+245)*(1+1.00+0.36)*1.20 = 1442)
    let st_sample_basic = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 1, 75, 245, 0),
        pack_mod(0, FAM_PCT_AR, 1, 75, 100, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 70, 188, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 42, 0),
    ]);
    let (_, v_sample) = val_tsh
        .eval_state_checked(&st_sample_basic, &meta_t)
        .expect("2S 1,450 AR + T1 Life Tawhoan Tower Shield must evaluate live");
    assert!(
        (11.0..=20.0).contains(&v_sample),
        "Sample 2S ~1,450 AR + T1 Life Tawhoan Tower Shield must price realistically (11..20d), got {v_sample:.2}d"
    );

    // Monotonicity checks: lower AR < sample < +PDR +MaxRes +Armour-to-Ele < +Eldra Bloodmark
    let st_low_ar = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 3, 60, 120, 0),
        pack_mod(0, FAM_PCT_AR, 3, 60, 65, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 70, 188, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 42, 0),
    ]);
    let st_no_life = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 1, 75, 245, 0),
        pack_mod(0, FAM_PCT_AR, 1, 75, 100, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 42, 0),
    ]);
    let st_chase_suffix = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 1, 75, 245, 0),
        pack_mod(0, FAM_PCT_AR, 1, 75, 100, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 70, 188, 0),
        pack_mod(1, FAM_PHYS_PCT, 1, 77, 8, 0),
        pack_mod(1, FAM_SPELL_DMG, 1, 81, 46, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 81, 90, 0), // +2% All Max Ele Res
    ]);
    let st_eldra = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 1, 75, 245, 0),
        pack_mod(0, FAM_PCT_AR, 1, 75, 100, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 70, 188, 0),
        pack_mod(1, FAM_PHYS_PCT, 1, 77, 8, 0),
        pack_mod(1, FAM_SPELL_DMG, 1, 81, 46, 0),
        pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC),
    ]);

    let (_, v_low_ar) = val_tsh.eval_state_checked(&st_low_ar, &meta_t).unwrap();
    let (_, v_no_life) = val_tsh.eval_state_checked(&st_no_life, &meta_t).unwrap();
    let (_, v_chase) = val_tsh.eval_state_checked(&st_chase_suffix, &meta_t).unwrap();
    let (_, v_eldra) = val_tsh.eval_state_checked(&st_eldra, &meta_t).unwrap();
    assert!(
        v_sample > v_low_ar,
        "Higher AR ({v_sample:.2}d) must beat lower AR ({v_low_ar:.2}d)"
    );
    assert!(
        v_sample > v_no_life,
        "T1 Life ({v_sample:.2}d) must beat 0 Life ({v_no_life:.2}d)"
    );
    assert!(
        v_chase > v_sample,
        "PDR + Armour-to-Ele + Max Res ({v_chase:.2}d) must beat basic res ({v_sample:.2}d)"
    );
    assert!(
        v_eldra > v_chase,
        "Eldra Bloodmark Tower Shield ({v_eldra:.2}d) must beat non-Eldra ({v_chase:.2}d)"
    );

    // Strata summaries & matching_comps work cleanly
    let summaries = val_tsh.strata_summaries();
    assert!(summaries.iter().any(|s| s.label == "2S Tower Shield"));
    assert!(summaries.iter().any(|s| s.label == "2S Tower Shield · Eldra"));
    assert!(!val_tsh.matching_comps(&st_sample_basic, &meta_t, 5).is_empty());

    // 4. Crest Shield valuation: covers_item isolation + monotonic AR/ES & Eldra valuation
    let mut csh_comps = Vec::new();
    for (i, &(comb, life, res, price)) in [
        (750.0, 100.0, 35.0, 2.5),
        (950.0, 140.0, 50.0, 5.0),
        (1150.0, 165.0, 60.0, 9.0),
        (1350.0, 180.0, 80.0, 15.0),
        (1500.0, 190.0, 110.0, 22.0),
    ]
    .iter()
    .enumerate()
    {
        csh_comps.push(SurfaceListing {
            id: format!("c2_{i}"),
            name: format!("Crest {i}"),
            base_type: "Blacksteel Crest Shield".into(),
            ilvl: 82,
            sockets: 2,
            listed_es: comb,
            proj_es: comb,
            max_life: life,
            ele_res: res,
            eff_res_score: compute_shield_suffix_score(life, res, 0.0, 0.0, 20.0, 0.0, 0.0, 0.0, false),
            price_div: price,
            source_query: "csh_2s_es100".into(),
            ..Default::default()
        });
    }
    let val_csh = LiveSurfaceValuator::from_listings("Crest Shield", csh_comps);
    assert!(val_csh.covers_item(&meta_crest));
    assert!(!val_csh.covers_item(&meta_t), "Crest Shield surface must NOT cover Tower Shield");

    let st_crest_mid = CraftState::from_slice(&[
        pack_mod(0, FAM_PCT_AR_ES, 2, 65, 75, 0),
        pack_mod(0, FAM_GOOD_LIFE, 2, 65, 140, 0),
        pack_mod(1, FAM_ALL_RES, 1, 80, 54, 0),
    ]);
    let st_crest_hi = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 1, 65, 138, 0),
        pack_mod(0, FAM_PCT_AR_ES, 1, 75, 104, 0),
        pack_mod(0, FAM_GOOD_LIFE, 1, 70, 188, 0),
        pack_mod(1, FAM_ALL_RES, 1, 80, 54, 0),
        pack_mod(1, FAM_ES_RECHARGE, 1, 81, 26, 0),
        pack_mod(1, FAM_BOW_PROJ_DMG, 1, 65, 25, 0),
    ]);
    let (_, v_c_mid) = val_csh.eval_state_checked(&st_crest_mid, &meta_crest).unwrap();
    let (_, v_c_hi) = val_csh.eval_state_checked(&st_crest_hi, &meta_crest).unwrap();
    assert!(
        v_c_hi > v_c_mid + 5.0,
        "High AR+ES + Life + All Res Crest Shield ({v_c_hi:.2}d) must strongly outvalue mid Crest Shield ({v_c_mid:.2}d)"
    );
}

#[test]
fn gloves_dex_int_melee2_behemoth_talons_monotonic_es_no_fake_rib_jump() {
    // Regression test for live `Behemoth Talons` (Vaal Wraps, Gloves (DEX/INT), 2S, +2 Melee,
    // 60% Horror, [F] Mana, T2 85% EV/ES, T2 11-26 Flat Phys):
    // In a sparse 8-comp (2S, +2 Melee, Horror) stratum where the 3 most expensive comps
    // (160d/210d/350d) sit at low ES (49..54 ES), a tight pure-ES kernel penalized 78..99 ES
    // gloves so severely that deleting T2 85% EV/ES (78 -> 51 ES) created a fake +40d jump
    // and made Ancient Rib / Omen of Light look profitable on T2/T1 EV/ES prefixes!
    let live_comps = [
        (30.0, 49.0, 0.0, 33.0, 0.0, 83.0),
        (34.0, 80.0, 147.0, 16.0, 0.0, 65.0),
        (35.0, 45.0, 0.0, 62.0, 0.0, 83.0),
        (59.0, 174.0, 34.0, 0.0, 0.0, 58.0),
        (90.0, 95.0, 124.0, 16.0, 0.0, 79.0),
        (160.0, 51.0, 137.0, 28.0, 31.0, 64.0),
        (210.0, 49.0, 0.0, 75.0, 0.0, 62.0),
        (350.0, 54.0, 0.0, 76.0, 0.0, 103.0),
    ]
    .iter()
    .enumerate()
    .map(|(i, &(price, es, life, flat_atk, crit, res))| SurfaceListing {
        id: format!("gdi_bt_{i}"),
        name: format!("Vaal Wraps {i}"),
        base_type: "Vaal Wraps".into(),
        ilvl: 82,
        sockets: 2,
        has_horror: true,
        melee_skills: 2,
        listed_es: es,
        proj_es: es,
        max_life: life,
        flat_atk_dmg: flat_atk,
        crit_score: crit,
        eff_res_score: res,
        price_div: price,
        source_query: "g2_hyb_melee2_horror".into(),
        ..Default::default()
    })
    .collect::<Vec<_>>();

    let val = LiveSurfaceValuator::from_listings("Gloves (DEX/INT)", live_comps);
    let meta = ItemMeta {
        slot_id: SLOT_GLOVES,
        ilvl: 80,
        sockets: 2,
        base_es: 23,
        base_ev: 80,
        fractured_item: true,
        ..Default::default()
    };

    // Base state: [F] Mana + T2 Flat Phys + +2 Melee + +30 Dex + 60% Horror
    let st_51_es_brick = CraftState::from_slice(&[
        pack_mod(0, FAM_DEAD_P, 2, 70, 0, FLG_FRAC),
        pack_mod(0, FAM_FLAT_ATK, 2, 70, 18, 0),
        pack_mod(0, FAM_DEAD_P, 5, 40, 0, FLG_DESEC),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_GOOD_INT, 3, 66, 30, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    // Adding T2 85% EV/ES (Behemoth Talons as-is, ~78 ES)
    let st_78_es_asis = CraftState::from_slice(&[
        pack_mod(0, FAM_DEAD_P, 2, 70, 0, FLG_FRAC),
        pack_mod(0, FAM_FLAT_ATK, 2, 70, 18, 0),
        pack_mod(0, FAM_PCT_EV_ES, 2, 70, 85, 0),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_GOOD_INT, 3, 66, 30, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    // Adding T1 Flat EV/ES (~99 ES)
    let st_99_es_flat = CraftState::from_slice(&[
        pack_mod(0, FAM_DEAD_P, 2, 70, 0, FLG_FRAC),
        pack_mod(0, FAM_FLAT_ATK, 2, 70, 18, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 75, 26, FLG_DESEC),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_GOOD_INT, 3, 66, 30, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);
    // Double-flat (51 ES + T1 Flat Fire)
    let st_51_es_dbl_flat = CraftState::from_slice(&[
        pack_mod(0, FAM_DEAD_P, 2, 70, 0, FLG_FRAC),
        pack_mod(0, FAM_FLAT_ATK, 2, 70, 18, 0),
        pack_mod(0, FAM_FLAT_ELE, 1, 75, 36, FLG_DESEC),
        pack_mod(1, FAM_MELEE_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_GOOD_INT, 3, 66, 30, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
    ]);

    let (_, v51) = val.eval_state_checked(&st_51_es_brick, &meta).unwrap();
    let (_, v78) = val.eval_state_checked(&st_78_es_asis, &meta).unwrap();
    let (_, v99) = val.eval_state_checked(&st_99_es_flat, &meta).unwrap();
    let (_, v_dbl) = val.eval_state_checked(&st_51_es_dbl_flat, &meta).unwrap();

    assert!(
        v78 >= v51,
        "Keeping T2 85% EV/ES (78 ES: {v78:.2}d) must NOT be worth less than bricked 51 ES ({v51:.2}d)"
    );
    assert!(
        v99 >= v78,
        "Higher 99 ES Flat EV/ES ({v99:.2}d) must NOT drop below 78 ES ({v78:.2}d)"
    );
    assert!(
        v_dbl < 50.0,
        "Double-flat 51 ES ({v_dbl:.2}d) must not explode to 70d+ off two distant 210d/350d comps"
    );
}

#[test]
fn low_es_focus_stays_grounded_when_stratum_floor_is_junk_instead_of_escaping_to_gbdt() {
    // Regression for live Focus "Honour Spell" (258 proj ES, 0 Cast Speed, 0 +Skill):
    // When Focus mk(0,0) comps at 360-400 ES are ALREADY 1c (0.04d <= 0.15d), a 258 ES Focus
    // must stay grounded on the Live Surface at <= 0.05d instead of returning None and locking
    // the Expectimax tree onto unscaled GBDT (which hallucinated Transcendent Alloy -> EV 2.13d).
    let mut comps = Vec::new();
    for (i, &(es, price)) in [
        (360.0, 0.02),
        (375.0, 0.03),
        (385.0, 0.04),
        (395.0, 0.04),
        (410.0, 0.05),
        (430.0, 0.08),
    ]
    .iter()
    .enumerate()
    {
        comps.push(SurfaceListing {
            id: format!("f_junk_{i}"),
            name: format!("JunkFocus {i}"),
            base_type: "Sacred Focus".into(),
            ilvl: 82,
            sockets: 1,
            listed_es: es,
            proj_es: es,
            cast_speed: 24.0,
            price_div: price,
            source_query: "f_es360_cast_crit".into(),
            ..Default::default()
        });
    }
    let val = LiveSurfaceValuator::from_listings("Focus", comps);
    let meta = ItemMeta {
        slot_id: SLOT_FOCUS,
        base_es: 81,
        ilvl: 82,
        sockets: 1,
        actual_es: 188.0,
        ..ItemMeta::default()
    };
    let st_low_es = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 3, 60, 67, FLG_FRAC),
        pack_mod(0, FAM_HYB_MANA, 3, 46, 27, FLG_FRAC),
        pack_mod(0, FAM_GOOD_MANA, 1, 70, 155, 0),
        pack_mod(1, FAM_ES_RECHARGE, 2, 66, 22, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 82, 42, 0),
        pack_mod(1, FAM_GOOD_INT, 1, 74, 32, 0),
    ]);
    let (_, fair) = val
        .eval_state_checked(&st_low_es, &meta)
        .expect("258 ES Focus below a 1c (<= 0.15d) stratum floor MUST stay grounded on Live Surface (never None -> GBDT!)");
    assert!(
        fair <= 0.08,
        "258 ES non-caster Focus below 360 ES 1c comps must evaluate <= 0.08d, got {fair:.2}d"
    );
}

#[test]
fn low_ar_1s_tower_shield_miracle_fend_evaluates_at_junk_floor_not_15d_poison() {
    // Regression for live 1S 603 AR Blacksteel Tower Shield "Miracle Fend":
    // With retired `tsh_endgame_15d` pruned on load, 1S 603 AR Tower Shield sits below
    // 1S 800-1400 AR comps (0.01-0.08d) and MUST evaluate <= 0.05d (never 11.84d!).
    let mut comps = Vec::new();
    for (i, &(ar, price)) in [
        (820.0, 0.01),
        (900.0, 0.01),
        (1020.0, 0.01),
        (1150.0, 0.02),
        (1250.0, 0.06),
        (1380.0, 0.10),
    ]
    .iter()
    .enumerate()
    {
        comps.push(SurfaceListing {
            id: format!("t1s_{i}"),
            name: format!("Tower1S {i}"),
            base_type: "Blacksteel Tower Shield".into(),
            ilvl: 80,
            sockets: 1,
            listed_es: ar,
            proj_es: ar,
            price_div: price,
            source_query: "tsh_1s_ar800".into(),
            ..Default::default()
        });
    }
    let val = LiveSurfaceValuator::from_listings("Tower Shield", comps);
    let meta = ItemMeta {
        slot_id: SLOT_SHIELD,
        base_ar: 247,
        ilvl: 79,
        sockets: 1,
        actual_ar: 603.0,
        actual_quality: 20,
        ..ItemMeta::default()
    };
    let st_miracle = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_AR, 5, 50, 132, 0),
        pack_mod(0, FAM_PCT_AR, 2, 65, 37, 0),
        pack_mod(0, FAM_DEAD_P, 2, 60, 22, FLG_CRAFTED),
        pack_mod(1, FAM_GOOD_RES, 5, 40, 21, FLG_FRAC),
        pack_mod(1, FAM_SPELL_DMG, 4, 55, 28, 0),
        pack_mod(1, FAM_GOOD_RES, 5, 40, 23, FLG_DESEC),
    ]);
    let (_, fair) = val
        .eval_state_checked(&st_miracle, &meta)
        .expect("1S 603 AR Tower Shield below 1c 1S stratum floor must stay grounded on Live Surface");
    assert!(
        fair <= 0.05,
        "1S 603 AR Miracle Fend Tower Shield must evaluate <= 0.05d (~1c), got {fair:.2}d"
    );
}

#[test]
fn systemic_anti_hallucination_subtier_items_never_escape_to_gbdt() {
    // Regression guard across Wand (+2 Spell), Sceptre (+0 Minion), and Amulet (+0 Skill Gold):
    // Sub-tier items on Live-Surface slots MUST stay grounded inside the Live Surface rather than
    // returning `None` and escaping into stale inflated GBDT!

    // 1. Wand: `+2 Phys Spell` when surface only has `wd_spell4` (1ex) and `wd_spell5` (50d)
    let wd_comps: Vec<SurfaceListing> = (0..6)
        .map(|i| SurfaceListing {
            id: format!("wd4_{i}"),
            name: format!("Wand4 {i}"),
            base_type: "Dueling Wand".into(),
            ilvl: 80,
            spell_skills: 4,
            proj_es: 20.0 + (i as f64) * 5.0,
            eff_res_score: 15.0 + (i as f64) * 4.0,
            price_div: 0.005,
            source_query: "wd_spell4".into(),
            ..Default::default()
        })
        .collect();
    let wd_val = LiveSurfaceValuator::from_listings("Wand", wd_comps);
    let wd_meta = ItemMeta {
        slot_id: SLOT_WAND,
        ilvl: 69,
        ..ItemMeta::default()
    };
    let st_wd2 = CraftState::from_slice(&[
        pack_mod(0, FAM_SPELL_LVL, 3, 55, 2, 0),
        pack_mod(1, FAM_SPELL_DMG, 1, 72, 23, FLG_CRAFTED),
    ]);
    let (_, wd_fair) = wd_val
        .eval_state_checked(&st_wd2, &wd_meta)
        .expect("+2 Spell Wand must stay grounded below +4 Spell Wand floor");
    assert!(
        wd_fair <= 0.02,
        "+2 Spell Wand below 1ex +4 Spell Wands must be <= 0.02d, got {wd_fair:.3}d"
    );

    // 2. Sceptre: `+0 Minion` Omen Sceptre (`100` Spirit, high Ally stats `eff_res >= 65`)
    let sc_comps: Vec<SurfaceListing> = (0..6)
        .map(|i| SurfaceListing {
            id: format!("sc4_{i}"),
            name: format!("Sceptre4 {i}"),
            base_type: "Omen Sceptre".into(),
            ilvl: 80,
            minion_skills: 4,
            spirit: 145.0 + (i as f64) * 5.0,
            proj_es: 145.0 + (i as f64) * 5.0,
            eff_res_score: 25.0 + (i as f64) * 5.0,
            price_div: 1.0,
            source_query: "sc_m4_spirit".into(),
            ..Default::default()
        })
        .collect();
    let sc_val = LiveSurfaceValuator::from_listings("Sceptre", sc_comps);
    let sc_meta = ItemMeta {
        slot_id: SLOT_SCEPTRE,
        ilvl: 80,
        sceptre_base_tier: 1,
        actual_es: 100.0,
        ..ItemMeta::default()
    };
    let st_sc0 = CraftState::from_slice(&[
        pack_mod(0, FAM_SPELL_DMG, 1, 75, 45, 0),
        pack_mod(1, FAM_CRIT_CHANCE, 1, 75, 36, 0),
    ]);
    let (_, sc_fair) = sc_val
        .eval_state_checked(&st_sc0, &sc_meta)
        .expect("+0 Minion 100-Spirit Omen Sceptre must stay grounded on Live Surface");
    assert!(
        sc_fair <= 0.35,
        "+0 Minion 100-Spirit Omen Sceptre must stay <= 0.35d, got {sc_fair:.2}d"
    );

    // 3. Amulet: `+0 Skill` Gold Amulet with 41% Rarity when partial surface lacks `a_gold_rarity_spirit`
    let am_comps: Vec<SurfaceListing> = (0..6)
        .map(|i| SurfaceListing {
            id: format!("am0_{i}"),
            name: format!("Amu0 {i}"),
            base_type: "Solar Amulet".into(),
            ilvl: 75,
            spirit: 45.0 + (i as f64),
            proj_es: 45.0 + (i as f64),
            eff_res_score: 30.0 + (i as f64) * 10.0,
            price_div: 0.01,
            source_query: "a_spirit45".into(),
            ..Default::default()
        })
        .collect();
    let am_val = LiveSurfaceValuator::from_listings("Amulet", am_comps);
    let am_meta = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 68,
        ..ItemMeta::default()
    };
    let st_am0 = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 3, 55, 42, 0),
        pack_mod(0, FAM_GOOD_LIFE, 3, 55, 116, 0),
        pack_mod(1, FAM_GOOD_RARITY, 1, 40, 41, 0),
        pack_mod(1, FAM_GOOD_INT, 2, 60, 55, 0),
    ]);
    let (_, am_fair) = am_val
        .eval_state_checked(&st_am0, &am_meta)
        .expect("+0 Skill Gold Amulet must stay grounded in mk(0) even if rarity query missing");
    assert!(
        am_fair <= 0.25,
        "+0 Skill 42-Spirit Gold Amulet must NOT escape to 7.61d GBDT, got {am_fair:.2}d"
    );
}



