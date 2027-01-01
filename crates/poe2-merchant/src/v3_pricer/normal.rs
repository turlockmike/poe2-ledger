//! Normal crafting base Stage A fast-path pricing for [`super::stage_a_price_item_v3`].
//!
//! Anchors uncorrupted `Rarity: Normal` crafting bases to per-league `normal_base_prices.json`
//! while calibrating `as_is_ml_div` against `LocalFactorModel` on the canonical
//! `max(Normal raw, Magic 0-mod raw, Magic 0-mod Q20+Greater-Iron projected)` basis so minor
//! Q0 base-roll differences (e.g. `Ancestral Tiara` `ES: 109` vs `ES: 112`) and `"Exceptional "`
//! name prefixes never produce cliffs in `normal_magic_scale`.

use super::{
    StageAPriceResult, V3PriceRequest, V3PriceSource, V3PriceVerdict, now_epoch_secs, round_4dp,
};
use crate::history::hash_item_text;
use crate::local_model::{
    LocalFactorModel, ModelOverridesFile, load_local_factor_model_cached_arc,
    load_model_overrides_cached_arc,
};
use crate::normal_bases::load_normal_base_prices_cached_arc;
use crate::poe2price::{
    Poe2PriceEstimate, normalize_ctrl_alt_c_for_poe2price,
    projected_defences_preserving_non_iron_runes,
};
use poe2_craft_solver::{ParsedItem, is_attack_weapon_slot, state_from_parsed};
use std::time::Instant;

/// Evaluate `LocalFactorModel`'s uncalibrated baseline for a clean Normal/Magic base across BOTH
/// its raw Q0 header AND its `Q20 + Greater Iron` projected header (`projected_defences_preserving_non_iron_runes`).
///
/// Crucially, `project_unfinished_defences_for_poe2price` intentionally returns `None` for non-Rare
/// items, so calling it directly on `Normal`/`Magic` previously skipped projection and exposed a
/// 45% GBDT cliff between `ES: 109` (`Exceptional Ancestral Tiara` base ES) and `ES: 112`.
/// Projecting the parsed header fields directly aligns every Normal base roll (`109` and `112` ->
/// `178 ES`) onto one consistent reference scale!
fn eval_clean_base_with_q20_projection(
    model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    txt: &str,
    item: &ParsedItem,
    eff_epd: f64,
    proj: (i32, i32, i32, bool, u8, i32, i32, i32),
) -> f64 {
    let (proj_a, proj_b, proj_c, is_atk_weapon, meta_sockets, base_es, base_ev, base_ar) = proj;
    let mut best = model.predict_item_local_scalar(
        overrides,
        &item.slot_key,
        &item.base_type,
        txt,
        item,
        eff_epd,
    );
    let mut pp = item.clone();
    pp.quality = pp.quality.max(20);
    pp.sockets = pp.sockets.max(meta_sockets);
    let mut changed = pp.quality > item.quality || pp.sockets > item.sockets;
    if is_atk_weapon {
        if proj_a > 0 && f64::from(proj_a) > pp.total_dps {
            pp.total_dps = f64::from(proj_a);
            changed = true;
        }
        if proj_b > 0 && f64::from(proj_b) > pp.phys_dps {
            pp.phys_dps = f64::from(proj_b);
            changed = true;
        }
    } else {
        if (pp.energy_shield > 0 || base_es > 0) && proj_a > pp.energy_shield {
            pp.energy_shield = proj_a;
            changed = true;
        }
        if (pp.evasion > 0 || base_ev > 0) && proj_b > pp.evasion {
            pp.evasion = proj_b;
            changed = true;
        }
        if (pp.armour > 0 || base_ar > 0) && proj_c > pp.armour {
            pp.armour = proj_c;
            changed = true;
        }
    }
    if changed {
        let proj_div = model.predict_item_local_scalar(
            overrides,
            &pp.slot_key,
            &pp.base_type,
            txt,
            &pp,
            eff_epd,
        );
        if proj_div.is_finite() && proj_div > best {
            best = proj_div;
        }
    }
    if best.is_finite() { best } else { 0.0 }
}

