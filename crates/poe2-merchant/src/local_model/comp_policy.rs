//! Comp-Bracketing policy helpers: recency-weighted `+1S` Exceptional confidence gating,
//! `Astrid's Creativity` physical-vs-augment socket separation, dense vendor-trash bracket
//! blending, non-Rare GBDT monotonicity guards, and training-fold prototype feature encoding.
//!
//! Extracted from `local_model.rs` and `local_model/comp.rs` so every module stays clean and well
//! under the 800-line / 120-line-per-fn structural budget (`#![forbid(unsafe_code)]`).

#![forbid(unsafe_code)]

use super::comp::{CompBracketSummary, CompPrototype};
use super::{
    CompBracketConfig, CompRecencyMode, ILVL_82_FEAT,
    ILVL_82_MAX_LOG_MULT, ILVL_82_MIN_SAMPLES, SPARSE_EXC_SOCKET_MIN_PROTOS, SlotFactorModel,
    effective_epd, is_rarity_downgrade_mod_key, is_redundant_local_header_mod, normal_max_sockets,
};

/// Pure PoE2 1.0 socket-tier rule (`Artificer's Orb` freely adds sockets up to
/// `normal_max_sockets`): `0S..=normal_max_sockets` collapse to the single non-exceptional tier
/// (`false`), while strictly `sockets > normal_max_sockets` is the `+1S` Exceptional tier (`true`).
#[inline]
pub fn is_exceptional_socket_tier(slot_key: &str, sockets: u8) -> bool {
    sockets > poe2_craft_solver::normal_max_sockets(slot_key)
}

#[inline]
pub(super) fn is_primary_defence_or_dps_feat(mod_key: &str) -> bool {
    mod_key.eq_ignore_ascii_case("Energy Shield: #")
        || mod_key.eq_ignore_ascii_case("Armour: #")
        || mod_key.eq_ignore_ascii_case("Evasion Rating: #")
        || mod_key.eq_ignore_ascii_case("Weapon DPS: #")
        || mod_key.eq_ignore_ascii_case("+# to Spirit")
}

/// Time-decayed prototype recency weight for offline Comp-Bracketing (`k83` + Fix 9B steep `>7d`
/// regime-staleness decay so 10d-15d outliers never drown out fresh `<=3d` market comps).
pub(super) fn proto_recency_weight(
    proto: &CompPrototype,
    cfg: CompBracketConfig,
    ref_ts: u64,
    hl_eff: f64,
) -> f64 {
    match cfg.recency {
        CompRecencyMode::LegacySampleWeight => f64::from(proto.sample_weight).clamp(0.1, 3.0),
        CompRecencyMode::FixedDays(_) | CompRecencyMode::AdaptiveDrift => {
            if proto.observed_epoch_s > 0 && ref_ts > proto.observed_epoch_s {
                let age_days = (ref_ts - proto.observed_epoch_s) as f64 / 86_400.0;
                let base_w = 0.5_f64.powf(age_days / hl_eff);
                let stale_mult = if age_days > 7.0 {
                    0.5_f64.powf((age_days - 7.0) / 1.5)
                } else {
                    1.0
                };
                (base_w * stale_mult).clamp(0.005, 1.0)
            } else if proto.observed_epoch_s == 0 {
                f64::from(proto.sample_weight).clamp(0.1, 3.0)
            } else {
                1.0
            }
        }
    }
}
use crate::gbdt::{
    GBDT_AFFIX_COUNT_FEAT, GBDT_BASE_PRIOR_FEAT, GBDT_EXC_SOCKETS_FEAT, GBDT_MAX_SKILL_LEVEL_FEAT,
    GBDT_RARITY_RARE_FEAT, SlotGbdtModel, is_gbdt_header_or_rarity_feature,
    is_gbdt_structural_feature,
};
use chrono::DateTime;
use poe2_craft_solver::ParsedItem;
use std::collections::HashMap;

