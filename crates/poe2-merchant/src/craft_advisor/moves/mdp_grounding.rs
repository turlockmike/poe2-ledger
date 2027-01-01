//! Empirical same-base ceiling and majority-unpaid-affix comp-bracket grounding for
//! [`super::mdp_policy`].
//!
//! Pure game-rules & empirical market-data grounding (zero hardcoded base names or mod lists):
//! 1. [`apply_unpaid_ceiling_bracket_guard`] flags bare synthesized MDP targets whose comp bracket
//!    has `n_floor == 0` and either `n_near == 0` or a majority (`>= 50%`) of comps carrying
//!    unpaid extra chase affixes (`n_unpaid_mod_ceiling * 2 >= total_comps`), capping their
//!    target price to `<= 0.50 * ceiling_min_div`.
//! 2. [`empirical_same_base_comp_ceiling_div`] computes the socket-compatible, chase-unconfounded
//!    80th-percentile clearing-price ceiling directly from `slot_model.comp_prototypes`.
//! 3. [`ground_sub_top_base_target_div`] applies that same-base ceiling and rejects speculative
//!    high-cost (`> 10x` clean base floor and `> 5d`) MDP targets on sub-top bases that lack
//!    empirical same-base market liquidity (`< 5` comps in the active socket tier).

#![forbid(unsafe_code)]

use crate::gbdt::{
    GBDT_AFFIX_COUNT_FEAT, GBDT_EXC_SOCKETS_FEAT, is_gbdt_header_or_rarity_feature,
    is_gbdt_structural_feature,
};
use crate::local_model::{CompBracketSummary, SlotFactorModel};
use std::collections::HashSet;

#[inline]
fn round_4dp(v: f64) -> f64 {
    if v.is_finite() {
        let r = (v * 10_000.0).round() * 0.0001;
        if r == 0.0 { 0.0 } else { r }
    } else {
        0.0
    }
}

/// Guard a synthesized bare MDP target against inheriting 6-mod finished comp prices when
/// `n_floor == 0 && n_unpaid_mod_ceiling > 0` and either `n_near == 0` or a majority (`>= 50%`)
/// of the comp bracket carries unpaid extra chase affixes.
pub fn apply_unpaid_ceiling_bracket_guard(
    price_div: f64,
    comp_bracket: Option<&CompBracketSummary>,
) -> (f64, bool) {
    let mut out = price_div;
    let mut pure_ceiling_only = false;
    if let Some(cb) = comp_bracket {
        let total_comps = cb.n_floor + cb.n_near + cb.n_ceiling;
        let majority_unpaid_ceiling = cb.n_unpaid_mod_ceiling > 0
            && (cb.n_near == 0 || cb.n_unpaid_mod_ceiling * 2 >= total_comps);
        if cb.n_floor == 0 && majority_unpaid_ceiling {
            pure_ceiling_only = true;
            if let Some(cm) = cb.ceiling_min_div
                && cm.is_finite()
                && cm > 0.0
            {
                out = out.min(round_4dp(cm * 0.50));
            }
        }
    }
    (out, pure_ceiling_only)
}

