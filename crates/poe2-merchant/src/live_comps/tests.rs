use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "poe2-live-comps-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn query_builder_caps_stat_filters_at_4_and_uses_securable_asc_and_090x_high_es() {
    let input = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Focus".into(),
        base_type: "Tasalian Focus".into(),
        ilvl: 82,
        corrupted: false,
        es: 420.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 0.0,
        mods: vec![
            "+1 to Level of all Minion Skills (desecrated)".into(),
            "+45 to Spirit".into(),
            "22% increased Rarity of Items found".into(),
            "+95 to maximum Life".into(),
            "+28% to Chaos Resistance".into(),
            "+42% to Fire Resistance".into(),
            "+40% to Cold Resistance".into(),
            "+35 to Intelligence".into(),
        ],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let q = build_live_comp_search_query(&input);
    assert_eq!(q.query_hash.len(), 16);
    assert_eq!(q.query_body["query"]["status"]["option"], "securable");
    assert_eq!(q.query_body["sort"]["price"], "asc");
    assert_eq!(
        q.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
        "armour.focus"
    );
    // ES >= 400 uses 0.95x cliff floor (420 * 0.95 = 399)
    assert_eq!(
        q.query_body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
        399
    );
    // ES in [350, 400) uses 0.90x floor (370 * 0.90 = 333)
    let mut mid_es = input.clone();
    mid_es.es = 370.0;
    let q_mid = build_live_comp_search_query(&mid_es);
    assert_eq!(
        q_mid.query_body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
        333
    );
    assert_eq!(
        q.query_body["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
        "false"
    );
    assert!(
        q.filter_summary.iter().any(|s| s == "ilvl>=80"),
        "filter_summary must transparently show ilvl>=N: {:?}",
        q.filter_summary
    );
    let filters = q.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .expect("filters array");
    assert!(
        filters.len() <= MAX_UNAUTH_STAT_FILTERS,
        "must never exceed 4 unauth filters, got {}",
        filters.len()
    );
    assert_eq!(filters[0]["id"], STAT_MINION_LVL_DES);
    assert_eq!(filters[0]["value"]["min"], 1);

    // Corrupted flag must change query_hash & misc_filters
    let mut corr_input = input.clone();
    corr_input.corrupted = true;
    let q_corr = build_live_comp_search_query(&corr_input);
    assert_ne!(q.query_hash, q_corr.query_hash);
    assert_eq!(
        q_corr.query_body["query"]["filters"]["misc_filters"]["filters"]["corrupted"]["option"],
        "true"
    );

    // Deterministic hash check
    let q2 = build_live_comp_search_query(&input);
    assert_eq!(q.query_hash, q2.query_hash);
}

#[test]
fn query_builder_supports_ring_minion_melee_skills_chase_bases_and_lowered_res_attr_thresholds() {
    // 1. Unset Ring with Minion Life + Minion Speed + Minion All Res
    let ring = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Ring".into(),
        base_type: "Unset Ring".into(),
        ilvl: 82,
        corrupted: false,
        es: 0.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 0.0,
        mods: vec![
            "Minions have 38% increased maximum Life".into(),
            "Minions have 14% increased Attack and Cast Speed".into(),
            "Minions have +16% to all Elemental Resistances".into(),
        ],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let qr = build_live_comp_search_query(&ring);
    assert_eq!(qr.query_body["query"]["type"], "Unset Ring");
    let r_filters = qr.query_body["query"]["stats"][0]["filters"].as_array().unwrap();
    let r_ids: Vec<&str> = r_filters.iter().filter_map(|f| f["id"].as_str()).collect();
    assert!(r_ids.contains(&STAT_MINION_LIFE_EXP), "missing minion life: {r_ids:?}");
    assert!(r_ids.contains(&STAT_MINION_SPEED_EXP), "missing minion speed: {r_ids:?}");
    assert!(r_ids.contains(&STAT_MINION_ALL_RES_EXP), "missing minion all res: {r_ids:?}");
    // Minion all res must NOT leak into player EleRes
    assert!(!r_ids.contains(&STAT_ELE_RES), "minion res leaked into player ele res: {r_ids:?}");

    // 2. Quarterstaff with +4 Melee Skills & high DPS (>=600 -> 0.90x floor)
    let qs = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Quarterstaff".into(),
        base_type: "Gothic Quarterstaff".into(),
        ilvl: 81,
        corrupted: false,
        es: 0.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 700.0,
        mods: vec!["+4 to Level of all Melee Skills".into()],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let qqs = build_live_comp_search_query(&qs);
    assert_eq!(
        qqs.query_body["query"]["filters"]["equipment_filters"]["filters"]["dps"]["min"],
        630
    );
    let q_filters = qqs.query_body["query"]["stats"][0]["filters"].as_array().unwrap();
    assert_eq!(q_filters[0]["id"], STAT_MELEE_LVL_EXP);
    assert_eq!(q_filters[0]["value"]["min"], 4);

    // 3. Focus with 31% Fire Res + 26 Int (lowered thresholds >=25% EleRes & >=20 Attr)
    let foc = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Focus".into(),
        base_type: "Tasalian Focus".into(),
        ilvl: 80,
        corrupted: false,
        es: 280.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 0.0,
        mods: vec![
            "+31% to Fire Resistance".into(),
            "+26 to Intelligence".into(),
        ],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let qf = build_live_comp_search_query(&foc);
    assert_eq!(
        qf.query_body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
        238 // 280 * 0.85
    );
    let f_ids: Vec<&str> = qf.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(f_ids.contains(&STAT_ELE_RES), "31% Fire Res should not be dropped");
    assert!(f_ids.contains(&STAT_ATTRS), "26 Int should not be dropped");
}

#[test]
fn key_stats_reads_extended_defences_and_strips_poe2_markup() {
    assert_eq!(
        strip_poe2_markup("[EnergyShield|Energy Shield]"),
        "Energy Shield"
    );
    let item = serde_json::json!({
        "extended": { "es": 418, "es_aug": true },
        "properties": [
            { "name": "[EnergyShield|Energy Shield]", "values": [["418", 1]] }
        ],
        "desecratedMods": ["+1 to Level of all [Minion] Skills"],
        "explicitMods": [
            "85% increased [EnergyShield|Energy Shield]",
            { "description": "+41% to [Resistances|Fire Resistance]" },
            { "description": "+33 to [Intelligence]" }
        ]
    });
    let ks = extract_listing_key_stats(&item, 82);
    assert!(ks.contains("418 ES"), "expected extended ES in key_stats: {ks}");
    assert!(ks.contains("i82"), "expected ilvl in key_stats: {ks}");
    assert!(ks.contains("+1 to Level of all Minion Skills"), "expected stripped mod: {ks}");
    assert!(ks.contains("Fire Resistance"), "expected stripped object-shaped Fire Res: {ks}");
    assert!(ks.contains("Intelligence"), "expected stripped object-shaped Int: {ks}");
    assert!(!ks.contains('['), "markup brackets must be stripped: {ks}");
}