fn build_normal_base_verdict(
    req: &V3PriceRequest,
    parsed: &ParsedItem,
    hit: &crate::normal_bases::NormalBasePriceLookup,
    as_is_ml_div: f64,
    eff_epd: f64,
    es_pair: (Option<i32>, Option<i32>, u64),
) -> V3PriceVerdict {
    let (observed_es, projected_es, elapsed_ms) = es_pair;
    let norm_hash = hash_item_text(&normalize_ctrl_alt_c_for_poe2price(&req.item_text));
    let est = Poe2PriceEstimate {
        schema_version: crate::poe2price::POE2PRICE_SCHEMA_VERSION,
        league: req.league.clone(),
        item_hash: norm_hash,
        item_name: parsed.base_type.clone(),
        price_ex: round_4dp(hit.fair_div * eff_epd),
        low_ex: round_4dp(hit.fast_div * eff_epd),
        high_ex: round_4dp(hit.fair_div * eff_epd),
        price_div: hit.fair_div,
        low_div: hit.fast_div,
        high_div: hit.fair_div,
        confidence: u32::from(hit.confidence),
        mod_factors: Vec::new(),
        unseen_mods: Vec::new(),
        fetched_at_utc: String::new(),
        fetched_at_epoch_s: now_epoch_secs(),
        from_cache: true,
    };
    V3PriceVerdict {
        fair_div: hit.fair_div,
        fast_div: hit.fast_div,
        as_is_ml_div,
        projected_ml_div: None,
        ml_estimate: Some(est),
        live_comps: None,
        source: V3PriceSource::LocalModel,
        reliability: hit.reliability,
        projected_es,
        observed_es,
        unfinished_finish_note: None,
        liquidity_factor: 1.0,
        liquidity_note: Some(hit.note.clone()),
        comp_bracket: None,
        dominance_note: None,
        elapsed_ms,
    }
}

/// Try to price an uncorrupted `Rarity: Normal` crafting base via per-league
/// `normal_base_prices.json`. Returns `None` when the item is not a Normal base or has no table hit.
pub(super) fn try_stage_a_normal_base(
    req: &V3PriceRequest,
    parsed: &ParsedItem,
    started_at: Instant,
) -> Option<StageAPriceResult> {
    if parsed.corrupted || !parsed.rarity.eq_ignore_ascii_case("Normal") {
        return None;
    }
    let normal_table = load_normal_base_prices_cached_arc(&req.league_dir);
    let hit = normal_table.lookup(
        &parsed.base_type,
        &parsed.slot_key,
        parsed.ilvl,
        parsed.sockets,
        parsed.quality,
        now_epoch_secs(),
    )?;

    let eff_epd = if req.ex_per_div.is_finite() && req.ex_per_div > 0.0 {
        req.ex_per_div
    } else {
        250.0
    };
    let local_model = req
        .preloaded_model
        .clone()
        .unwrap_or_else(|| load_local_factor_model_cached_arc(&req.league_dir, &req.league));
    let overrides = req
        .preloaded_overrides
        .clone()
        .unwrap_or_else(|| load_model_overrides_cached_arc(&req.league_dir));

    let (_root, meta) = state_from_parsed(parsed);
    let is_atk_weapon = is_attack_weapon_slot(meta.slot_id);
    let (proj_a, proj_b, proj_c, _) =
        projected_defences_preserving_non_iron_runes(parsed, false);
    let observed_es = (!is_atk_weapon && parsed.energy_shield > 0).then_some(parsed.energy_shield);
    let projected_es = (!is_atk_weapon
        && (parsed.energy_shield > 0 || meta.base_es > 0)
        && proj_a > 0)
        .then_some(proj_a.max(parsed.energy_shield));

    let proj_args = (
        proj_a,
        proj_b,
        proj_c,
        is_atk_weapon,
        meta.sockets,
        meta.base_es,
        meta.base_ev,
        meta.base_ar,
    );
    let normal_ml_div = eval_clean_base_with_q20_projection(
        &local_model,
        &overrides,
        &req.item_text,
        parsed,
        eff_epd,
        proj_args,
    );
    let magic_0mod_txt = crate::craft_advisor::synth::set_item_rarity_and_base(
        &req.item_text,
        "Magic",
        &parsed.base_type,
    );
    let mut magic_0mod_parsed = parsed.clone();
    magic_0mod_parsed.rarity = "Magic".to_string();
    let magic_0mod_ml_div = eval_clean_base_with_q20_projection(
        &local_model,
        &overrides,
        &magic_0mod_txt,
        &magic_0mod_parsed,
        eff_epd,
        proj_args,
    );
    let raw_ml_div = normal_ml_div.max(magic_0mod_ml_div);
    let as_is_ml_div = if raw_ml_div.is_finite() && raw_ml_div > 0.0 {
        round_4dp(raw_ml_div)
    } else {
        hit.fair_div
    };

    let preliminary_verdict = build_normal_base_verdict(
        req,
        parsed,
        &hit,
        as_is_ml_div,
        eff_epd,
        (observed_es, projected_es, started_at.elapsed().as_millis() as u64),
    );
    let ask_staleness_slope = local_model.ask_staleness_slope;
    Some(StageAPriceResult {
        parsed: parsed.clone(),
        is_unique: false,
        preliminary_verdict,
        proj_text: None,
        proj_parsed: None,
        finish_cost_div: 0.0,
        ask_staleness_slope,
        local_model: Some(local_model),
        overrides: Some(overrides),
        normal_base_hit: Some(hit),
        started_at,
    })
}