/// Structured query-level metadata passed from `predict_from_features_inner` into offline
/// Comp-Bracketing so rarity (`Normal`/`Magic`), physical `+1S` Exceptional socket status (even
/// when `Astrid's Creativity` consumes 1 augment socket), and explicit affix count are never lost
/// when feature log-multipliers are small (`|lm| < 0.05`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompQueryContext {
    pub is_non_rare: bool,
    pub is_exc_sockets: Option<bool>,
    pub explicit_affix_count: Option<usize>,
}

/// Pure PoE2 1.0 separation between:
/// - `exc_sockets_feat`: physical `+1S` Exceptional socket tier (`parsed.sockets > normal_max`),
///   preserved even when `Astrid's Creativity` occupies 1 socket so `2S` Astrid's items NEVER leak
///   into `0S/1S` non-exceptional comp brackets.
/// - `eff_rune_sockets_feat`: effective remaining augment sockets after subtracting `Astrid's
///   Creativity` (`eff_sockets > normal_max`), preventing double-counting the consumed socket.
pub(super) fn resolve_item_socket_features(parsed: &ParsedItem) -> (Option<f64>, Option<f64>) {
    let has_astrids_rune = parsed
        .runes
        .iter()
        .any(|r| r.to_ascii_lowercase().contains("additional crafted modifier"));
    let norm_max = normal_max_sockets(&parsed.slot_key);
    let exc_sockets = (parsed.sockets > norm_max).then_some(f64::from(parsed.sockets));
    let eff_sockets = parsed.sockets.saturating_sub(u8::from(has_astrids_rune));
    let eff_rune_sockets = (eff_sockets > norm_max).then_some(f64::from(eff_sockets));
    (exc_sockets, eff_rune_sockets)
}

/// Extract deterministic [`CompQueryContext`] directly from raw query `(mod_key, roll)` features.
pub(super) fn extract_query_comp_context(
    features: &[(String, f64)],
    norm_max_socks_f: f64,
) -> CompQueryContext {
    let mut is_non_rare = false;
    let mut is_exc_sockets = false;
    let mut explicit_ac: Option<usize> = None;
    let mut counted_affixes = 0usize;
    for (k, v) in features {
        if !v.is_finite() {
            continue;
        }
        if (k.eq_ignore_ascii_case("Item Rarity: Normal")
            || k.eq_ignore_ascii_case("Item Rarity: Magic"))
            && *v > 0.5
        {
            is_non_rare = true;
        } else if (k.eq_ignore_ascii_case("Rune Sockets: #") || k == GBDT_EXC_SOCKETS_FEAT)
            && *v > norm_max_socks_f
        {
            is_exc_sockets = true;
        } else if k == GBDT_AFFIX_COUNT_FEAT && *v >= 0.0 {
            explicit_ac = Some(v.round().clamp(0.0, 12.0) as usize);
        } else if !is_gbdt_header_or_rarity_feature(k) && !is_gbdt_structural_feature(k) {
            counted_affixes += 1;
        }
    }
    CompQueryContext {
        is_non_rare,
        is_exc_sockets: Some(is_exc_sockets),
        explicit_affix_count: Some(explicit_ac.unwrap_or(counted_affixes)),
    }
}

/// Recency weight for a `+1S` Exceptional prototype relative to deterministic `ref_ts`:
/// - `observed_epoch_s == 0` (synthetic unit tests without timestamps) or `age_days <= 4.0` -> `1.0`
/// - `age_days > 7.0` -> `0.0` (stale regime comps cannot defeat `SPARSE_EXC_SOCKET_MIN_PROTOS`)
/// - `4.0 < age_days <= 7.0` -> smooth steep decay `exp(-(age - 4) / 0.75) * ((7 - age) / 3)`.
#[inline]
pub fn exc_proto_fresh_weight(observed_epoch_s: u64, ref_ts: u64) -> f64 {
    if observed_epoch_s == 0 || ref_ts <= observed_epoch_s {
        return 1.0;
    }
    let age_days = (ref_ts - observed_epoch_s) as f64 / 86_400.0;
    if age_days <= 4.0 {
        1.0
    } else if age_days > 7.0 {
        0.0
    } else {
        (-(age_days - 4.0) / 0.75).exp() * ((7.0 - age_days) / 3.0)
    }
}