#[test]
fn compound_alloy_splitting_and_t1_9pct_minion_speed_filter() {
    // P0-1: Compound Alloy string must NOT grab `15` from Phys Damage for `to all Attributes`!
    let clauses = split_mod_clauses("(15—20)% increased Physical Damage+(7—10) to all Attributes");
    assert_eq!(
        clauses,
        vec![
            "(15—20)% increased Physical Damage",
            "+(7—10) to all Attributes"
        ]
    );
    let qs = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Quarterstaff".into(),
        base_type: "Gothic Quarterstaff".into(),
        ilvl: 81,
        corrupted: false,
        es: 0.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 680.0,
        mods: vec![
            "+4 to Level of all Melee Skills".into(),
            "(15—20)% increased Physical Damage+(7—10) to all Attributes".into(),
        ],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let q_qs = build_live_comp_search_query(&qs);
    let attrs_min = q_qs.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == STAT_ATTRS)
        .and_then(|f| f["value"]["min"].as_u64())
        .unwrap_or(0);
    // 7 * 3 * 0.80 = 16 (NEVER 15 * 3 * 0.80 = 36!)
    assert!(
        attrs_min <= 17,
        "compound alloy must NOT hallucinate Attr>=36, got Attr>={attrs_min}"
    );

    // P0-2: T1 9% Minion Attack and Cast Speed must trigger MinionSpd>=7%
    let ring = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Ring".into(),
        base_type: "Unset Ring".into(),
        ilvl: 82,
        corrupted: false,
        es: 0.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 0.0,
        mods: vec![
            "Minions have 32% increased maximum Life".into(),
            "Minions have 9% increased Attack and Cast Speed".into(),
            "Minions have +16% to all Elemental Resistances".into(),
        ],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let q_r = build_live_comp_search_query(&ring);
    let spd_filter = q_r.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == STAT_MINION_SPEED_EXP)
        .expect("T1 9% Minion AS must emit STAT_MINION_SPEED_EXP");
    assert_eq!(spd_filter["value"]["min"], 7);
}

#[test]
fn disk_cache_hit_within_ttl_and_stale_fallback_during_429_cooldown() {
    let dir = TestDir::new("cache-ttl");
    let cache_path = live_comps_cache_path(&dir.0);
    let rl_path = trade2_rate_limit_path(&dir.0);

    let sample = LiveCompsResult {
        schema_version: LIVE_COMPS_SCHEMA_VERSION,
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Focus".into(),
        query_hash: "0123456789abcdef".into(),
        search_id: "abcXYZ".into(),
        trade_url: "https://www.pathofexile.com/trade2/search/poe2/Conquerors%20of%20Wraeclast/abcXYZ".into(),
        fetched_at_utc: "2026-12-19T00:00:00Z".into(),
        fetched_at_epoch_s: 1_700_000_000,
        from_cache: false,
        stale: false,
        relaxed: false,
        elapsed_ms: 420.0,
        total_matches: 14,
        comp_count: 2,
        floor_div: Some(8.0),
        q25_div: Some(8.5),
        median_div: Some(10.0),
        q75_div: Some(11.5),
        median_age_hours: Some(1.0),
        reliability: PriceReliability::Low,
        ingested_new: 2,
        filter_summary: vec!["armour.focus".into(), "ES>=378".into(), "+1 Minion".into()],
        listings: vec![
            LiveCompListing {
                id: "c1".into(),
                name: "Blight Ward".into(),
                base_type: "Tasalian Focus".into(),
                ilvl: 82,
                price_amount: 8.0,
                price_currency: "divine".into(),
                price_div: 8.0,
                price_label: "8d".into(),
                indexed_utc: "2026-12-18T23:00:00Z".into(),
                key_stats: "412 ES · i82".into(),
                ..Default::default()
            },
        ],
    };

    save_cached_live_comps_atomic(&cache_path, &sample).expect("save cache");

    // Hit 10 minutes later (within 15-minute TTL)
    let hit = lookup_cached_live_comps(
        &cache_path,
        "0123456789abcdef",
        1_700_000_600,
        LIVE_COMPS_CACHE_TTL_SECS,
    )
    .expect("expected cache hit");
    assert!(hit.from_cache);
    assert!(!hit.stale);
    assert_eq!(hit.elapsed_ms, 0.0);
    assert_eq!(hit.floor_div, Some(8.0));
    assert_eq!(hit.listings.len(), 1);

    // Miss 16 minutes later (expired)
    let miss = lookup_cached_live_comps(
        &cache_path,
        "0123456789abcdef",
        1_700_000_960,
        LIVE_COMPS_CACHE_TTL_SECS,
    );
    assert!(miss.is_none());

    // Active >5s 429 cooldown returns stale cached comp instead of failing
    let future_ms = now_epoch_millis() + 30_000;
    save_trade2_rate_limit(
        &rl_path,
        &Trade2RateLimitState {
            next_allowed_epoch_ms: future_ms,
            retry_after_epoch_ms: future_ms,
            ..Default::default()
        },
    );
    let fallback = check_cross_process_rate_limit(&rl_path, &cache_path, "0123456789abcdef")
        .expect("stale fallback should succeed")
        .expect("expected stale hit");
    assert!(fallback.from_cache);
    assert!(fallback.stale);

    // Without stale entry, fails fast with HTTP 429 cooldown message
    let err = check_cross_process_rate_limit(&rl_path, &cache_path, "missinghash00000")
        .expect_err("expected fast 429 cooldown error");
    assert!(err.to_string().contains("HTTP 429 cooldown"), "err={err}");
}

#[test]
fn durable_jsonl_ingest_appends_raw_records_and_deduplicates_by_id() {
    let dir = TestDir::new("jsonl-ingest");
    let jsonl_path = live_comps_ingested_path(&dir.0);

    let mk_rec = |id: &str, amt: f64| IngestedLiveCompRecord {
        schema_version: LIVE_COMPS_SCHEMA_VERSION,
        ingested_at_utc: "2026-12-19T00:00:00Z".into(),
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Focus".into(),
        query_hash: "0123456789abcdef".into(),
        id: id.into(),
        price_amount: amt,
        price_currency: "divine".into(),
        item: serde_json::json!({
            "rarity": "Rare",
            "baseType": "Tasalian Focus",
            "ilvl": 82,
            "explicitMods": ["+120 to maximum Energy Shield"]
        }),
        listing: serde_json::json!({
            "price": { "amount": amt, "currency": "divine" }
        }),
    };

    let n1 = append_ingested_live_comps(&jsonl_path, &[mk_rec("id-1", 8.0), mk_rec("id-2", 12.0)])
        .expect("first append");
    assert_eq!(n1, 2);

    // Second append with duplicate id-2 and new id-3 -> only id-3 appended
    let n2 = append_ingested_live_comps(&jsonl_path, &[mk_rec("id-2", 12.0), mk_rec("id-3", 15.0)])
        .expect("second append");
    assert_eq!(n2, 1);

    let raw = fs::read_to_string(&jsonl_path).unwrap();
    let lines: Vec<&str> = raw.lines().collect();
    assert_eq!(lines.len(), 3);
    let parsed0: IngestedLiveCompRecord = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(parsed0.id, "id-1");
    assert_eq!(parsed0.item["baseType"], "Tasalian Focus");
}

