//! Regression tests for the customizable PoE2 Item Filter Overlay engine,
//! verifying base-item defense profiles, Magic/Rare/Alt-inspect tier resolution,
//! hybrid defensive mod recognition, and rule evaluation.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use poe2_core::item_filter::{
    AffixSideFilter, DefenseFilter, FilterDb, FilterIcon, FilterOverlayStyle, ItemFilterConfig,
    ItemFilterRule, ItemRarity, ModCategory, ModCondition, SAMPLE_ES_MAGIC_HELM, TriState,
    diagnose_rule, evaluate_first_match, parse_clipboard_for_filter, parse_item_lines,
};
use std::path::Path;

fn load_db() -> FilterDb {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("data")
        .join("items")
        .join("filter-db.json");
    FilterDb::load(p).expect("load data/items/filter-db.json")
}

#[test]
fn filter_db_loads_live_bases_and_es_helmets() {
    let db = load_db();
    assert!(db.bases.len() > 1000, "expected >1000 PoE2 bases");
    assert!(
        db.mod_groups.contains_key("Helmets_int"),
        "expected Helmets_int mod group"
    );
    let tiara = db
        .find_base_in_text("Indomitable Kamasan Tiara of Haast")
        .expect("find Kamasan Tiara");
    assert_eq!(tiara.item_class, "Helmet");
    assert_eq!(tiara.mod_group, "Helmets_int");
    assert!(tiara.energy_shield);
    assert!(!tiara.armour);
    assert!(!tiara.evasion);
}

#[test]
fn magic_pure_es_helm_with_t1_res_and_t2_def_matches_default_rule() {
    let db = load_db();
    let cfg = ItemFilterConfig { enabled: true, ..Default::default() };
    let parsed = parse_clipboard_for_filter(SAMPLE_ES_MAGIC_HELM, &db).expect("parse ES helm");

    assert_eq!(parsed.rarity, Some(ItemRarity::Magic));
    assert_eq!(parsed.item_class, "Helmet");
    assert!(parsed.has_energy_shield);
    assert!(!parsed.has_armour);
    assert!(!parsed.has_evasion);

    let m = evaluate_first_match(&parsed, &cfg).expect("expected ES Magic Helm rule to match");
    assert_eq!(m.rule_id, "es-magic-helm-t1res-t2def");
    assert_eq!(m.style.label_text, "ES HELM · CRAFT");
    assert_eq!(m.style.icon, FilterIcon::Star);
    assert!(
        m.matched_mod_chips.iter().any(|c| c.contains("T1") && c.contains("Cold")),
        "expected T1 Cold Res chip, got {:?}",
        m.matched_mod_chips
    );
    assert!(
        m.matched_mod_chips.iter().any(|c| c.contains("T2") && c.contains("ES")),
        "expected T2 ES chip, got {:?}",
        m.matched_mod_chips
    );
}

