//! Unit and regression tests for `live_surface` (all existing invariants + Wave B2 accuracy,
//! lockfile pacing, resumable warming, survivorship quantiles, age decay, Ring/Belt/Focus/STR
//! Gloves/Sceptre/Body/Quiver/Amulet coverage, and hot-loop performance guards).

#![forbid(unsafe_code)]

mod armour;
mod jewellery;
mod surface_and_perf;
mod weapons;

use super::parse::compute_focus_suffix_score;
use super::types::{SurfaceListing, now_epoch_millis};
use std::fs;

pub(super) fn make_listing(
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


pub(super) fn make_glove_listing(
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


pub(super) fn make_focus_listing(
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


// =========================================================================
// Wave B2 Regression & Accuracy Test Suite
// =========================================================================

pub(super) fn wave_b2_temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "poe2-wave-b2-{tag}-{}-{}",
        std::process::id(),
        now_epoch_millis()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