#[test]
fn poe2price_mod_factors_boost_high_multiplier_filters_into_top_4() {
    // Without mod_factors: +1 Minion, Spirit, MinionLife, Rarity win the 4 slots (EleRes, MinionCrit, MinionSpd dropped).
    // With poe2price -m factors: +1 Minion (x21.26), EleRes (x3.31), Minion Crit (x2.24), Minion AS (x1.70)
    // must automatically claim all 4 Trade2 filter slots!
    let mut inp = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Focus".into(),
        base_type: "Sacred Focus".into(),
        ilvl: 82,
        corrupted: false,
        es: 410.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 0.0,
        mods: vec![
            "+1 to Level of all Minion Skills (desecrated)".into(),
            "+40 to Spirit".into(),
            "Minions have 32% increased maximum Life".into(),
            "Minions have 9% increased Attack and Cast Speed".into(),
            "Minions have 24% increased Critical Hit Chance".into(),
            "20% increased Rarity of Items found".into(),
            "+45% to Lightning Resistance".into(),
            "+37% to Cold Resistance".into(),
        ],
        mod_factors: Vec::new(),
        ..Default::default()
    };

    let base_q = build_live_comp_search_query(&inp);
    let base_ids: Vec<&str> = base_q.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert_eq!(base_ids.len(), MAX_UNAUTH_STAT_FILTERS);
    assert!(
        !base_ids.contains(&STAT_ELE_RES),
        "baseline without mod_factors should drop EleRes past cap: {base_ids:?}"
    );

    inp.mod_factors = vec![
        ("+1 to Level of all Minion Skills".into(), 21.26),
        ("pseudo_total_elemental_resistance".into(), 3.31),
        ("Minions have 24% increased Critical Hit Chance".into(), 2.24),
        ("Minions have 9% increased Attack and Cast Speed".into(), 1.70),
        ("+40 to Spirit".into(), 1.05),
        ("Minions have 32% increased maximum Life".into(), 1.02),
        ("20% increased Rarity of Items found".into(), 0.85),
    ];

    let boosted_q = build_live_comp_search_query(&inp);
    let boosted_ids: Vec<&str> = boosted_q.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert_eq!(boosted_ids.len(), MAX_UNAUTH_STAT_FILTERS);
    assert_eq!(boosted_ids[0], STAT_MINION_LVL_DES);
    assert!(
        boosted_ids.contains(&STAT_ELE_RES),
        "x3.31 EleRes must win top-4 slot: {boosted_ids:?}"
    );
    assert!(
        boosted_ids.contains(&STAT_MINION_CRIT_CHANCE_EXP),
        "x2.24 Minion Crit must win top-4 slot: {boosted_ids:?}"
    );
    assert!(
        boosted_ids.contains(&STAT_MINION_SPEED_EXP),
        "x1.70 Minion AS must win top-4 slot: {boosted_ids:?}"
    );
    assert!(
        !boosted_ids.contains(&STAT_RARITY_EXP),
        "x0.85 Rarity must be displaced: {boosted_ids:?}"
    );
}

#[test]
fn all_54_poe2_1_0_slots_and_item_classes_map_to_valid_trade2_categories() {
    let expected_54: &[(&str, &str)] = &[
        ("Amulet", "accessory.amulet"),
        ("Belt", "accessory.belt"),
        ("Body Armour (DEX)", "armour.chest"),
        ("Body Armour (DEX/INT)", "armour.chest"),
        ("Body Armour (INT)", "armour.chest"),
        ("Body Armour (STR)", "armour.chest"),
        ("Body Armour (STR/DEX)", "armour.chest"),
        ("Body Armour (STR/DEX/INT)", "armour.chest"),
        ("Body Armour (STR/INT)", "armour.chest"),
        ("Boots (DEX)", "armour.boots"),
        ("Boots (DEX/INT)", "armour.boots"),
        ("Boots (INT)", "armour.boots"),
        ("Boots (STR)", "armour.boots"),
        ("Boots (STR/DEX)", "armour.boots"),
        ("Boots (STR/INT)", "armour.boots"),
        ("Bow", "weapon.bow"),
        ("Buckler", "armour.buckler"),
        ("Claw", "weapon.claw"),
        ("Crest Shield", "armour.crestshield"),
        ("Crossbow", "weapon.crossbow"),
        ("Dagger", "weapon.dagger"),
        ("Emerald Jewel", "jewel"),
        ("Flail", "weapon.flail"),
        ("Focus", "armour.focus"),
        ("Gloves (DEX)", "armour.gloves"),
        ("Gloves (DEX/INT)", "armour.gloves"),
        ("Gloves (INT)", "armour.gloves"),
        ("Gloves (STR)", "armour.gloves"),
        ("Gloves (STR/DEX)", "armour.gloves"),
        ("Gloves (STR/INT)", "armour.gloves"),
        ("Helmet (DEX)", "armour.helmet"),
        ("Helmet (DEX/INT)", "armour.helmet"),
        ("Helmet (INT)", "armour.helmet"),
        ("Helmet (STR)", "armour.helmet"),
        ("Helmet (STR/DEX)", "armour.helmet"),
        ("Helmet (STR/INT)", "armour.helmet"),
        ("One-Hand Axe", "weapon.oneaxe"),
        ("One-Hand Mace", "weapon.onemace"),
        ("One-Hand Sword", "weapon.onesword"),
        ("Quarterstaff", "weapon.warstaff"),
        ("Quiver", "armour.quiver"),
        ("Ring", "accessory.ring"),
        ("Ruby Jewel", "jewel"),
        ("Sapphire Jewel", "jewel"),
        ("Sceptre", "weapon.sceptre"),
        ("Spear", "weapon.spear"),
        ("Staff", "weapon.staff"),
        ("Talisman", "weapon.talisman"),
        ("Targe", "armour.targe"),
        ("Tower Shield", "armour.towershield"),
        ("Two-Hand Axe", "weapon.twoaxe"),
        ("Two-Hand Mace", "weapon.twomace"),
        ("Two-Hand Sword", "weapon.twosword"),
        ("Wand", "weapon.wand"),
    ];
    assert_eq!(expected_54.len(), 54);
    for &(slot, want) in expected_54 {
        let got = slot_key_to_trade2_category(slot)
            .unwrap_or_else(|| panic!("slot '{slot}' returned None"));
        assert_eq!(got, want, "slot '{slot}' mapped to wrong Trade2 category");
        assert!(
            VALID_TRADE2_CATEGORIES.contains(&got),
            "category '{got}' for '{slot}' is not in VALID_TRADE2_CATEGORIES"
        );
    }

    // Also verify raw PoE2 Item Class plurals / hyphenless / Trap / Flask forms
    for &(raw_cls, want) in &[
        ("Two Hand Swords", "weapon.twosword"),
        ("One Hand Swords", "weapon.onesword"),
        ("Two-Handed Sword", "weapon.twosword"),
        ("Two Hand Axes", "weapon.twoaxe"),
        ("One Hand Axes", "weapon.oneaxe"),
        ("Two Hand Maces", "weapon.twomace"),
        ("One Hand Maces", "weapon.onemace"),
        ("Quarterstaves", "weapon.warstaff"),
        ("Staves", "weapon.staff"),
        ("Foci", "armour.focus"),
        ("Talismans", "weapon.talisman"),
        ("Traps", "weapon.trap"),
        ("Trap", "weapon.trap"),
        ("Shields", "armour.shield"),
        ("Jewels", "jewel"),
    ] {
        let got = slot_key_to_trade2_category(raw_cls)
            .unwrap_or_else(|| panic!("item class '{raw_cls}' returned None"));
        assert_eq!(got, want, "item class '{raw_cls}'");
        assert!(VALID_TRADE2_CATEGORIES.contains(&got));
    }

    // Regression test: Holy Longsword ("Two-Hand Sword") MUST emit type_filters.category = weapon.twosword
    // (never unfiltered across Quarterstaves / Talismans / Traps!)
    let sword = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Two-Hand Sword".into(),
        base_type: "Holy Longsword".into(),
        ilvl: 81,
        corrupted: false,
        es: 0.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 428.0,
        mods: vec![
            "61% increased Physical Damage + +140 to Accuracy Rating".into(),
            "111% increased Physical Damage".into(),
            "+26 to Dexterity".into(),
        ],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let built = build_live_comp_search_query(&sword);
    assert_eq!(
        built.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
        "weapon.twosword",
        "Two-Hand Sword query must filter category=weapon.twosword"
    );
    // Must NOT pin query.type to Holy Longsword (not a chase-implicit base; compares all 2H swords)
    assert!(
        built.query_body["query"].get("type").is_none(),
        "Holy Longsword should use weapon.twosword category, not single-base query.type"
    );
    assert!(
        built.filter_summary.iter().any(|s| s == "weapon.twosword"),
        "filter_summary must show weapon.twosword: {:?}",
        built.filter_summary
    );
}

