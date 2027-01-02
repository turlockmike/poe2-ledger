//! Out-of-fold (`K`-fold) `CompPrototype.model_ln_ex` de-biasing (`k91`) and training-fold
//! Comp-Bracketing prototype table construction.
//!
//! Extracted from `local_model.rs` so prototype building and `slot_drift_abs` stay cleanly
//! factored (`<= 120` lines per function, `<= 6` parameters, `#![forbid(unsafe_code)]`, zero
//! leakage, bit-exact determinism).

#![forbid(unsafe_code)]

use super::comp::{CompPrototype, LazyCompIndex};
use super::comp_policy;
use super::{
    DEFAULT_BASE_TYPE_KEY, LOCAL_MODEL_GBDT_ALPHA_MAX, LocalFactorModel, ModelOverridesFile,
    PredictBlendMode, SlotTrainingExample,
};
use crate::gbdt::{GbdtConfig, SlotGbdtModel};
use std::collections::HashMap;

/// Number of deterministic price-stratified folds used to compute out-of-fold GBDT predictions
/// for [`CompPrototype::model_ln_ex`]. Requires `N >= 60` (`48+` train rows per fold) and blends
/// `50/50` OOF + full-fold `model_ln_ex` to cut in-sample bias without inflating fold variance.
const COMP_OOF_FOLDS: usize = 5;
const COMP_OOF_MIN_SAMPLES: usize = 60;
const COMP_OOF_BLEND_WEIGHT: f32 = 0.50;

fn compute_oof_model_ln_ex(
    model: &mut LocalFactorModel,
    slot_trim: &str,
    weighted_owned: &[SlotTrainingExample],
    slot_p10: f64,
    gbdt_cfg: GbdtConfig,
) -> Vec<Option<f32>> {
    let n = weighted_owned.len();
    let mut full_ln = vec![None; n];
    let neutral_ov = ModelOverridesFile::default();
    let Some(slot_ref) = model.slots.get(slot_trim) else {
        return full_ln;
    };
    let can_oof = slot_ref.gbdt.is_some() && n >= COMP_OOF_MIN_SAMPLES;
    for (i, ex) in weighted_owned.iter().enumerate() {
        full_ln[i] = eval_base_model_ln_ex(model, &neutral_ov, slot_trim, ex);
    }
    if !can_oof {
        return full_ln;
    }

    let base_lookup_map = slot_ref.base_ex_by_type.clone();
    let saved_full_gbdt = model.slots.get_mut(slot_trim).and_then(|s| s.gbdt.take());

    // Deterministic price-stratified fold assignment so every fold spans the same price ladder.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        weighted_owned[a]
            .price_ex
            .total_cmp(&weighted_owned[b].price_ex)
            .then_with(|| weighted_owned[a].timestamp_s.cmp(&weighted_owned[b].timestamp_s))
            .then_with(|| a.cmp(&b))
    });
    let mut fold_of = vec![0usize; n];
    for (rank, &idx) in order.iter().enumerate() {
        fold_of[idx] = rank % COMP_OOF_FOLDS;
    }

    let mut out = full_ln.clone();
    let mut fold_train: Vec<SlotTrainingExample> = Vec::with_capacity(n);
    for fold in 0..COMP_OOF_FOLDS {
        fold_train.clear();
        for (i, ex) in weighted_owned.iter().enumerate() {
            if fold_of[i] != fold {
                fold_train.push(ex.clone());
            }
        }
        let fold_gbdt = SlotGbdtModel::fit_with_config(
            &fold_train,
            |bt| {
                base_lookup_map
                    .get(bt)
                    .or_else(|| base_lookup_map.get(DEFAULT_BASE_TYPE_KEY))
                    .map_or(slot_p10, |s| s.value)
            },
            slot_trim,
            gbdt_cfg,
        );
        if let Some(slot_mut) = model.slots.get_mut(slot_trim) {
            slot_mut.gbdt = fold_gbdt;
        }
        for (i, ex) in weighted_owned.iter().enumerate() {
            if fold_of[i] == fold
                && let Some(oof_v) = eval_base_model_ln_ex(model, &neutral_ov, slot_trim, ex)
            {
                out[i] = Some(match full_ln[i] {
                    Some(full_v) => {
                        COMP_OOF_BLEND_WEIGHT * oof_v + (1.0 - COMP_OOF_BLEND_WEIGHT) * full_v
                    }
                    None => oof_v,
                });
            }
        }
    }

    if let Some(slot_mut) = model.slots.get_mut(slot_trim) {
        slot_mut.gbdt = saved_full_gbdt;
    }
    out
}

