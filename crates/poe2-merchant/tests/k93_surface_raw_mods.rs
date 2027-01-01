//! Regression tests for `k93` verbatim raw mod array parsing in
//! `poe2_merchant::local_model::surface_features`.

use poe2_merchant::local_model::surface_features::{
    extract_features_from_live_surface_row, row_has_raw_mod_arrays,
};

fn find_feat(feats: &[(String, f64)], key: &str) -> Option<f64> {
    feats
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| *v)
}

#[test]
fn raw_mod_arrays_preserve_all_six_buckets_and_dead_mods_verbatim() {
    let row = serde_json::json!({
        "base_type": "Iron Ring",
        "ilvl": 82,
        "affix_count": 6,
        "ele_res": 38.0,
        "key_stats": "i82 · +38% to Cold Resistance · +95 to maximum Life",
        "fractured_mods": ["+38% to Cold Resistance"],
        "explicit_mods": [
            "Adds 15 to 27 Physical Damage to Attacks",
            "+312 to Accuracy Rating",
            "Leech 5% of Physical Attack Damage as Life",
            "15% increased Light Radius"
        ],
        "crafted_mods": ["Gain 48 Life per enemy killed"],
        "desecrated_mods": ["+14% to Chaos Resistance"],
        "implicit_mods": ["Adds 1 to 4 Physical Damage to Attacks"],
        "enchant_mods": ["Allocates Bloodthirsty"]
    });

    assert!(row_has_raw_mod_arrays(&row));
    let feats = extract_features_from_live_surface_row(&row, "Ring");

    // Dead mods preserved verbatim
    assert_eq!(find_feat(&feats, "+# to Accuracy Rating"), Some(312.0));
    assert_eq!(
        find_feat(&feats, "Leech #% of Physical Attack Damage as Life"),
        Some(5.0)
    );
    assert_eq!(find_feat(&feats, "#% increased Light Radius"), Some(15.0));
    assert_eq!(find_feat(&feats, "Gain # Life per enemy killed"), Some(48.0));

    // All 6 buckets parsed (fractured, explicit, crafted, desecrated, implicit, enchant)
    assert_eq!(find_feat(&feats, "+#% to Cold Resistance"), Some(38.0));
    assert_eq!(find_feat(&feats, "+#% to Chaos Resistance"), Some(14.0));
    assert_eq!(find_feat(&feats, "Allocates Bloodthirsty"), Some(1.0));

    // Repeated lines across implicit + explicit accumulate cleanly: avg(1,4)=2.5 + avg(15,27)=21.0
    assert_eq!(
        find_feat(&feats, "Adds # to # Physical Damage to Attacks"),
        Some(23.5)
    );

    // Verbatim Cold Resistance suppresses phantom Fire Resistance fallback from `ele_res`
    assert_eq!(find_feat(&feats, "+#% to Fire Resistance"), None);
    // `key_stats` mod lines are NOT re-parsed on top of raw mod arrays
    assert_eq!(find_feat(&feats, "+# to maximum Life"), None);
}

#[test]
fn raw_mod_arrays_do_not_double_count_structured_fields_or_key_stats_while_keeping_headers() {
    let row = serde_json::json!({
        "base_type": "Adherent Cuffs",
        "ilvl": 82,
        "affix_count": 6,
        "proj_es": 120.0,
        "listed_es": 90.0,
        "max_life": 110.0,
        "chaos_res": 23.0,
        "rarity": 18.0,
        "has_horror": true,
        "key_stats": "90 ES · 306 AR · i82 · +110 to maximum Life · +32% to Fire Resistance · +23% to Chaos Resistance",
        "explicit_mods": [
            "+110 to maximum Life",
            "+23% to Chaos Resistance",
            "18% increased Rarity of Items found",
            "+32% to Fire Resistance",
            "60% increased effect of Socketed Augment Items",
            "+240 to Accuracy Rating"
        ],
        "implicit_mods": [],
        "desecrated_mods": ["Desecrated Prefix"],
        "fractured_mods": [],
        "crafted_mods": [],
        "enchant_mods": []
    });

    let feats = extract_features_from_live_surface_row(&row, "Gloves (STR/INT)");

    // Structured fields kept once (zero double-counting with explicit_mods or key_stats)
    assert_eq!(find_feat(&feats, "+# to maximum Life"), Some(110.0));
    assert_eq!(find_feat(&feats, "+#% to Chaos Resistance"), Some(23.0));
    assert_eq!(find_feat(&feats, "#% increased Rarity of Items found"), Some(18.0));
    assert_eq!(
        find_feat(&feats, "#% increased effect of Socketed Augment Items"),
        Some(60.0)
    );
    // Verbatim Fire Resistance counted once (NOT doubled from key_stats + explicit_mods)
    assert_eq!(find_feat(&feats, "+#% to Fire Resistance"), Some(32.0));
    // Dead mod preserved verbatim
    assert_eq!(find_feat(&feats, "+# to Accuracy Rating"), Some(240.0));
    // Missing non-mod AR header token still recovered from key_stats
    assert_eq!(find_feat(&feats, "Energy Shield: #"), Some(120.0));
    assert_eq!(find_feat(&feats, "Armour: #"), Some(306.0));
    // Unrevealed placeholder skipped and deducted from __affix_count__ (6 - 1 = 5)
    assert_eq!(find_feat(&feats, "Desecrated Prefix"), None);
    assert_eq!(find_feat(&feats, "__affix_count__"), Some(5.0));
}

#[test]
fn legacy_rows_without_raw_mod_arrays_fall_back_identically_to_key_stats() {
    let legacy_row = serde_json::json!({
        "base_type": "Iron Ring",
        "ilvl": 80,
        "affix_count": 5,
        "max_life": 88.0,
        "ele_res": 40.0,
        "key_stats": "i80 · +88 to maximum Life · +40% to Lightning Resistance · Adds 1 to 4 Physical Damage to Attacks · Adds 12 to 20 Physical Damage to Attacks · +190 to Accuracy Rating"
    });
    assert!(!row_has_raw_mod_arrays(&legacy_row));

    let empty_arrays_row = serde_json::json!({
        "base_type": "Iron Ring",
        "ilvl": 80,
        "affix_count": 5,
        "max_life": 88.0,
        "ele_res": 40.0,
        "key_stats": "i80 · +88 to maximum Life · +40% to Lightning Resistance · Adds 1 to 4 Physical Damage to Attacks · Adds 12 to 20 Physical Damage to Attacks · +190 to Accuracy Rating",
        "explicit_mods": [],
        "implicit_mods": [],
        "desecrated_mods": [],
        "fractured_mods": [],
        "crafted_mods": [],
        "enchant_mods": []
    });
    assert!(!row_has_raw_mod_arrays(&empty_arrays_row));

    let legacy_feats = extract_features_from_live_surface_row(&legacy_row, "Ring");
    let empty_feats = extract_features_from_live_surface_row(&empty_arrays_row, "Ring");
    assert_eq!(legacy_feats, empty_feats);
    assert_eq!(find_feat(&legacy_feats, "+# to maximum Life"), Some(88.0));
    assert_eq!(find_feat(&legacy_feats, "+#% to Lightning Resistance"), Some(40.0));
    assert_eq!(find_feat(&legacy_feats, "+#% to Fire Resistance"), None);
    assert_eq!(
        find_feat(&legacy_feats, "Adds # to # Physical Damage to Attacks"),
        Some(18.5)
    );
    assert_eq!(find_feat(&legacy_feats, "+# to Accuracy Rating"), Some(190.0));
}