/// Parse `LocalFactorModel::updated_at_utc` deterministically into UTC epoch seconds (`0` if unset).
#[inline]
pub(super) fn parse_model_updated_epoch_s(updated_at_utc: &str) -> u64 {
    let s = updated_at_utc.trim();
    if s.is_empty() {
        return 0;
    }
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map_or(0, |dt| dt.timestamp().max(0) as u64)
}

/// Apply finite-sample recency-weighted `+1S` Exceptional confidence gating: if an Exceptional
/// socket query has fewer than `SPARSE_EXC_SOCKET_MIN_PROTOS` (`20.0`) fresh effective `+1S`
/// prototypes, cap calibrated confidence strictly below `50%` (`25..=48`).
pub(super) fn apply_exc_socket_confidence_cap(
    conf: u32,
    slot: &SlotFactorModel,
    q_is_exc_sockets: bool,
    max_observed_ts: Option<u64>,
    model_updated_ts: u64,
) -> u32 {
    if !q_is_exc_sockets || slot.comp_prototypes.is_empty() {
        return conf;
    }
    let exc_fresh = slot.exc_socket_effective_fresh_count(max_observed_ts, model_updated_ts);
    let min_req = SPARSE_EXC_SOCKET_MIN_PROTOS as f64;
    if exc_fresh < min_req {
        let exc_cap = (35.0 + 14.0 * (exc_fresh / min_req))
            .floor()
            .clamp(25.0, 48.0) as u32;
        conf.min(exc_cap)
    } else {
        conf
    }
}

/// Smooth density- and spread-based Comp-Bracketing blend weight for Hybrid inference.
///
/// Leaves all mid/high-tier (`bracket_div > 0.05d`) valuations 100% unchanged (`base_w`), while
/// smoothly increasing `CompBracket` weight (up to `0.92`) when dense, tightly supported empirical
/// vendor-trash comps (`bracket_div <= 0.05d`) cluster far below the parametric GBDT/additive floor
/// (`gap > 0.5` for `n_near >= 5`, or `gap > ln(2)` for `n_floor + n_near >= 4` when every
/// `Floor`/`Near` comp is `<= 0.05d`, fixing trash 4-mod Rings whose 0.1c comps land in `Floor`).
pub fn adaptive_comp_blend_weight(
    base_w: f64,
    blended_log_ex: f64,
    ln_p_comp: f64,
    summary: &CompBracketSummary,
) -> f64 {
    let w = base_w.clamp(0.0, 1.0);
    let n_support = summary.n_floor + summary.n_near;
    if w <= 0.0 || n_support < 4 || summary.bracket_div > 0.05 {
        return w;
    }
    let gap = blended_log_ex - ln_p_comp;
    if !gap.is_finite() || gap <= 0.5 {
        return w;
    }
    let dense_near_trash = summary.n_near >= 5
        && match (summary.near_min_div, summary.near_max_div) {
            (Some(lo), Some(hi)) if hi.is_finite() && lo.is_finite() && hi >= lo => {
                hi <= 0.05 || (lo > 0.0 && (hi / lo) <= 3.0)
            }
            _ => false,
        };
    let max_floor_or_near_div = match (summary.floor_max_div, summary.near_max_div) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    let floor_near_trash = gap > 2.0_f64.ln()
        && max_floor_or_near_div.is_some_and(|hi| hi.is_finite() && hi <= 0.05);
    if !dense_near_trash && !floor_near_trash {
        return w;
    }
    let density_t = if dense_near_trash {
        ((summary.n_near as f64 - 4.0) / 5.0).clamp(0.25, 1.0)
    } else if summary.n_ceiling == 0 {
        ((n_support as f64 - 2.0) / 4.0).clamp(0.45, 1.0)
    } else {
        ((n_support as f64 - 3.0) / 5.0).clamp(0.25, 1.0)
    };
    let gap_t = ((gap - 0.5) / 1.5).clamp(0.0, 1.0);
    (w + (0.92 - w).max(0.0) * (0.55 + 0.45 * density_t) * gap_t).clamp(w, 0.92)
}

