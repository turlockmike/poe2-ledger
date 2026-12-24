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
        elapsed_ms: 420.0,
        total_matches: 14,
        comp_count: 2,
        floor_div: Some(8.0),
        median_div: Some(10.0),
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
