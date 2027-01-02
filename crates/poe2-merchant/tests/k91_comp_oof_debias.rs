//! Regression tests for `k91` 5-fold 50/50 out-of-fold `CompPrototype.model_ln_ex` de-biasing.

use poe2_merchant::local_model::{LocalFactorModel, ModelOverridesFile, SlotTrainingExample};

fn make_synthetic_ring_examples(n: usize) -> Vec<SlotTrainingExample> {
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let tier = (i % 5) as f64;
        let rarity = 10.0 + 5.0 * tier;
        let res = 20.0 + 6.0 * ((i / 5) % 4) as f64;
        let life = 40.0 + 15.0 * ((i / 3) % 4) as f64;
        // Deterministic multiplicative price with a few strong idiosyncratic outliers.
        let outlier = if i % 11 == 0 { 2.4 } else if i % 13 == 0 { 0.45 } else { 1.0 };
        let price_ex = (15.0 * (1.0 + 0.45 * tier) * (1.0 + res / 80.0) * outlier).max(2.0);
        out.push(SlotTrainingExample {
            base_type: if i % 2 == 0 {
                "Amethyst Ring".to_string()
            } else {
                "Gold Ring".to_string()
            },
            price_ex,
            features: vec![
                ("#% increased Rarity of Items found".to_string(), rarity),
                ("+#% to Fire Resistance".to_string(), res),
                ("+# to maximum Life".to_string(), life),
                ("__affix_count__".to_string(), 4.0),
                ("__ilvl__".to_string(), 80.0),
            ],
            sample_weight: 1.0,
            timestamp_s: 1_767_200_000 + (i as u64) * 3600,
        });
    }
    out
}

#[test]
fn k91_oof_comp_prototypes_are_deterministic_and_preserve_full_gbdt() {
    let examples = make_synthetic_ring_examples(75);
    let overrides = ModelOverridesFile::default();
    let now_s = 1_767_600_000;

    let mut m1 = LocalFactorModel::new("Standard");
    let mut m2 = LocalFactorModel::new("Standard");
    let k1 = m1.fit_slot_from_examples(&overrides, "Ring", &examples, now_s);
    let k2 = m2.fit_slot_from_examples(&overrides, "Ring", &examples, now_s);
    assert!(k1 > 0 && k1 == k2);

    let s1 = m1.slots.get("Ring").expect("Ring slot must be fitted");
    let s2 = m2.slots.get("Ring").expect("Ring slot must be fitted");
    assert!(s1.gbdt.is_some(), "full GBDT must be restored after 5-fold OOF pass");
    assert_eq!(s1.comp_prototypes.len(), examples.len());
    assert_eq!(
        s1.comp_prototypes, s2.comp_prototypes,
        "5-fold OOF CompPrototype table must be bit-exact deterministic"
    );
    assert_eq!(s1.slot_drift_abs.to_bits(), s2.slot_drift_abs.to_bits());
    assert!(
        s1.comp_prototypes.iter().all(|p| p.model_ln_ex.is_finite() && p.ln_clear_ex.is_finite()),
        "all OOF prototype log prices must be finite"
    );
}

#[test]
fn k91_small_slot_below_oof_threshold_falls_back_cleanly() {
    let examples = make_synthetic_ring_examples(36);
    let overrides = ModelOverridesFile::default();
    let mut model = LocalFactorModel::new("Standard");
    let knots = model.fit_slot_from_examples(&overrides, "Ring", &examples, 1_767_600_000);
    assert!(knots > 0);
    let slot = model.slots.get("Ring").expect("Ring slot fitted");
    assert!(slot.gbdt.is_some());
    assert_eq!(slot.comp_prototypes.len(), examples.len());
    assert!(slot.comp_prototypes.iter().all(|p| p.model_ln_ex.is_finite()));
}