/// Blend `blended_log_ex` (GBDT + additive) with offline `CompBracket` `ln_p_comp`:
/// 1. Applies [`adaptive_comp_blend_weight`] for dense vendor-trash `Floor`/`Near` brackets.
/// 2. For `Rarity: Magic` / `Rarity: Normal` queries when zero weaker `Floor` comps exist and
///    `CompBracket` is anchored by `>= 4` same-tier Rare comps below `blended_log_ex`, prevents
///    upward Hybrid extrapolation above the observed Rare comp ceiling.
/// 3. For sparse `<= 3`-mod queries when `n_floor == 0 && n_unpaid_mod_ceiling > 0` and unpaid-mod
///    ceilings dominate `top_k` (`n_near == 0` or `>= 50%` of `top_k`), prevents Hybrid from
///    extrapolating above `ln_p_comp` (the unpaid-mod ceiling bracket).
pub(super) fn blend_hybrid_with_comp_bracket(
    eff_w: f64,
    blended_log_ex: f64,
    ln_p_comp: f64,
    summary: &CompBracketSummary,
    q_ctx: CompQueryContext,
    ex_per_div: f64,
) -> f64 {
    if eff_w <= 0.0 {
        return blended_log_ex;
    }
    let w = adaptive_comp_blend_weight(eff_w, blended_log_ex, ln_p_comp, summary);
    let mut out_ln = (1.0 - w) * blended_log_ex + w * ln_p_comp;
    if q_ctx.is_non_rare
        && summary.n_floor == 0
        && (summary.n_near + summary.n_ceiling) >= 4
        && ln_p_comp < blended_log_ex
    {
        let comp_max_div = match (summary.near_max_div, summary.ceiling_max_div) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        if let Some(max_div) = comp_max_div
            && max_div.is_finite()
            && max_div > 0.0
        {
            let max_ln_ex = (max_div * effective_epd(ex_per_div)).max(0.1).ln();
            out_ln = out_ln.min(max_ln_ex);
        }
    }
    let total_comps = summary.n_floor + summary.n_near + summary.n_ceiling;
    let bare_unpaid_eligible = !q_ctx.is_non_rare
        || (q_ctx.explicit_affix_count.is_some_and(|ac| ac >= 1) && summary.n_non_rare_comps == 0);
    let sparse_unpaid_dominated = q_ctx.explicit_affix_count.is_some_and(|ac| ac <= 3)
        && summary.n_unpaid_mod_ceiling > 0
        && ((summary.n_floor == 0
            && (summary.n_near == 0 || summary.n_unpaid_mod_ceiling * 2 >= total_comps))
            || (bare_unpaid_eligible
                && summary.n_floor <= 1
                && total_comps >= 4
                && summary.n_unpaid_mod_ceiling * 4 >= total_comps * 3));
    if sparse_unpaid_dominated && ln_p_comp < out_ln {
        out_ln = ln_p_comp;
    }
    out_ln
}