#[test]
fn smart_stat_selection_handles_uncovered_slots_spirit_exact_min_rarity_implicit_and_magic_bases() {
    // 1. Spirit uses exact-min (scale 1.0), not 0.85x
    let amu = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Amulet".into(),
        base_type: "Gold Amulet".into(),
        ilvl: 82,
        corrupted: false,
        es: 0.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 0.0,
        mods: vec![
            "20% increased Rarity of Items found (implicit)".into(),
            "+48 to Spirit".into(),
            "22% increased Rarity of Items found".into(),
        ],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let q_amu = build_live_comp_search_query(&amu);
    assert_eq!(q_amu.query_body["query"]["type"], "Gold Amulet");
    let and_filters = q_amu.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap();
    let spirit_f = and_filters
        .iter()
        .find(|f| f["id"] == STAT_SPIRIT_EXP)
        .expect("Spirit filter must be present");
    assert_eq!(spirit_f["value"]["min"], 48, "Spirit must use exact-min");
    // Rarity incl. implicit emits weight group summing explicit + implicit rarity
    let stats_arr = q_amu.query_body["query"]["stats"].as_array().unwrap();
    assert!(
        stats_arr.iter().any(|g| g["type"] == "weight" && g["value"]["min"] == 35),
        "expected weight sum group for implicit+explicit rarity (42 * 0.85 = 35): {stats_arr:?}"
    );

    // 2. Hybrid Armour with Armour-to-Ele + lowered dual-defence thresholds
    let hybrid = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Boots (STR/INT)".into(),
        base_type: "Steeltoe Boots".into(),
        ilvl: 82,
        corrupted: false,
        es: 60.0,
        ev: 0.0,
        ar: 90.0,
        total_dps: 0.0,
        mods: vec![
            "35% increased Movement Speed".into(),
            "38% of Armour also applies to Elemental Damage".into(),
        ],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let q_hyb = build_live_comp_search_query(&hybrid);
    assert_eq!(
        q_hyb.query_body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
        51
    );
    assert_eq!(
        q_hyb.query_body["query"]["filters"]["equipment_filters"]["filters"]["ar"]["min"],
        76
    );
    assert!(
        q_hyb.query_body["query"]["stats"][0]["filters"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["id"].as_str())
            .any(|id| id == STAT_ARMOUR_TO_ELE_EXP)
    );

    // 3. T1 single-attribute on Ring emits pseudo single-attr instead of only generic Attrs
    let ring = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Ring".into(),
        base_type: "Ruby Ring".into(),
        ilvl: 82,
        corrupted: false,
        es: 0.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 0.0,
        mods: vec!["+31 to Intelligence".into(), "+95 to maximum Life".into()],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let q_ring = build_live_comp_search_query(&ring);
    let ring_ids: Vec<&str> = q_ring.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(
        ring_ids.contains(&STAT_INT_PSEUDO),
        "T1 Int on Ring must emit pseudo_total_intelligence: {ring_ids:?}"
    );
    assert!(
        !ring_ids.contains(&STAT_ATTRS),
        "generic Attrs should not duplicate T1 single-attr on Ring: {ring_ids:?}"
    );

    // 4. Dagger / Greathammer / Spear / Talisman / Staff mapping & 1H DPS/pDPS
    assert_eq!(slot_key_to_trade2_category("Greathammer"), Some("weapon.twomace"));
    assert_eq!(slot_key_to_trade2_category("Mace"), Some("weapon.onemace"));
    let dagger = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Dagger".into(),
        base_type: "Glass Shank".into(),
        ilvl: 81,
        corrupted: false,
        es: 0.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 135.0,
        mods: vec![
            "120% increased Physical Damage".into(),
            "+3.5% to Critical Hit Chance".into(),
            "20% increased Attack Speed".into(),
        ],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let q_dag = build_live_comp_search_query(&dagger);
    assert_eq!(
        q_dag.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
        "weapon.dagger"
    );
    assert_eq!(
        q_dag.query_body["query"]["filters"]["equipment_filters"]["filters"]["dps"]["min"],
        114
    );
    assert_eq!(
        q_dag.query_body["query"]["filters"]["equipment_filters"]["filters"]["pdps"]["min"],
        108
    );

    // 5. Magic base filtering (`rarity: magic` + exact `ilvl >= 79` + exact `query.type`)
    let magic = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Boots (INT)".into(),
        base_type: "Sekhema Sandals".into(),
        ilvl: 82,
        corrupted: false,
        es: 110.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 0.0,
        mods: vec!["Rarity: Magic".into(), "35% increased Movement Speed".into()],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let q_mag = build_live_comp_search_query(&magic);
    assert_eq!(
        q_mag.query_body["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
        "magic"
    );
    assert_eq!(
        q_mag.query_body["query"]["filters"]["type_filters"]["filters"]["ilvl"]["min"],
        82
    );
    assert!(
        q_mag
            .query_body
            .pointer("/query/filters/misc_filters/filters/ilvl")
            .is_none(),
        "ilvl must NEVER be placed under misc_filters"
    );
    assert_eq!(q_mag.query_body["query"]["type"], "Sekhema Sandals");
}

#[test]
fn conflict_pruning_separates_attack_damage_and_spell_chaos_caster_mods() {
    // Direct helper check on a Ring with both EleAtkDmg and SpellDmg + neutral Life
    let raw_filters = vec![
        serde_json::json!({ "id": STAT_ELE_ATK_DMG_EXP, "value": { "min": 35 } }),
        serde_json::json!({ "id": STAT_SPELL_DMG_EXP, "value": { "min": 50 } }),
        serde_json::json!({ "id": STAT_CHAOS_DMG_EXP, "value": { "min": 40 } }),
        serde_json::json!({ "id": STAT_LIFE, "value": { "min": 80 } }),
    ];
    let pruned = prune_conflicting_stat_filters(raw_filters, "Ring", 0.0);
    let ids: Vec<&str> = pruned.iter().filter_map(|f| f["id"].as_str()).collect();
    assert!(ids.contains(&STAT_SPELL_DMG_EXP));
    assert!(ids.contains(&STAT_CHAOS_DMG_EXP));
    assert!(ids.contains(&STAT_LIFE));
    assert!(!ids.contains(&STAT_ELE_ATK_DMG_EXP), "attack mod must be pruned: {ids:?}");

    // End-to-end query on a Staff (+5 Spell + 80% Spell Dmg + stray 18% Attack Speed + 40% EleAtk):
    // must keep Spell/Caster mods and drop Attack mods so neutral Chaos Res takes the open slot!
    let staff = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Staff".into(),
        base_type: "Voltaic Staff".into(),
        ilvl: 82,
        corrupted: false,
        es: 0.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 0.0,
        mods: vec![
            "+5 to Level of all Spell Skills".into(),
            "95% increased Spell Damage".into(),
            "24% increased Cast Speed".into(),
            "45% increased Elemental Damage with Attacks".into(),
            "18% increased Attack Speed".into(),
            "+22% to Chaos Resistance".into(),
        ],
        mod_factors: Vec::new(),
        ..Default::default()
    };
    let q_staff = build_live_comp_search_query(&staff);
    let s_ids: Vec<&str> = q_staff.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(s_ids.contains(&STAT_SPELL_LVL_EXP));
    assert!(s_ids.contains(&STAT_SPELL_DMG_EXP));
    assert!(s_ids.contains(&STAT_CAST_SPEED_EXP));
    assert!(s_ids.contains(&STAT_CHAOS_RES));
    assert!(!s_ids.contains(&STAT_ELE_ATK_DMG_EXP));
    assert!(!s_ids.contains(&STAT_ATK_SPEED_EXP));
}