fn eval_base_model_ln_ex(
    model: &LocalFactorModel,
    neutral_ov: &ModelOverridesFile,
    slot_trim: &str,
    ex: &SlotTrainingExample,
) -> Option<f32> {
    let base_pred = model.predict_from_features_inner(
        neutral_ov,
        slot_trim,
        ex.base_type.trim(),
        "",
        &ex.features,
        300.0,
        PredictBlendMode::HybridBaseOnly(LOCAL_MODEL_GBDT_ALPHA_MAX),
        true,
        false,
    );
    if !base_pred.price_ex.is_finite() || base_pred.price_ex <= 0.0 {
        return None;
    }
    let raw_base_ex = if base_pred.liquidity_factor > 0.0 && base_pred.liquidity_factor < 1.0 {
        (base_pred.price_ex / base_pred.liquidity_factor).max(0.1)
    } else {
        base_pred.price_ex
    };
    Some(raw_base_ex.ln() as f32)
}

fn compute_slot_drift_abs(comp_prototypes: &[CompPrototype], max_ts: u64) -> f32 {
    if max_ts == 0 {
        return 0.0;
    }
    let (mut recent_sum, mut recent_n) = (0.0_f64, 0usize);
    let (mut older_sum, mut older_n) = (0.0_f64, 0usize);
    for proto in comp_prototypes {
        if proto.observed_epoch_s == 0 {
            continue;
        }
        let resid = (f64::from(proto.ln_clear_ex) - f64::from(proto.model_ln_ex)).clamp(-2.5, 2.5);
        if max_ts.saturating_sub(proto.observed_epoch_s) <= 48 * 3600 {
            recent_sum += resid;
            recent_n += 1;
        } else {
            older_sum += resid;
            older_n += 1;
        }
    }
    if recent_n >= 5 && older_n >= 5 {
        ((recent_sum / (recent_n as f64)) - (older_sum / (older_n as f64)))
            .abs()
            .clamp(0.0, 2.0) as f32
    } else {
        0.0
    }
}

/// Build and attach the training-fold [`CompPrototype`] table and `slot_drift_abs` onto `slot_trim`,
/// using deterministic `4`-fold out-of-fold GBDT predictions for `model_ln_ex` whenever `N >= 40`.
pub(super) fn populate_slot_comp_prototypes(
    model: &mut LocalFactorModel,
    slot_trim: &str,
    weighted_owned: &[SlotTrainingExample],
    slot_p10: f64,
    max_ts: u64,
    gbdt_cfg: GbdtConfig,
) {
    let oof_ln = compute_oof_model_ln_ex(model, slot_trim, weighted_owned, slot_p10, gbdt_cfg);
    let mut comp_base_types: Vec<String> = Vec::new();
    let mut base_id_map: HashMap<String, u16> = HashMap::new();
    let mut comp_feature_vocab: Vec<String> = Vec::new();
    let mut feat_id_map: HashMap<String, u16> = HashMap::new();
    let mut comp_prototypes: Vec<CompPrototype> = Vec::with_capacity(weighted_owned.len());

    for (ex, model_ln_opt) in weighted_owned.iter().zip(oof_ln) {
        let Some(model_ln_ex) = model_ln_opt else {
            continue;
        };
        let bt_trim = ex.base_type.trim();
        let bt_low = bt_trim.to_ascii_lowercase();
        let base_type_id = if let Some(&id) = base_id_map.get(&bt_low) {
            id
        } else if let Ok(id) = u16::try_from(comp_base_types.len()) {
            comp_base_types.push(bt_trim.to_string());
            base_id_map.insert(bt_low, id);
            id
        } else {
            0
        };
        let (val_feats, total_score) = comp_policy::build_comp_prototype_val_feats(
            model.slots.get(slot_trim),
            slot_trim,
            &ex.features,
            &mut comp_feature_vocab,
            &mut feat_id_map,
        );
        comp_prototypes.push(CompPrototype {
            base_type_id,
            ln_clear_ex: ex.price_ex.max(0.1).ln() as f32,
            model_ln_ex,
            total_score,
            sample_weight: ex.sample_weight.clamp(0.1, 3.0) as f32,
            observed_epoch_s: ex.timestamp_s,
            val_feats,
        });
    }

    let slot_drift_abs = compute_slot_drift_abs(&comp_prototypes, max_ts);
    if let Some(slot) = model.slots.get_mut(slot_trim) {
        slot.comp_base_types = comp_base_types;
        slot.comp_feature_vocab = comp_feature_vocab;
        slot.comp_prototypes = comp_prototypes;
        slot.slot_drift_abs = slot_drift_abs;
        slot.comp_idx = LazyCompIndex::default();
    }
}