#[test]
fn magic_pure_es_helm_with_hybrid_t2_es_life_and_t1_chaos_res_matches() {
    let db = load_db();
    let cfg = ItemFilterConfig { enabled: true, ..Default::default() };
    // OCR-only lines (no `Rarity:` or `Item Class:` lines — pure hovered tooltip OCR!)
    let ocr_lines: Vec<String> = vec![
        "Exarch's Ancestral Tiara of Bameth",
        "Energy Shield: 196",
        "Requires Level 75, 138 Int",
        "36% increased Energy Shield",
        "+38 to maximum Life",
        "+26% to Chaos Resistance",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();

    let parsed = parse_item_lines(&ocr_lines, Some(ItemRarity::Magic), &db).expect("parse OCR");
    assert_eq!(parsed.item_class, "Helmet");
    assert!(parsed.has_energy_shield && !parsed.has_armour && !parsed.has_evasion);

    let m = evaluate_first_match(&parsed, &cfg)
        .expect("hybrid T2 ES/Life (Exarch's) + T1 Chaos Res (of Bameth) must match!");
    assert_eq!(m.rule_id, "es-magic-helm-t1res-t2def");
}

#[test]
fn rejects_armour_es_hybrid_helm_rare_helm_and_t2_resistance() {
    let db = load_db();
    let cfg = ItemFilterConfig { enabled: true, ..Default::default() };

    // 1. AR/ES hybrid helm -> rejected because Armour is forbidden
    let ar_es = "\
Item Class: Helmets
Rarity: Magic
Unassailable Greathelm of Haast
--------
Armour: 142
Energy Shield: 64
--------
Item Level: 81
--------
95% increased Energy Shield
+44% to Cold Resistance";
    let p1 = parse_clipboard_for_filter(ar_es, &db).unwrap();
    assert!(
        evaluate_first_match(&p1, &cfg).is_none(),
        "AR/ES helm must NOT match pure-ES rule"
    );

    // 2. Pure ES Rare helm -> rejected because rule requires Magic only
    let rare_es = "\
Item Class: Helmets
Rarity: Rare
Bramble Crown
Kamasan Tiara
--------
Energy Shield: 280
--------
Item Level: 82
--------
96% increased Energy Shield
+44% to Fire Resistance";
    let p2 = parse_clipboard_for_filter(rare_es, &db).unwrap();
    assert!(
        evaluate_first_match(&p2, &cfg).is_none(),
        "Rare helm must NOT match Magic-only rule"
    );

    // 3. Pure ES Magic helm with T2 res (38% Fire, not T1 41-45%) -> rejected
    let t2_res = "\
Item Class: Helmets
Rarity: Magic
Unassailable Kamasan Tiara of Magma
--------
Energy Shield: 260
--------
Item Level: 81
--------
96% increased Energy Shield
+38% to Fire Resistance";
    let p3 = parse_clipboard_for_filter(t2_res, &db).unwrap();
    let diag = diagnose_rule(&p3, &cfg.rules[0]);
    assert!(
        !diag.matched,
        "T2 Fire Res (+38%) must NOT satisfy T1 Resistance requirement"
    );
}

#[test]
fn alt_inspect_explicit_tiers_and_custom_rule_roundtrip_work() {
    let db = load_db();
    let alt_text = "\
Item Class: Boots
Rarity: Rare
Storm Stride
Sandsworn Sandals
--------
Energy Shield: 94
--------
Item Level: 82
--------
{ Prefix Modifier \"Hellion's\" (Tier: 1) — Speed }
35% increased Movement Speed
{ Suffix Modifier \"of Ephij\" (Tier: 1) — Elemental, Lightning, Resistance }
+42% to Lightning Resistance";

    let parsed = parse_clipboard_for_filter(alt_text, &db).expect("parse Alt-inspect item");
    assert_eq!(parsed.item_class, "Boots");
    assert!(parsed.has_energy_shield && !parsed.has_armour && !parsed.has_evasion);

    let custom_rule = ItemFilterRule {
        id: "fast-es-boots".into(),
        name: "35% MS Pure ES Boots".into(),
        enabled: true,
        rarities: vec![ItemRarity::Magic, ItemRarity::Rare],
        item_classes: vec!["Boots".into()],
        base_name_contains: String::new(),
        defenses: DefenseFilter::pure_es(),
        min_ilvl: Some(80),
        max_ilvl: None,
        corrupted: TriState::Forbidden,
        min_conditions_matched: None,
        mod_conditions: vec![
            ModCondition {
                category: ModCategory::Speed,
                custom_text: String::new(),
                side: AffixSideFilter::Prefix,
                max_tier: Some(1),
                min_value: Some(35.0),
                min_count: 1,
            },
            ModCondition {
                category: ModCategory::LightningResistance,
                custom_text: String::new(),
                side: AffixSideFilter::Suffix,
                max_tier: Some(1),
                min_value: None,
                min_count: 1,
            },
        ],
        style: FilterOverlayStyle {
            label_text: "35MS ES BOOTS".into(),
            icon: FilterIcon::Crown,
            color: "#f59e0b".into(),
            bg_color: "#201507".into(),
            font_size: 18,
            show_matched_mods: true,
            pin_on_slot: true,
        },
    };

    let cfg = ItemFilterConfig {
        schema_version: 1,
        enabled: true,
        rules: vec![custom_rule],
    };
    let m = evaluate_first_match(&parsed, &cfg).expect("custom boots rule should match");
    assert_eq!(m.style.icon, FilterIcon::Crown);

    // Verify atomic save/reload roundtrip
    let tmp = std::env::temp_dir().join(format!("poe2_filter_rt_{}.json", std::process::id()));
    cfg.save_atomic(&tmp).expect("save item-filters.json");
    let loaded = ItemFilterConfig::load_or_default(&tmp);
    let _ = std::fs::remove_file(&tmp);
    assert_eq!(loaded, cfg);
}