/// Zero-double-counting cap for `1–2`-mod `Normal`/`Magic` items:
/// `GBDT(Magic with mods S) <= max(GBDT(Magic 0-mod), GBDT(Rare with mods S, ac = rare_ref))`.
/// Prevents a filler Rare mod (e.g. `+33% Fire Res`, whose Rare value is `< Magic 0-mod`) from
/// multiplying the `ac <= 2` Normal/Magic crafting-base floor into fake `Gr. Augment` profit,
/// while preserving both clean `0-mod` base value and genuine chase mods (`Rare > Magic 0-mod`).
fn eval_non_rare_base_or_rare_ref_cap(
    gbdt: &SlotGbdtModel,
    feat_vec: &mut [f64],
    ac_i: usize,
    rarity_idxs: (Option<usize>, Option<usize>, Option<usize>),
    bounds: (f64, f64),
) -> f64 {
    let (mag_idx, norm_idx, rare_idx) = rarity_idxs;
    let (min_log, max_log) = bounds;
    let saved_ac = feat_vec[ac_i];
    let saved_mag = mag_idx.map(|i| feat_vec[i]);
    let saved_norm = norm_idx.map(|i| feat_vec[i]);
    let saved_rare = rare_idx.map(|i| feat_vec[i]);

    // 1. True Rare counterfactual (`Rare = 1`, `ac = gbdt.rare_ref_affix_count`).
    if let Some(i) = mag_idx {
        feat_vec[i] = 0.0;
    }
    if let Some(i) = norm_idx {
        feat_vec[i] = 0.0;
    }
    if let Some(i) = rare_idx {
        feat_vec[i] = 1.0;
    }
    feat_vec[ac_i] = gbdt.rare_ref_affix_count;
    let rare_ref_log = gbdt.predict_log_ex_from_vec(feat_vec).clamp(min_log, max_log);

    // Restore rarity & compute clean `0-mod Magic` base counterfactual (zeroing explicit affixes).
    if let (Some(i), Some(v)) = (mag_idx, saved_mag) {
        feat_vec[i] = v;
    }
    if let (Some(i), Some(v)) = (norm_idx, saved_norm) {
        feat_vec[i] = v;
    }
    if let (Some(i), Some(v)) = (rare_idx, saved_rare) {
        feat_vec[i] = v;
    }
    let mut saved_affixes: Vec<(usize, f64)> = Vec::new();
    for (fi, fname) in gbdt.feature_names.iter().enumerate() {
        if fi == ac_i || feat_vec[fi] == 0.0 {
            continue;
        }
        let is_affix_or_msl = fname == GBDT_MAX_SKILL_LEVEL_FEAT
            || (!is_gbdt_header_or_rarity_feature(fname)
                && !is_gbdt_structural_feature(fname)
                && fname != GBDT_BASE_PRIOR_FEAT
                && fname != GBDT_RARITY_RARE_FEAT);
        if is_affix_or_msl {
            saved_affixes.push((fi, feat_vec[fi]));
            feat_vec[fi] = 0.0;
        }
    }
    feat_vec[ac_i] = 0.0;
    let magic_0mod_log = gbdt.predict_log_ex_from_vec(feat_vec).clamp(min_log, max_log);

    for (fi, v) in saved_affixes {
        feat_vec[fi] = v;
    }
    feat_vec[ac_i] = saved_ac;
    magic_0mod_log.max(rare_ref_log)
}

/// Economic non-positivity & craftability guards for `Rarity: Normal` / `Rarity: Magic` items
/// evaluated by a slot's `SlotGbdtModel`:
/// 1. Holding all modifiers, sockets, headers, and `affix_count` fixed, being Normal or Magic can
///    never confer a positive rarity multiplier over an otherwise identical Rare item.
/// 2. Holding all rolled modifiers, sockets, and headers fixed, having 1 or 2 affixes on a
///    Normal/Magic item can never confer a positive `__affix_count__` bonus over a clean `0-mod`
///    Normal/Magic base (`0-mod` Magic is strictly more craftable than `2-mod` junk Magic).
/// 3. Holding headers & sockets fixed, a `1–2`-mod Magic item cannot multiply the `ac <= 2`
///    base floor by a Rare-learned filler mod (`<= max(Magic 0-mod, Rare(ac = rare_ref))`).
pub(super) fn apply_non_rare_gbdt_guards(
    gbdt: &SlotGbdtModel,
    feat_vec: &mut [f64],
    affix_count_idx: Option<usize>,
    raw_gbdt_log: f64,
    bounds: (f64, f64),
) -> f64 {
    let (min_log, max_log) = bounds;
    let mag_idx = gbdt.feature_index("Item Rarity: Magic");
    let norm_idx = gbdt.feature_index("Item Rarity: Normal");
    let rare_idx = gbdt.feature_index(GBDT_RARITY_RARE_FEAT);

    let eval_with_rare_cap = |vec: &mut [f64], cur_log: f64| -> f64 {
        if mag_idx.is_none() && norm_idx.is_none() && rare_idx.is_none() {
            return cur_log;
        }
        let saved_mag = mag_idx.map(|i| vec[i]);
        let saved_norm = norm_idx.map(|i| vec[i]);
        let saved_rare = rare_idx.map(|i| vec[i]);
        if let Some(i) = mag_idx {
            vec[i] = 0.0;
        }
        if let Some(i) = norm_idx {
            vec[i] = 0.0;
        }
        if let Some(i) = rare_idx {
            vec[i] = 1.0;
        }
        let rare_cf_log = gbdt.predict_log_ex_from_vec(vec).clamp(min_log, max_log);
        if let (Some(i), Some(v)) = (mag_idx, saved_mag) {
            vec[i] = v;
        }
        if let (Some(i), Some(v)) = (norm_idx, saved_norm) {
            vec[i] = v;
        }
        if let (Some(i), Some(v)) = (rare_idx, saved_rare) {
            vec[i] = v;
        }
        cur_log.min(rare_cf_log)
    };

    let mut guarded = eval_with_rare_cap(feat_vec, raw_gbdt_log);

    if let Some(ac_i) = affix_count_idx
        && feat_vec[ac_i] > 0.0
    {
        let saved_ac = feat_vec[ac_i];
        feat_vec[ac_i] = 0.0;
        let ac0_raw = gbdt.predict_log_ex_from_vec(feat_vec).clamp(min_log, max_log);
        let ac0_guarded = eval_with_rare_cap(feat_vec, ac0_raw);
        feat_vec[ac_i] = saved_ac;
        if ac0_guarded < guarded {
            guarded = ac0_guarded;
        }
        if gbdt.rare_ref_affix_count > 0.0 {
            let no_double_cap = eval_non_rare_base_or_rare_ref_cap(
                gbdt,
                feat_vec,
                ac_i,
                (mag_idx, norm_idx, rare_idx),
                bounds,
            );
            guarded = guarded.min(no_double_cap);
        }
    }

    guarded
}