#[test]
fn price_reliability_classification_and_backwards_compat_cache_deserialization() {
    assert_eq!(
        compute_price_reliability(10, 5.0, 10.0, 12.0),
        PriceReliability::High
    );
    // Stale median age (> 48h) downgrades High -> Moderate
    assert_eq!(
        compute_price_reliability(10, 5.0, 10.0, 60.0),
        PriceReliability::Moderate
    );
    // Wide spread (q75/q25 = 3.0 > 2.2, <= 4.5) -> Moderate
    assert_eq!(
        compute_price_reliability(10, 2.0, 6.0, 10.0),
        PriceReliability::Moderate
    );
    // Too wide spread (q75/q25 = 5.0 > 4.5) -> Low
    assert_eq!(
        compute_price_reliability(10, 2.0, 10.0, 10.0),
        PriceReliability::Low
    );
    // Fewer than 3 comps -> Low
    assert_eq!(
        compute_price_reliability(2, 5.0, 6.0, 4.0),
        PriceReliability::Low
    );
    assert_eq!(PriceReliability::High.to_string(), "High");
    assert_eq!(PriceReliability::Moderate.as_str(), "Moderate");
    assert_eq!(PriceReliability::Low.as_str(), "Low");

    // Legacy LiveCompsResult JSON without `reliability` / `q25_div` / `q75_div` deserializes cleanly
    let legacy_json = r#"{
        "schema_version": 1,
        "league": "Conquerors of Wraeclast",
        "slot_key": "Focus",
        "query_hash": "0123456789abcdef",
        "fetched_at_utc": "2026-12-19T00:00:00Z",
        "fetched_at_epoch_s": 1700000000,
        "from_cache": false,
        "elapsed_ms": 120.0,
        "total_matches": 5,
        "comp_count": 5,
        "floor_div": 4.0,
        "median_div": 6.0
    }"#;
    let parsed: LiveCompsResult = serde_json::from_str(legacy_json).expect("legacy cache parses");
    assert_eq!(parsed.reliability, PriceReliability::Low);
    assert_eq!(parsed.q25_div, None);
    assert_eq!(parsed.q75_div, None);
}