/// Empirical socket-compatible clearing-price ceiling (80th percentile, excluding the single
/// highest aspirational outlier when `n >= 5`) for `base_type` directly from `slot_model`'s
/// training-fold `comp_prototypes`, strictly excluding:
/// 1. `+1S` Exceptional comps whenever the queried item is non-exceptional (`!item_is_exc_sockets`),
/// 2. Comps whose price is driven by unpaid high-value chase affixes (`extra_pos_log_lift >= 0.65`)
///    outside the synthesized archetype target's own affix features (so `+2 Melee` / `Horror`
///    comps NEVER inflate the ceiling of a pure-defence target!).
pub fn empirical_same_base_comp_ceiling_div(
    slot_model: &SlotFactorModel,
    base_type: &str,
    item_is_exc_sockets: bool,
    target_affix_keys_lower: Option<&HashSet<String>>,
    ex_per_div: f64,
) -> Option<f64> {
    let epd = if ex_per_div.is_finite() && ex_per_div > 0.0 {
        ex_per_div
    } else {
        250.0
    };
    let clean_base = poe2_craft_solver::strip_base_prefixes(base_type).trim();
    let base_id = slot_model
        .comp_base_types
        .iter()
        .position(|b| b.eq_ignore_ascii_case(clean_base))? as u16;
    let exc_sock_fids: [Option<u16>; 2] = [
        slot_model
            .comp_feature_vocab
            .iter()
            .position(|f| f.eq_ignore_ascii_case("rune sockets: #"))
            .map(|i| i as u16),
        slot_model
            .comp_feature_vocab
            .iter()
            .position(|f| f == GBDT_EXC_SOCKETS_FEAT)
            .map(|i| i as u16),
    ];

    let mut all_prices: Vec<f64> = Vec::new();
    let mut unconfounded_prices: Vec<f64> = Vec::new();
    let mut n_finished_protos: usize = 0;
    for proto in &slot_model.comp_prototypes {
        if proto.base_type_id != base_id {
            continue;
        }
        if exc_sock_fids.iter().any(Option::is_some) {
            let proto_is_exc = exc_sock_fids.iter().flatten().any(|&fid| {
                proto
                    .val_feats
                    .binary_search_by_key(&fid, |&(id, _)| id)
                    .is_ok()
            });
            if item_is_exc_sockets != proto_is_exc {
                continue;
            }
        }
        let price = f64::from(proto.ln_clear_ex).exp() / epd;
        if !price.is_finite() || price <= 0.0 {
            continue;
        }
        all_prices.push(price);

        if let Some(target_keys) = target_affix_keys_lower {
            let mut extra_pos_log_lift = 0.0_f32;
            let mut proto_affix_count = 0usize;
            let mut proto_recorded_affix_count = 0usize;
            for &(fid, lm) in &proto.val_feats {
                let Some(fk) = slot_model.comp_feature_vocab.get(fid as usize) else {
                    continue;
                };
                if fk == GBDT_AFFIX_COUNT_FEAT {
                    proto_recorded_affix_count = lm.round().clamp(0.0, 12.0) as usize;
                    continue;
                }
                if is_gbdt_header_or_rarity_feature(fk) || is_gbdt_structural_feature(fk) {
                    continue;
                }
                proto_affix_count += 1;
                if lm > 0.0 && !target_keys.contains(&fk.to_ascii_lowercase()) {
                    extra_pos_log_lift += lm;
                }
            }
            let eff_p_affix = proto_recorded_affix_count.max(proto_affix_count);
            let has_unpaid_extra_affixes =
                target_keys.len() <= 3 && eff_p_affix >= target_keys.len() + 2;
            if has_unpaid_extra_affixes {
                n_finished_protos += 1;
            }
            if extra_pos_log_lift < 0.65 && !has_unpaid_extra_affixes {
                unconfounded_prices.push(price);
            }
        }
    }

    if unconfounded_prices.len() >= 3 {
        unconfounded_prices.sort_by(f64::total_cmp);
        let idx = if unconfounded_prices.len() >= 5 {
            ((unconfounded_prices.len() * 4) / 5).min(unconfounded_prices.len() - 2)
        } else {
            unconfounded_prices.len() - 2
        };
        return Some(round_4dp(unconfounded_prices[idx]));
    }
    if all_prices.len() < 5 {
        return None;
    }
    all_prices.sort_by(f64::total_cmp);
    // When a sparse `<= 3`-mod target has `< 3` unconfounded comps and `all_prices` is majority
    // `>= target_keys.len() + 2`-affix finished items, cap at conservative p25 instead of p80 so a
    // 3-mod target never claims the 80th percentile of 5-6 mod finished items.
    let sparse_mostly_finished = target_affix_keys_lower.is_some_and(|tk| tk.len() <= 3)
        && n_finished_protos * 2 >= all_prices.len();
    let idx = if sparse_mostly_finished {
        all_prices.len() / 4
    } else {
        ((all_prices.len() * 4) / 5).min(all_prices.len() - 2)
    };
    Some(round_4dp(all_prices[idx]))
}

/// Apply empirical same-base comp ceiling to `effective_target_div`, and reject speculative
/// high-cost (`> 10x` base floor and `> 5d`) MDP targets on unproven sub-top bases when fewer
/// than 5 same-base comps exist in the active socket tier (`empirical_same_base_comp_ceiling_div`
/// returns `None`).
pub fn ground_sub_top_base_target_div(
    slot_model: &SlotFactorModel,
    base_type: &str,
    item_is_exc_sockets: bool,
    target_affix_keys_lower: &HashSet<String>,
    ex_per_div: f64,
    price_params: (bool, f64, f64),
) -> Option<f64> {
    let (is_sub_top_base, effective_target_div, base_floor_div) = price_params;
    if let Some(base_cap) = empirical_same_base_comp_ceiling_div(
        slot_model,
        base_type,
        item_is_exc_sockets,
        Some(target_affix_keys_lower),
        ex_per_div,
    ) {
        Some(round_4dp(effective_target_div.min(base_cap)))
    } else if !slot_model.comp_prototypes.is_empty()
        && is_sub_top_base
        && effective_target_div > base_floor_div * 10.0
        && effective_target_div > 5.0
    {
        None
    } else {
        Some(effective_target_div)
    }
}