fn intern_comp_feat(
    canon_key: &str,
    comp_feature_vocab: &mut Vec<String>,
    feat_id_map: &mut HashMap<String, u16>,
) -> Option<u16> {
    let fk_low = canon_key.to_ascii_lowercase();
    if let Some(&id) = feat_id_map.get(&fk_low) {
        Some(id)
    } else if let Ok(id) = u16::try_from(comp_feature_vocab.len()) {
        comp_feature_vocab.push(canon_key.to_string());
        feat_id_map.insert(fk_low, id);
        Some(id)
    } else {
        None
    }
}

fn push_structural_proto_markers(
    val_feats: &mut Vec<(u16, f32)>,
    comp_feature_vocab: &mut Vec<String>,
    feat_id_map: &mut HashMap<String, u16>,
    markers: (bool, bool, Option<&'static str>, usize),
) {
    let (has_phys_exc_sockets, has_rune_sock_feat, non_rare_marker, recorded_ac) = markers;
    let mut ensure_zero = |key: &str| {
        if let Some(fid) = intern_comp_feat(key, comp_feature_vocab, feat_id_map)
            && !val_feats.iter().any(|(id, _)| *id == fid)
        {
            val_feats.push((fid, 0.0_f32));
        }
    };
    if has_phys_exc_sockets && !has_rune_sock_feat {
        ensure_zero(GBDT_EXC_SOCKETS_FEAT);
    }
    if let Some(rk) = non_rare_marker {
        ensure_zero(rk);
    }
    if recorded_ac > 0
        && let Some(fid) = intern_comp_feat(GBDT_AFFIX_COUNT_FEAT, comp_feature_vocab, feat_id_map)
        && !val_feats.iter().any(|(id, _)| *id == fid)
    {
        val_feats.push((fid, recorded_ac as f32));
    }
}

/// Encode sparse `(comp_feature_vocab_idx, learned_log_mult)` pairs and `total_score` for a
/// training-fold [`super::CompPrototype`], preserving zero-weight structural markers for
/// physical `+1S` Exceptional sockets, non-Rare rarity, and affix count.
pub(super) fn build_comp_prototype_val_feats(
    sm: Option<&SlotFactorModel>,
    slot_trim: &str,
    ex_features: &[(String, f64)],
    comp_feature_vocab: &mut Vec<String>,
    feat_id_map: &mut HashMap<String, u16>,
) -> (Vec<(u16, f32)>, f32) {
    let has_es_hdr = ex_features.iter().any(|(k, v)| k == "Energy Shield: #" && *v > 0.0);
    let has_ar_hdr = ex_features.iter().any(|(k, v)| k == "Armour: #" && *v > 0.0);
    let has_ev_hdr = ex_features.iter().any(|(k, v)| k == "Evasion Rating: #" && *v > 0.0);
    let has_dps_hdr = ex_features.iter().any(|(k, v)| k == "Weapon DPS: #" && *v > 0.0);
    let norm_max_f = f64::from(normal_max_sockets(slot_trim));
    let mut val_feats: Vec<(u16, f32)> = Vec::new();
    let mut total_score = 0.0_f32;
    let (mut has_rune_sock_feat, mut has_phys_exc_sockets) = (false, false);
    let mut non_rare_marker: Option<&'static str> = None;
    let mut explicit_ac: Option<usize> = None;
    let mut counted_affixes = 0usize;

    for (mk, roll) in ex_features {
        if !roll.is_finite() {
            continue;
        }
        if mk == GBDT_AFFIX_COUNT_FEAT && *roll >= 0.0 {
            explicit_ac = Some(roll.round().clamp(0.0, 12.0) as usize);
        } else if !is_gbdt_header_or_rarity_feature(mk) && !is_gbdt_structural_feature(mk) {
            counted_affixes += 1;
        }
        if (mk == GBDT_EXC_SOCKETS_FEAT || mk.eq_ignore_ascii_case("Rune Sockets: #"))
            && *roll > norm_max_f
        {
            has_phys_exc_sockets = true;
        }
        if mk.eq_ignore_ascii_case("Item Rarity: Magic") && *roll > 0.5 {
            non_rare_marker = Some("Item Rarity: Magic");
        } else if mk.eq_ignore_ascii_case("Item Rarity: Normal") && *roll > 0.5 {
            non_rare_marker = Some("Item Rarity: Normal");
        }
        if mk.trim().is_empty()
            || is_gbdt_structural_feature(mk)
            || is_redundant_local_header_mod(
                slot_trim, mk, has_es_hdr, has_ar_hdr, has_ev_hdr, has_dps_hdr,
            )
        {
            continue;
        }
        let is_ilvl82_k = mk.eq_ignore_ascii_case(ILVL_82_FEAT);
        let min_samples_k = if is_ilvl82_k { ILVL_82_MIN_SAMPLES } else { 2 };
        let Some((canon_key, curve)) = sm.and_then(|s| s.get_mod_curve(mk)) else {
            continue;
        };
        if curve.total_samples < min_samples_k {
            continue;
        }
        let Some((raw_lm, _)) = curve.eval(*roll) else {
            continue;
        };
        let is_hdr_k = is_gbdt_header_or_rarity_feature(canon_key);
        let raw_lm = if is_rarity_downgrade_mod_key(canon_key) {
            raw_lm.min(0.0)
        } else if is_ilvl82_k {
            raw_lm.clamp(0.0, ILVL_82_MAX_LOG_MULT)
        } else {
            raw_lm
        };
        let lm = if !is_hdr_k && curve.total_samples < 4 {
            let n = curve.total_samples as f64;
            raw_lm * (n / (n + 6.0))
        } else {
            raw_lm
        };
        let lm_f = lm as f32;
        total_score += lm_f;
        if lm_f.abs() >= 0.05
            && let Some(fid) = intern_comp_feat(canon_key, comp_feature_vocab, feat_id_map)
        {
            if canon_key.eq_ignore_ascii_case("Rune Sockets: #") {
                has_rune_sock_feat = true;
            }
            if let Some(existing) = val_feats.iter_mut().find(|(id, _)| *id == fid) {
                existing.1 += lm_f;
            } else {
                val_feats.push((fid, lm_f));
            }
        }
    }

    let recorded_ac = explicit_ac.unwrap_or(counted_affixes).min(12);
    push_structural_proto_markers(
        &mut val_feats,
        comp_feature_vocab,
        feat_id_map,
        (has_phys_exc_sockets, has_rune_sock_feat, non_rare_marker, recorded_ac),
    );
    val_feats.sort_unstable_by_key(|&(id, _)| id);
    (val_feats, total_score)
}