#[test]
fn build_unique_high_roll_query_targets_exact_unique_and_90pct_explicit_mins() {
    let txt = "\
Item Class: Belts
Rarity: Unique
Ingenuity
Utility Belt
--------
Item Level: 82
--------
78(40-80)% increased bonuses gained from Equipped Rings
+45(30-50) to Spirit
+72(50-80) to maximum Life
+24(15-25)% to Chaos Resistance
+40(20-45)% to Fire Resistance";

    let q = build_unique_high_roll_query(txt).expect("unique high roll query");
    assert_eq!(q["query"]["status"]["option"], "securable");
    assert_eq!(q["query"]["name"], "Ingenuity");
    assert_eq!(q["query"]["type"], "Utility Belt");
    assert_eq!(
        q["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
        "unique"
    );
    assert_eq!(q["sort"]["price"], "asc");
    let filters = q["query"]["stats"][0]["filters"].as_array().unwrap();
    assert!(filters.len() <= MAX_UNAUTH_STAT_FILTERS);
    assert_eq!(filters.len(), 4);
    let ring_f = filters
        .iter()
        .find(|f| f["id"] == STAT_RING_BONUS_EXP)
        .expect("Ingenuity ring bonus filter");
    // 78 * 0.90 = 70.2 -> ceil = 71 (>= 90% of 78)
    assert_eq!(ring_f["value"]["min"], 71);
    let chaos_f = filters
        .iter()
        .find(|f| f["id"] == STAT_CHAOS_RES_EXP)
        .expect("Chaos Res filter");
    // 24 * 0.90 = 21.6 -> ceil = 22
    assert_eq!(chaos_f["value"]["min"], 22);

    // Non-unique returns None
    assert!(build_unique_high_roll_query("Rarity: Rare\nGrim Tread\nSekhema Sandals").is_none());

    // Deterministic unique_high_roll_query_hash + 0ms disk cache lookup roundtrip
    let (h1, _, nm1) = unique_high_roll_query_hash(txt, "Conquerors of Wraeclast")
        .expect("unique query hash");
    let (h2, _, nm2) = unique_high_roll_query_hash(txt, "Conquerors of Wraeclast")
        .expect("unique query hash repeat");
    assert_eq!(h1, h2);
    assert_eq!(nm1, "Ingenuity");
    assert_eq!(nm2, "Ingenuity");

    let dir = std::env::temp_dir().join(format!(
        "poe2_unique_cache_{}_{}",
        std::process::id(),
        now_epoch_secs()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let cache_path = live_comps_cache_path(&dir);
    let seeded = LiveCompsResult {
        schema_version: LIVE_COMPS_SCHEMA_VERSION,
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Unique".into(),
        query_hash: h1.clone(),
        fetched_at_epoch_s: now_epoch_secs(),
        comp_count: 8,
        floor_div: Some(12.0),
        q25_div: Some(13.0),
        median_div: Some(15.0),
        q75_div: Some(18.0),
        reliability: PriceReliability::High,
        ..Default::default()
    };
    save_cached_live_comps_atomic(&cache_path, &seeded).unwrap();
    let hit = lookup_cached_unique_high_roll_comps(txt, "Conquerors of Wraeclast", &dir)
        .expect("unique disk cache hit");
    assert!(hit.from_cache);
    assert_eq!(hit.median_div, Some(15.0));
    assert_eq!(hit.reliability, PriceReliability::High);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sceptre_ally_ele_res_never_leaks_into_player_ele_res_filter() {
    let inp = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Sceptre".into(),
        base_type: "Chronal Sceptre".into(),
        ilvl: 83,
        mods: vec![
            "59% increased Spirit".into(),
            "Allies in your Presence deal 85% increased Damage".into(),
            "Allies in your Presence have +12% to all Elemental Resistances".into(),
            "Allies in your Presence have 13% increased Attack Speed".into(),
        ],
        ..Default::default()
    };
    let built = build_live_comp_search_query(&inp);
    let s = built.query_body.to_string();
    assert!(
        !s.contains(STAT_ELE_RES),
        "Allies in your Presence All Ele Res must NEVER emit player pseudo_total_elemental_resistance: {s}"
    );
}

#[test]
fn two_step_relaxation_handles_ghoul_knuckle_storm_whorl_and_brimstone_torc() {
    // 1. Ghoul Knuckle (Unset Ring with Minion Speed, Minion Crit, Minion Dmg, Chaos Res)
    let ghoul_knuckle = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Ring".into(),
        base_type: "Unset Ring".into(),
        ilvl: 82,
        mods: vec![
            "Minions deal 28% increased Damage".into(),
            "Minions have 14% increased Attack and Cast Speed".into(),
            "Minions have 30% increased Critical Hit Chance".into(),
            "+24% to Chaos Resistance".into(),
        ],
        mod_factors: vec![
            ("Minions have 14% increased Attack and Cast Speed".into(), 3.8),
            ("Minions have 30% increased Critical Hit Chance".into(), 2.9),
            ("Minions deal 28% increased Damage".into(), 2.1),
            ("+24% to Chaos Resistance".into(), 1.3),
        ],
        ..Default::default()
    };
    let gk_tight = build_live_comp_search_query(&ghoul_knuckle);
    let gk_relax = build_relaxed_live_comp_search_query(&ghoul_knuckle);
    assert_eq!(gk_tight.query_body["query"]["type"], "Unset Ring");
    assert_eq!(gk_relax.query_body["query"]["type"], "Unset Ring");
    let gk_t_filters = gk_tight.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap();
    let gk_r_filters = gk_relax.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap();
    assert_eq!(gk_t_filters.len(), 4);
    assert_eq!(
        gk_r_filters.len(),
        3,
        "Step 2 must drop the lowest-weight stat filter (4 -> 3): {gk_r_filters:?}"
    );
    // Chaos Res (lowest factor x1.3) dropped in Step 2; top 3 Minion mods preserved with relaxed ~70% mins
    let gk_r_ids: Vec<&str> = gk_r_filters
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(gk_r_ids.contains(&STAT_MINION_SPEED_EXP));
    assert!(gk_r_ids.contains(&STAT_MINION_CRIT_CHANCE_EXP));
    assert!(gk_r_ids.contains(&STAT_MINION_DMG_EXP));
    assert!(!gk_r_ids.contains(&STAT_CHAOS_RES));
    let dmg_tight_min = gk_t_filters
        .iter()
        .find(|f| f["id"] == STAT_MINION_DMG_EXP)
        .unwrap()["value"]["min"]
        .as_u64()
        .unwrap();
    let dmg_relax_min = gk_r_filters
        .iter()
        .find(|f| f["id"] == STAT_MINION_DMG_EXP)
        .unwrap()["value"]["min"]
        .as_u64()
        .unwrap();
    assert_eq!(dmg_tight_min, 23); // floor(28 * 0.85)
    assert_eq!(dmg_relax_min, 19); // floor(28 * 0.70)

    // 2. Storm Whorl (Q60 Breach Ring with +20% Max Quality, Amanamu Desecrated Minion Dmg Recent,
    //    56% Minion Crit Chance, 32% Minion Crit Dmg)
    let storm_whorl = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Ring".into(),
        base_type: "Breach Ring".into(),
        ilvl: 82,
        min_quality: Some(50),
        is_desecrated: true,
        has_max_quality_20: true,
        mods: vec![
            "+20% to Maximum Quality".into(),
            "Minions deal 27% increased Damage if you've Hit Recently (desecrated)".into(),
            "Minions have 56% increased Critical Hit Chance".into(),
            "Minions have 32% increased Critical Damage Bonus".into(),
        ],
        mod_factors: vec![
            ("+20% to Maximum Quality".into(), 4.5),
            ("Minions have 56% increased Critical Hit Chance".into(), 3.2),
            ("Minions have 32% increased Critical Damage Bonus".into(), 2.6),
            (
                "Minions deal 27% increased Damage if you've Hit Recently".into(),
                1.8,
            ),
        ],
        ..Default::default()
    };
    let sw_tight = build_live_comp_search_query(&storm_whorl);
    let sw_relax = build_relaxed_live_comp_search_query(&storm_whorl);
    assert_eq!(sw_tight.query_body["query"]["type"], "Breach Ring");
    assert_eq!(
        sw_tight.query_body["query"]["filters"]["misc_filters"]["filters"]["quality"]["min"],
        50
    );
    assert_eq!(
        sw_relax.query_body["query"]["filters"]["misc_filters"]["filters"]["quality"]["min"],
        40,
        "Q50+ Breach Ring should relax to Q40+ in Step 2"
    );
    let sw_t_ids: Vec<&str> = sw_tight.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(sw_t_ids.contains(&STAT_MAX_QUALITY_CRAFT));
    assert!(sw_t_ids.contains(&STAT_MINION_DMG_RECENT_DES));
    assert_eq!(
        sw_relax.query_body["query"]["stats"][0]["filters"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // 3. Brimstone Torc (Q34 +4 Minion Amulet with +45 Spirit, 24% Max ES, +20% Max Quality)
    let brimstone_torc = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Amulet".into(),
        base_type: "Bloodstone Amulet".into(),
        ilvl: 82,
        min_quality: Some(34),
        has_max_quality_20: true,
        mods: vec![
            "+4 to Level of all Minion Skills".into(),
            "+45 to Spirit".into(),
            "24% increased maximum Energy Shield".into(),
            "+20% to Maximum Quality".into(),
        ],
        mod_factors: vec![
            ("+4 to Level of all Minion Skills".into(), 18.0),
            ("+20% to Maximum Quality".into(), 5.0),
            ("+45 to Spirit".into(), 3.2),
            ("24% increased maximum Energy Shield".into(), 1.6),
        ],
        ..Default::default()
    };
    let bt_tight = build_live_comp_search_query(&brimstone_torc);
    let bt_relax = build_relaxed_live_comp_search_query(&brimstone_torc);
    // Q34 breakpoint MUST stay 34 in BOTH Step 1 and Step 2!
    assert_eq!(
        bt_tight.query_body["query"]["filters"]["misc_filters"]["filters"]["quality"]["min"],
        34
    );
    assert_eq!(
        bt_relax.query_body["query"]["filters"]["misc_filters"]["filters"]["quality"]["min"],
        34
    );
    let bt_r_filters = bt_relax.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap();
    assert_eq!(bt_r_filters.len(), 3);
    // +4 Minion stays exact +4, while Spirit relaxes from 45 -> floor(45 * 0.70) = 31
    let min_lvl_r = bt_r_filters
        .iter()
        .find(|f| f["id"] == STAT_MINION_LVL_EXP)
        .unwrap()["value"]["min"]
        .as_u64()
        .unwrap();
    assert_eq!(min_lvl_r, 4);
    let spirit_r = bt_r_filters
        .iter()
        .find(|f| f["id"] == STAT_SPIRIT_EXP)
        .unwrap()["value"]["min"]
        .as_u64()
        .unwrap();
    assert_eq!(spirit_r, 31);
}

#[test]
fn poe2_1_0_1_crit_ids_sanctified_desecrated_swap_dual_res_pdps_and_outlier_trim() {
    // 1. Martial weapon local crit -> explicit.stat_2375316951; Quiver -> explicit.stat_2194114101;
    //    Caster / Ring -> global explicit.stat_587431675
    let qs = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Quarterstaff".into(),
        base_type: "Gothic Quarterstaff".into(),
        ilvl: 82,
        total_dps: 650.0,
        phys_dps: 420.0,
        mods: vec![
            "120% increased Physical Damage".into(),
            "52% increased Critical Hit Chance".into(),
        ],
        ..Default::default()
    };
    let q_qs = build_live_comp_search_query(&qs);
    let qs_ids: Vec<&str> = q_qs.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(
        qs_ids.contains(&STAT_WEAPON_LOCAL_CRIT_CHANCE_EXP),
        "martial weapon crit must emit explicit.stat_2375316951: {qs_ids:?}"
    );
    assert!(!qs_ids.contains(&STAT_CRIT_CHANCE_EXP));
    // Real phys_dps (420 * 0.80 = 336) instead of total_dps (650 * 0.80 = 520)!
    assert_eq!(
        q_qs.query_body["query"]["filters"]["equipment_filters"]["filters"]["pdps"]["min"],
        336
    );
    // Clean item emits BOTH corrupted=false AND sanctified=false
    let clean_misc = &q_qs.query_body["query"]["filters"]["misc_filters"]["filters"];
    assert_eq!(clean_misc["corrupted"]["option"], "false");
    assert_eq!(clean_misc["sanctified"]["option"], "false");

    let quiver = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Quiver".into(),
        base_type: "Primed Quiver".into(),
        ilvl: 82,
        mods: vec!["34% increased Critical Hit Chance for Attacks".into()],
        ..Default::default()
    };
    let q_quiv = build_live_comp_search_query(&quiver);
    let quiv_ids: Vec<&str> = q_quiv.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(
        quiv_ids.contains(&STAT_ATK_CRIT_CHANCE_EXP),
        "Quiver crit must emit explicit.stat_2194114101: {quiv_ids:?}"
    );

    let wand = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Wand".into(),
        base_type: "Siphoning Wand".into(),
        ilvl: 82,
        mods: vec!["35% increased Critical Hit Chance".into()],
        ..Default::default()
    };
    let q_wand = build_live_comp_search_query(&wand);
    let wand_ids: Vec<&str> = q_wand.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(
        wand_ids.contains(&STAT_CRIT_CHANCE_EXP),
        "Caster global crit must keep explicit.stat_587431675: {wand_ids:?}"
    );

    // 2. Sanctified item emits sanctified=true instead of corrupted=true
    let mut sanc = wand.clone();
    sanc.is_sanctified = true;
    let q_sanc = build_live_comp_search_query(&sanc);
    let sanc_misc = &q_sanc.query_body["query"]["filters"]["misc_filters"]["filters"];
    assert_eq!(sanc_misc["sanctified"]["option"], "true");
    assert!(sanc_misc.get("corrupted").is_none());

    // 3. Generalized explicit. -> desecrated. swap on Focus +1 Spell Skills without flipping explicit mods
    let foc_desec = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Focus".into(),
        base_type: "Tasalian Focus".into(),
        ilvl: 82,
        es: 360.0,
        is_desecrated: true,
        mods: vec![
            "+1 to Level of all Spell Skills (desecrated)".into(),
            "72% increased Spell Damage".into(),
            "24% increased Cast Speed".into(),
        ],
        ..Default::default()
    };
    let q_foc = build_live_comp_search_query(&foc_desec);
    let foc_ids: Vec<&str> = q_foc.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(
        foc_ids.contains(&"desecrated.stat_124131830"),
        "desecrated +1 Spell Skills must swap to desecrated.stat_124131830: {foc_ids:?}"
    );
    assert!(
        foc_ids.contains(&STAT_SPELL_DMG_EXP),
        "explicit Spell Damage must NOT be flipped to desecrated: {foc_ids:?}"
    );
    assert!(
        foc_ids.contains(&STAT_CAST_SPEED_EXP),
        "explicit Cast Speed must NOT be flipped to desecrated: {foc_ids:?}"
    );

    // Non-desecrated MinionDmgRecent on an item whose *other* mod is desecrated must stay explicit!
    let ring_exp_recent = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Ring".into(),
        base_type: "Unset Ring".into(),
        ilvl: 82,
        is_desecrated: true,
        mods: vec![
            "Minions deal 28% increased Damage if you've Hit Recently".into(),
            "+16% to Fire and Cold Resistances (implicit)".into(),
        ],
        ..Default::default()
    };
    let q_ring_rec = build_live_comp_search_query(&ring_exp_recent);
    let ring_rec_filters = q_ring_rec.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap();
    let ring_rec_ids: Vec<&str> = ring_rec_filters
        .iter()
        .filter_map(|f| f["id"].as_str())
        .collect();
    assert!(
        ring_rec_ids.contains(&STAT_MINION_DMG_RECENT_EXP),
        "explicit MinionDmgRecent must NOT flip to desecrated via item-level is_desecrated: {ring_rec_ids:?}"
    );
    assert!(!ring_rec_ids.contains(&STAT_MINION_DMG_RECENT_DES));

    // 4. Dual-element res ("+16% to Fire and Cold Resistances") counts 2 * 16 = 32 -> floor(32 * 0.80) = 25
    let ele_res_f = ring_rec_filters
        .iter()
        .find(|f| f["id"] == STAT_ELE_RES)
        .expect("dual-element res must emit pseudo_total_elemental_resistance");
    assert_eq!(ele_res_f["value"]["min"], 25);

    // 5. Statistical bottom-outlier trimming + defensive corrupted/sanctified item skip
    assert_eq!(
        trim_bottom_price_outliers(&[0.004, 8.0, 8.5, 9.0, 10.0]),
        &[8.0, 8.5, 9.0, 10.0]
    );
    assert_eq!(
        trim_bottom_price_outliers(&[2.0, 3.0, 4.0, 5.0]),
        &[2.0, 3.0, 4.0, 5.0]
    );
    assert!(should_skip_fetched_item(
        &serde_json::json!({ "corrupted": true }),
        true,
        true
    ));
    assert!(should_skip_fetched_item(
        &serde_json::json!({ "sanctified": true }),
        true,
        true
    ));
    assert!(!should_skip_fetched_item(
        &serde_json::json!({ "sanctified": true }),
        false,
        false
    ));
}

#[test]
fn k32_trade2_ilvl_in_type_filters_and_never_sets_name_on_rare() {
    // Rare Boots i82, Rare Ring i81, Magic Boots i82 (tight + relaxed) MUST always put `ilvl`
    // under `type_filters.filters.ilvl`, NEVER under `misc_filters.filters.ilvl`, and MUST NEVER
    // set `query.name` on Rare or Magic queries.
    let cases = vec![
        LiveCompQueryInput {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Boots (INT)".into(),
            base_type: "Sekhema Sandals".into(),
            ilvl: 82,
            corrupted: false,
            es: 220.0,
            mods: vec!["35% increased Movement Speed".into()],
            ..Default::default()
        },
        LiveCompQueryInput {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Ring".into(),
            base_type: "Breach Ring".into(),
            ilvl: 81,
            corrupted: false,
            mods: vec!["Minions deal 29% increased Damage".into()],
            ..Default::default()
        },
        LiveCompQueryInput {
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Boots (INT)".into(),
            base_type: "Sekhema Sandals".into(),
            ilvl: 82,
            corrupted: false,
            mods: vec!["Rarity: Magic".into(), "35% increased Movement Speed".into()],
            ..Default::default()
        },
    ];
    for input in &cases {
        for q in [
            build_live_comp_search_query(input),
            build_relaxed_live_comp_search_query(input),
        ] {
            assert!(
                q.query_body.pointer("/query/filters/misc_filters/filters/ilvl").is_none(),
                "misc_filters.filters.ilvl must NEVER be set: {}",
                q.query_body
            );
            assert!(
                q.query_body.pointer("/query/name").is_none(),
                "query.name must NEVER be set for Rare/Magic items: {}",
                q.query_body
            );
        }
        let tight = build_live_comp_search_query(input);
        assert!(
            tight
                .query_body
                .pointer("/query/filters/type_filters/filters/ilvl/min")
                .and_then(|v| v.as_u64())
                .is_some(),
            "tight i81+ query must emit type_filters.filters.ilvl.min: {}",
            tight.query_body
        );
    }
}

#[test]
fn k80_dynamic_trade2_stat_catalog_resolves_mods_and_ranks_pandemonium_wish() {
    // 1. Dynamic PoE2 1.0 catalog resolves previously-unmapped mods cleanly
    let cat = trade2_stat_catalog();
    assert!(cat.len() >= 3000, "catalog must cover 3000+ PoE2 1.0 stats, got {}", cat.len());
    assert_eq!(
        resolve_trade2_stat_id("20% increased Cooldown Recovery Rate", Trade2StatCategory::Explicit)
            .as_deref(),
        Some("explicit.stat_1004011302")
    );
    assert_eq!(
        resolve_trade2_stat_id(
            "Minions' Strikes have Melee Splash",
            Trade2StatCategory::Explicit
        )
        .as_deref(),
        Some("explicit.stat_3249412463")
    );
    assert_eq!(
        resolve_trade2_stat_id(
            "Gain 11% of Elemental Damage as Extra Cold Damage",
            Trade2StatCategory::Explicit
        )
        .as_deref(),
        Some("explicit.stat_1158842087")
    );
    // Fallback works even when catalog is None
    assert_eq!(
        resolve_trade2_stat_id_with_catalog(
            None,
            "+1 to Level of all Spell Skills",
            Trade2StatCategory::Explicit
        )
        .as_deref(),
        Some("explicit.stat_124131830")
    );

    // 2. Model-ranked query on Pandemonium Wish selects ES >= 90% + top 4 learned value drivers
    let mut model = crate::local_model::LocalFactorModel::new("Conquerors of Wraeclast");
    let slot = model.slots.entry("Focus".into()).or_default();
    let mut add_curve = |k: &str, roll: f64, log_m: f64| {
        let c = slot.mods.entry(k.into()).or_default();
        c.observe(roll, log_m, 10.0, 1_750_000_000);
        c.total_samples = 20;
    };
    add_curve("+# to Level of all Spell Skills", 1.0, 4.05);
    add_curve("#% increased Cooldown Recovery Rate", 20.0, 2.18);
    add_curve("Gain #% of Elemental Damage as Extra Cold Damage", 11.0, 1.00);
    add_curve("#% increased Cast Speed", 30.0, 0.46);
    add_curve("#% increased Mana Regeneration Rate", 65.0, 0.44);
    add_curve("Minions' Strikes have Melee Splash", 1.0, 1.50);

    let pandemonium = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Focus".into(),
        base_type: "Leyline Focus".into(),
        ilvl: 81,
        es: 353.0,
        mods: vec![
            "20% increased Cooldown Recovery Rate".into(),
            "+80 to maximum Energy Shield".into(),
            "77% increased Energy Shield".into(),
            "+1 to Level of all Spell Skills".into(),
            "65% increased Mana Regeneration Rate".into(),
            "Gain 11% of Elemental Damage as Extra Cold Damage".into(),
            "30% increased Cast Speed".into(),
        ],
        ..Default::default()
    };

    let ov = crate::local_model::ModelOverridesFile::default();
    let q = build_live_comp_query_with_model(&pandemonium, Some(&model), Some(&ov), false);
    assert_eq!(
        q.query_body["query"]["filters"]["equipment_filters"]["filters"]["es"]["min"],
        317,
        "353 ES (>=350) must filter ES >= 90% (317): {}",
        q.query_body
    );
    let filters = q.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .expect("and filters array");
    assert_eq!(filters.len(), MAX_UNAUTH_STAT_FILTERS);
    let ids: Vec<&str> = filters
        .iter()
        .filter_map(|f| f.get("id").and_then(|v| v.as_str()))
        .collect();
    assert_eq!(
        ids,
        vec![
            "explicit.stat_124131830",
            "explicit.stat_1004011302",
            "explicit.stat_1158842087",
            "explicit.stat_2891184298",
        ],
        "Pandemonium Wish top 4 must be +Spell, CDR, Extra Cold, Cast Speed (dropping Mana Regen & local ES): {ids:?}"
    );

    // 3. Numberless boolean mod emits `{ "id": ... }` without a bogus numeric `min`
    let splash_item = LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Focus".into(),
        base_type: "Leyline Focus".into(),
        ilvl: 81,
        es: 300.0,
        mods: vec!["Minions' Strikes have Melee Splash".into()],
        ..Default::default()
    };
    let q_splash = build_live_comp_query_with_model(&splash_item, Some(&model), Some(&ov), false);
    let splash_filters = q_splash.query_body["query"]["stats"][0]["filters"]
        .as_array()
        .expect("splash filters");
    assert_eq!(splash_filters[0]["id"], "explicit.stat_3249412463");
    assert!(
        splash_filters[0].get("value").is_none(),
        "boolean mod must omit numeric value.min: {}",
        splash_filters[0]
    );
}
