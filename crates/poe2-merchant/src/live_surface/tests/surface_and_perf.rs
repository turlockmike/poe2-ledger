//! Live surface unit & regression tests for rate limiting, resumable warming,
//! survivorship/age-decay weighting, data-driven strata, and hot-loop performance budgets.

#![forbid(unsafe_code)]

#[allow(unused_imports)]
use super::super::parse::*;
#[allow(unused_imports)]
use super::super::queries::*;
#[allow(unused_imports)]
use super::super::rate_limit::*;
#[allow(unused_imports)]
use super::super::slot_eval::*;
#[allow(unused_imports)]
use super::super::types::*;
#[allow(unused_imports)]
use super::super::*;
#[allow(unused_imports)]
use super::{make_focus_listing, make_glove_listing, make_listing, wave_b2_temp_dir};
#[allow(unused_imports)]
use crate::live_comps::{Trade2RateLimitState, save_trade2_rate_limit};
#[allow(unused_imports)]
use poe2_craft_solver::lookup_base;
#[allow(unused_imports)]
use poe2_craft_solver::state::*;
#[allow(unused_imports)]
use std::collections::{HashMap, HashSet};
#[allow(unused_imports)]
use std::fs;
#[allow(unused_imports)]
use std::time::{Duration, Instant};

#[test]
fn wave2b_mid_warm_429_preserves_unfetched_previous_strata() {
    let prev = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Focus".into(),
        slot_id: SLOT_FOCUS,
        fetched_at_utc: "2026-12-21T00:00:00Z".into(),
        fetched_at_epoch_s: 1_700_000_000,
        chaos_per_div: 22.5,
        ex_per_div: 250.0,
        queries: vec![
            SurfaceQueryMeta {
                tag: "f_m1_es200".into(),
                total_matches: 100,
                fetched_count: 1,
                search_id: "old_m1".into(),
                ..Default::default()
            },
            SurfaceQueryMeta {
                tag: "f_es240_noskill".into(),
                total_matches: 200,
                fetched_count: 1,
                search_id: "old_noskill".into(),
                ..Default::default()
            },
        ],
        listings: vec![
            SurfaceListing {
                source_query: "f_m1_es200".into(),
                ..make_focus_listing("old_m1_1", 1, 0, 260.0, 45.0, 0.0, 4.0)
            },
            SurfaceListing {
                source_query: "f_es240_noskill".into(),
                ..make_focus_listing("old_ns_1", 0, 0, 320.0, 60.0, 0.0, 1.5)
            },
        ],
        clean_base_floor_by_base: HashMap::new(),
        ..Default::default()
    };

    // Simulate warming query 1 (`f_m1_es200`) succeeding and query 2 (`f_es240_noskill`) aborting on 429!
    let fresh_listings = vec![SurfaceListing {
        source_query: "f_m1_es200".into(),
        ..make_focus_listing("new_m1_1", 1, 0, 270.0, 50.0, 0.0, 5.0)
    }];
    let fresh_queries = vec![SurfaceQueryMeta {
        tag: "f_m1_es200".into(),
        total_matches: 120,
        fetched_count: 1,
        search_id: "new_m1".into(),
        ..Default::default()
    }];
    let mut completed = HashSet::new();
    completed.insert("f_m1_es200".to_string());

    let (merged_l, merged_q) =
        merge_surface_with_previous(&fresh_listings, &fresh_queries, Some(&prev), &completed);
    let ids: HashSet<&str> = merged_l.iter().map(|l| l.id.as_str()).collect();
    assert!(ids.contains("new_m1_1"), "must keep newly fetched listing");
    assert!(
        ids.contains("old_ns_1"),
        "429 abort MUST preserve un-fetched Pure-ES stratum from previous surface!"
    );
    assert!(
        !ids.contains("old_m1_1"),
        "completed query's stale listing should be replaced by fresh data"
    );
    assert!(
        merged_q.iter().any(|q| q.tag == "f_es240_noskill"),
        "must preserve un-fetched query metadata"
    );
}


#[test]
fn wave2b_multi_window_ggg_rate_limit_parser_respects_60s_and_300s_windows() {
    let mut hdrs: HashMap<&str, &str> = HashMap::new();
    hdrs.insert("x-rate-limit-ip", "5:10:60,15:60:120,30:300:600");
    hdrs.insert("x-rate-limit-ip-state", "1:10:0,14:60:0,5:300:0");
    hdrs.insert("x-rate-limit-account", "12:60:60,25:300:600");
    hdrs.insert("x-rate-limit-account-state", "12:60:0,24:300:0");

    // Account rule at 24/25 on 300s window -> MUST NOT cap at 12s!
    let (ra, pace_ms) = parse_rate_limit_header_pairs(
        Some("ip,account"),
        Some("45"),
        |k| hdrs.get(k).copied(),
    );
    assert_eq!(ra, Some(45));
    assert!(
        pace_ms >= 300_000,
        "24/25 on 300s window must yield full 300s cooldown (no 12s cap), got {pace_ms}ms"
    );

    // 40% headroom reservation at 60% usage (`9/15` on 60s window) -> paces >= 8s
    hdrs.insert("x-rate-limit-ip-state", "1:10:0,9:60:0,5:300:0");
    let (_, pace_60pct) =
        parse_rate_limit_header_pairs(Some("ip"), None, |k| hdrs.get(k).copied());
    assert!(
        pace_60pct >= 6_000,
        "60% usage on 60s window must reserve 40% headroom, got {pace_60pct}ms"
    );
}


#[test]
fn wave4a_is_top_tier_base_is_100pct_data_driven_from_base_items_db() {
    use poe2_craft_solver::{base_items_db, base_tier_ratio_for_meta, is_top_tier_base, is_top_tier_base_name};

    let db = base_items_db();

    // 1. Body Armour (Pure ES): Vile Robe (171) is top-tier (>= 0.92 * 171 = 157.32), Flowing Raiment (153) is NOT.
    assert!(is_top_tier_base_name("Vile Robe"));
    assert!(!is_top_tier_base_name("Flowing Raiment"));
    let meta_vile = ItemMeta { slot_id: SLOT_BODY, base_es: 171, ..ItemMeta::default() };
    let meta_raim = ItemMeta { slot_id: SLOT_BODY, base_es: 153, ..ItemMeta::default() };
    assert!(is_top_tier_base(&meta_vile));
    assert!(!is_top_tier_base(&meta_raim));

    // 2. Focus, Boots, Gloves, Helmet top-tier bases identified purely from base_items_1_0.json
    assert!(is_top_tier_base_name("Tasalian Focus"));
    assert!(is_top_tier_base_name("Sekhema Sandals"));
    assert!(is_top_tier_base_name("Sirenscale Gloves"));
    assert!(is_top_tier_base_name("Ancestral Tiara"));

    // 3. Class-relative percentiles rank mid/upper bases smoothly (no hardcoded thresholds!)
    let r_sacred = db.base_tier_ratio_by_name("Sacred Focus").expect("Sacred Focus");
    let r_leyline = db.base_tier_ratio_by_name("Leyline Focus").expect("Leyline Focus");
    assert!(r_sacred > 0.85 && r_sacred > r_leyline, "Sacred Focus ({r_sacred:.3}) > Leyline ({r_leyline:.3})");

    let r_lux = db.base_tier_ratio_by_name("Luxurious Slippers").expect("Luxurious Slippers");
    let r_bound = db.base_tier_ratio_by_name("Bound Sandals").expect("Bound Sandals");
    assert!(r_lux > 0.85 && r_lux > r_bound, "Luxurious Slippers ({r_lux:.3}) > Bound ({r_bound:.3})");

    let r_opul = db.base_tier_ratio_by_name("Opulent Gloves").expect("Opulent Gloves");
    let r_grim = db.base_tier_ratio_by_name("Grim Gloves").expect("Grim Gloves");
    assert!(r_opul > 0.85 && r_opul > r_grim, "Opulent Gloves ({r_opul:.3}) > Grim ({r_grim:.3})");

    // 4. Meta ratio matches name ratio identically for Focus / Boots / Gloves
    let meta_sek = ItemMeta { slot_id: SLOT_BOOTS, base_es: 83, ..ItemMeta::default() };
    assert!(is_top_tier_base(&meta_sek));
    assert!((base_tier_ratio_for_meta(&meta_sek).unwrap() - 1.0).abs() < 1e-9);
}


#[test]
fn wave4a_empirical_stratum_ratio_tracks_exact_market_ratios_and_signals_none_when_sparse() {
    let mk_scep = |id: &str, m: u8, sp: f64, price: f64| SurfaceListing {
        id: id.into(),
        name: format!("Sceptre {id}"),
        base_type: "Rattling Sceptre".into(),
        ilvl: 82,
        sockets: 0,
        ms: 0,
        has_horror: false,
        has_cbf: false,
        has_chill_imm: false,
        has_cb_imm: false,
        has_grenade: false,
        listed_es: sp,
        proj_es: sp,
        ele_res: 0.0,
        chaos_res: 0.0,
        int_attr: 0.0,
        rarity: 0.0,
        minion_skills: m,
        spell_skills: 0,
        melee_skills: 0,
        proj_skills: 0,
        cast_speed: 0.0,
        atk_speed: 0.0,
        es_recharge: 0.0,
        crit_score: 0.0,
        more_spell_dmg: 0.0,
        flat_atk_dmg: 0.0,
        spirit: sp,
        quality: 20,
        eff_res_score: 40.0,
        fractured: false,
        crafted: false,
        desecrated: false,
        corrupted: false,
        price_amount: price,
        price_currency: "divine".into(),
        price_div: price,
        price_label: format!("{price:.1}d"),
        indexed_utc: String::new(),
        key_stats: format!("+{m} Minion · {sp:.0} Spirit"),
        source_query: "test".into(),
        ..Default::default()
    };

    // Synthetic market where +4 Minion is EXACTLY 3.2x +3 Minion across overlapping Spirit [110..140]
    let val = LiveSurfaceValuator::from_listings(
        "Sceptre",
        vec![
            mk_scep("m4_1", 4, 110.0, 32.0),
            mk_scep("m4_2", 4, 125.0, 48.0),
            mk_scep("m4_3", 4, 140.0, 64.0),
            mk_scep("m3_1", 3, 110.0, 10.0),
            mk_scep("m3_2", 3, 125.0, 15.0),
            mk_scep("m3_3", 3, 140.0, 20.0),
        ],
    );
    let k4 = StratumKey {
        minion_skills: 4,
        base_tier: SCEPTRE_TIER_RATTLING,
        ..Default::default()
    };
    let k3 = StratumKey {
        minion_skills: 3,
        base_tier: SCEPTRE_TIER_RATTLING,
        ..Default::default()
    };
    let ratio_4_over_3 = val
        .empirical_stratum_ratio(k4, k3)
        .expect("populated overlapping strata must yield empirical ratio");
    assert!(
        (ratio_4_over_3 - 3.2).abs() < 0.05,
        "expected empirical +4/+3 ratio ~3.20, got {ratio_4_over_3:.3}"
    );
    let ratio_3_over_4 = val
        .empirical_stratum_ratio(k3, k4)
        .expect("reverse ratio must also exist");
    assert!(
        (ratio_3_over_4 - (1.0 / 3.2)).abs() < 0.02,
        "expected reverse ratio ~0.3125, got {ratio_3_over_4:.4}"
    );

    // Unpopulated +4 stratum (only +3 exists): empirical_stratum_ratio returns None AND
    // eval_state_checked returns None (delegating to GBDT instead of inventing static 2.5x!)
    let val_sparse = LiveSurfaceValuator::from_listings(
        "Sceptre",
        vec![
            mk_scep("m3_1", 3, 110.0, 10.0),
            mk_scep("m3_2", 3, 125.0, 15.0),
            mk_scep("m3_3", 3, 140.0, 20.0),
        ],
    );
    assert!(val_sparse.empirical_stratum_ratio(k4, k3).is_none());
    let st_m4 = CraftState::from_slice(&[pack_mod(0, FAM_MINION, 1, 78, 4, 0)]);
    let meta_scep = ItemMeta {
        slot_id: SLOT_SCEPTRE,
        ilvl: 82,
        sceptre_base_tier: SCEPTRE_TIER_RATTLING,
        ..ItemMeta::default()
    };
    assert!(
        val_sparse.eval_state_checked(&st_m4, &meta_scep).is_none(),
        "unpopulated +4 Minion stratum MUST return None (GBDT fallback), never static 2.5x!"
    );
}


#[test]
fn wave_b2_rate_limit_lockfile_min_pace_and_65s_max_wait() {
    let dir = wave_b2_temp_dir("rl");
    let rl_path = dir.join("trade2_rate_limit.json");
    let lock_path = rate_limit_lock_path(&rl_path);

    // 1. RAII lockfile creation and cleanup on drop
    {
        let guard = Trade2RateLimitLock::acquire(&rl_path);
        assert!(guard.is_acquired());
        assert!(lock_path.exists(), "trade2_rate_limit.lock must exist while held");
    }
    assert!(!lock_path.exists(), "trade2_rate_limit.lock must be removed on Drop");

    // 2. Stale lock recovery (> stale_after)
    fs::write(&lock_path, "pid=999999 ts_ms=1").unwrap();
    std::thread::sleep(Duration::from_millis(15));
    {
        let guard = Trade2RateLimitLock::acquire_with_stale(&rl_path, Duration::from_millis(5));
        assert!(guard.is_acquired(), "stale lockfile must be recovered automatically");
    }
    assert!(!lock_path.exists());

    // 3. `min_pace_ms` is ACTUALLY enforced between back-to-back calls (fixes `let _ = min_pace_ms;`)
    let t0 = Instant::now();
    let w1 = wait_for_rate_limit_with_max(&rl_path, 70, WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS)
        .expect("first call succeeds immediately");
    assert_eq!(w1, 0);
    let w2 = wait_for_rate_limit_with_max(&rl_path, 70, WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS)
        .expect("second call enforces min_pace_ms");
    assert!(w2 >= 30, "second call must wait for reserved min_pace_ms, got {w2}ms");
    assert!(
        t0.elapsed() >= Duration::from_millis(55),
        "elapsed time must honor min_pace_ms, got {:?}",
        t0.elapsed()
    );

    // 4. Configurable max wait: 30s interactive rejects 45s cooldown, while 65s warm allows <=65s & rejects 75s
    let now_ms = now_epoch_millis();
    save_trade2_rate_limit(
        &rl_path,
        &Trade2RateLimitState {
            next_allowed_epoch_ms: now_ms + 45_000,
            retry_after_epoch_ms: 0,
            ..Default::default()
        },
    );
    let interactive_err = wait_for_rate_limit(&rl_path, 1000)
        .expect_err("30s interactive wait must reject 45s window cooldown");
    assert!(interactive_err.to_string().contains("cooldown"));

    save_trade2_rate_limit(
        &rl_path,
        &Trade2RateLimitState {
            next_allowed_epoch_ms: now_ms + 75_000,
            retry_after_epoch_ms: 0,
            ..Default::default()
        },
    );
    let warm_err = wait_for_rate_limit_with_max(&rl_path, 1000, WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS)
        .expect_err("65s warm wait must reject 75s cooldown");
    assert!(warm_err.to_string().contains("cooldown"));
    assert_eq!(WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS, 65_000);
    assert_eq!(INTERACTIVE_RATE_LIMIT_MAX_WAIT_MS, 30_000);

    let _ = fs::remove_dir_all(&dir);
}


#[test]
fn wave_b2_resumable_warming_completeness_and_obsolete_tag_pruning() {
    let dir = wave_b2_temp_dir("resume");
    let surf_path = dir.join("live_surface_boots_int.json");
    let active = active_spec_tags("Boots (INT)").expect("Boots (INT) active spec tags");
    assert_eq!(active.len(), 7);
    let now_s = 1_800_000_000u64;

    // 1. Partially warmed 2/7 Boots surface + 1 obsolete tag + 1 zero-fetched tag
    let partial = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Boots (INT)".into(),
        slot_id: SLOT_BOOTS,
        fetched_at_utc: "2026-12-23T00:00:00Z".into(),
        fetched_at_epoch_s: now_s - 600,
        chaos_per_div: 25.0,
        ex_per_div: 250.0,
        queries: vec![
            SurfaceQueryMeta {
                tag: active[0].into(),
                total_matches: 100,
                fetched_count: 25,
                search_id: "s0".into(),
                fetched_at_epoch_s: now_s - 600,
            },
            SurfaceQueryMeta {
                tag: active[1].into(),
                total_matches: 80,
                fetched_count: 0, // 0-fetched MUST be retried!
                search_id: "s1".into(),
                fetched_at_epoch_s: now_s - 600,
            },
            SurfaceQueryMeta {
                tag: active[2].into(),
                total_matches: 50,
                fetched_count: 20,
                search_id: "s2".into(),
                fetched_at_epoch_s: now_s - 30_000, // > 6h stale MUST be refreshed!
            },
            SurfaceQueryMeta {
                tag: "legacy_obsolete_tag".into(),
                total_matches: 40,
                fetched_count: 15,
                search_id: "s_old".into(),
                fetched_at_epoch_s: now_s - 600,
            },
        ],
        listings: vec![
            SurfaceListing {
                id: "keep_0".into(),
                source_query: active[0].into(),
                proj_es: 220.0,
                ms: 35,
                price_div: 8.0,
                ..Default::default()
            },
            SurfaceListing {
                id: "drop_obsolete".into(),
                source_query: "legacy_obsolete_tag".into(),
                proj_es: 210.0,
                ms: 35,
                price_div: 7.0,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    save_live_surface_atomic(&surf_path, &partial).unwrap();

    // Partial 2/7 surface MUST NOT poison `load_fresh_live_surface`!
    assert!(
        load_fresh_live_surface(&surf_path, now_s, LIVE_SURFACE_TTL_SECS).is_none(),
        "partially warmed 2/7 surface must NOT pass load_fresh_live_surface"
    );
    let loaded_partial = load_live_surface(&surf_path).expect("load_live_surface still reads it");
    assert!(!loaded_partial.is_complete());
    assert_eq!(loaded_partial.missing_tags_count, 5);

    // Resumable selector skips ONLY fresh active tags with fetched_count > 0!
    let skip = select_resumable_tags(
        Some(&loaded_partial),
        &active,
        now_s,
        LIVE_SURFACE_STALE_WARN_SECS,
        false,
    );
    assert!(skip.contains(active[0]), "fresh fetched>0 active tag must be skipped");
    assert!(!skip.contains(active[1]), "0-fetched tag must NOT be skipped");
    assert!(!skip.contains(active[2]), "stale >6h tag must NOT be skipped");
    assert!(!skip.contains("legacy_obsolete_tag"), "obsolete tag must NOT be skipped");

    let skip_force = select_resumable_tags(
        Some(&loaded_partial),
        &active,
        now_s,
        LIVE_SURFACE_STALE_WARN_SECS,
        true,
    );
    assert!(skip_force.is_empty(), "--force must skip zero tags");

    // Merge + prune strips obsolete tags from both listings and queries
    let (merged_l, merged_q) = merge_and_prune_surface(
        &[],
        &[],
        Some(&loaded_partial),
        &HashSet::new(),
        &active,
    );
    assert!(merged_l.iter().all(|l| l.source_query != "legacy_obsolete_tag"));
    assert!(merged_q.iter().all(|q| q.tag != "legacy_obsolete_tag"));
    assert_eq!(merged_l.len(), 1);

    // Complete 7/7 surface passes `load_fresh_live_surface`
    let mut complete_surf = loaded_partial.clone();
    complete_surf.queries = active
        .iter()
        .map(|t| SurfaceQueryMeta {
            tag: (*t).into(),
            total_matches: 50,
            fetched_count: 15,
            search_id: "ok".into(),
            fetched_at_epoch_s: now_s - 600,
        })
        .collect();
    complete_surf.refresh_completeness();
    assert!(complete_surf.is_complete());
    assert_eq!(complete_surf.missing_tags_count, 0);
    save_live_surface_atomic(&surf_path, &complete_surf).unwrap();
    assert!(
        load_fresh_live_surface(&surf_path, now_s, LIVE_SURFACE_TTL_SECS).is_some(),
        "complete 7/7 fresh surface must load from load_fresh_live_surface"
    );

    let _ = fs::remove_dir_all(&dir);
}


#[test]
fn wave_b2_survivorship_fair_q_38_and_listing_age_decay_weighting() {
    // 1. Lowered survivorship-calibrated fair_q = 0.38 on Boots/Crossbow/2H Sword/Bow/Quarterstaff
    for slot in [
        SLOT_BOOTS,
        SLOT_CROSSBOW,
        SLOT_TWO_HAND_SWORD,
        SLOT_BOW,
        SLOT_QUARTERSTAFF,
    ] {
        assert!(
            (slot_fair_quantile(slot) - 0.38).abs() < 1e-9,
            "slot {slot} fair_q must be 0.38, got {}",
            slot_fair_quantile(slot)
        );
    }

    // 2. ISO-8601 timestamp parsing & exact age-decay buckets
    let ref_ts = parse_iso8601_utc_secs("2026-12-23T12:00:00Z").expect("parse RFC3339");
    let ts_6h = parse_iso8601_utc_secs("2026-12-23T06:00:00Z");
    let ts_48h = parse_iso8601_utc_secs("2026-12-21T12:00:00Z");
    let ts_5d = parse_iso8601_utc_secs("2026-12-18T12:00:00Z");
    assert_eq!(listing_age_weight(ts_6h, ref_ts), 1.0);
    assert_eq!(listing_age_weight(ts_48h, ref_ts), 0.75);
    assert_eq!(listing_age_weight(ts_5d, ref_ts), 0.50);
    assert_eq!(listing_age_weight(None, ref_ts), 0.85);

    // 3. Stale 5-day-old overpriced listings get downweighted relative to fresh <=24h listings
    let mk_boot = |id: &str, price: f64, indexed: &str| {
        let mut l = make_listing(id, 240.0, 35, true, 40.0, price);
        l.indexed_utc = indexed.into();
        l.indexed_utc_secs = parse_iso8601_utc_secs(indexed);
        l
    };
    let make_surf = |listings: Vec<SurfaceListing>| LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: "Test".into(),
        slot_key: "Boots (INT)".into(),
        slot_id: SLOT_BOOTS,
        fetched_at_utc: "2026-12-23T12:00:00Z".into(),
        fetched_at_epoch_s: ref_ts as u64,
        chaos_per_div: 25.0,
        ex_per_div: 250.0,
        listings,
        ..Default::default()
    };

    // Case A: 2 fresh cheap listings (10d, <=24h) + 3 stale overpriced listings (18d, 5 days old)
    let val_stale_high = LiveSurfaceValuator::from_surface(make_surf(vec![
        mk_boot("f1", 10.0, "2026-12-23T08:00:00Z"),
        mk_boot("f2", 10.5, "2026-12-23T09:00:00Z"),
        mk_boot("s1", 18.0, "2026-12-18T00:00:00Z"),
        mk_boot("s2", 18.5, "2026-12-18T00:00:00Z"),
        mk_boot("s3", 19.0, "2026-12-18T00:00:00Z"),
    ]));
    // Case B: identical prices, except the 18d listings are FRESH and 10d are stale
    let val_fresh_high = LiveSurfaceValuator::from_surface(make_surf(vec![
        mk_boot("f1", 10.0, "2026-12-18T00:00:00Z"),
        mk_boot("f2", 10.5, "2026-12-18T00:00:00Z"),
        mk_boot("s1", 18.0, "2026-12-23T08:00:00Z"),
        mk_boot("s2", 18.5, "2026-12-23T09:00:00Z"),
        mk_boot("s3", 19.0, "2026-12-23T10:00:00Z"),
    ]));

    let meta = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 78,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let st = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 75, 40, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 60, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
    ]);
    let (_, fair_stale_high) = val_stale_high.eval_state(&st, &meta);
    let (_, fair_fresh_high) = val_fresh_high.eval_state(&st, &meta);
    assert!(
        fair_stale_high < fair_fresh_high - 1.5,
        "stale 5-day-old 18d listings must be downweighted vs fresh 10d listings: stale_high={fair_stale_high:.2}d vs fresh_high={fair_fresh_high:.2}d"
    );
}


#[test]
fn wave_c_warm_fetch_pacing_50pct_headroom_and_interrupted_meta_guard() {
    // 1. Warm pacing constants stay safely above unauth Cloudflare/GGG fetch burst thresholds.
    const {
        assert!(WARM_SEARCH_MIN_PACE_MS >= 5_000);
        assert!(WARM_FETCH_MIN_PACE_MS >= 3_600);
    }

    // 2. 50% headroom pacing engages at 25/50 on GGG's 50:300:300 fetch window (>= 12s/fetch).
    let mut hdrs: HashMap<&str, &str> = HashMap::new();
    hdrs.insert("x-rate-limit-ip", "12:4:10,16:12:300,50:300:300,1000:21600:1800");
    hdrs.insert("x-rate-limit-ip-state", "1:4:0,2:12:0,25:300:0,120:21600:0");
    let (_, pace_50pct) =
        parse_rate_limit_header_pairs(Some("ip"), None, |k| hdrs.get(k).copied());
    assert!(
        pace_50pct >= 12_000,
        "25/50 (50%) on 50:300:300 fetch bucket must pace >= 12s, got {pace_50pct}ms"
    );

    // 3. Interrupted re-warm with 0 fetched listings must preserve prior populated query metadata.
    let prev = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Belt".into(),
        slot_id: SLOT_BELT,
        fetched_at_utc: "2026-12-23T10:00:00Z".into(),
        fetched_at_epoch_s: 1_700_000_000,
        chaos_per_div: 26.0,
        ex_per_div: 300.0,
        queries: vec![SurfaceQueryMeta {
            tag: "bl_sevira_ring".into(),
            total_matches: 100,
            fetched_count: 20,
            search_id: "old_id".into(),
            fetched_at_epoch_s: 1_700_000_000,
        }],
        listings: vec![SurfaceListing {
            id: "old_belt_1".into(),
            source_query: "bl_sevira_ring".into(),
            price_div: 2.0,
            ..Default::default()
        }],
        clean_base_floor_by_base: HashMap::new(),
        complete: false,
        missing_tags_count: 0,
    };
    let completed = HashSet::new();
    let (merged_l, merged_q) = merge_surface_with_previous(&[], &[], Some(&prev), &completed);
    assert_eq!(merged_l.len(), 1);
    assert_eq!(merged_q.len(), 1);
    assert_eq!(merged_q[0].fetched_count, 20);
}


#[test]
fn unified_search_sliding_windows_min_spacing_429_persistence_and_multi_rule_fallback() {
    use crate::live_comps::load_trade2_rate_limit;

    // 1. Backwards-compatible deserialization of legacy trade2_rate_limit.json (missing recent_search_epochs_ms)
    let legacy: Trade2RateLimitState = serde_json::from_str(
        r#"{"next_allowed_epoch_ms":1234,"retry_after_epoch_ms":5678,"recent_fetch_epochs_ms":[100]}"#,
    )
    .expect("legacy trade2_rate_limit.json must deserialize cleanly");
    assert_eq!(legacy.next_allowed_epoch_ms, 1234);
    assert_eq!(legacy.retry_after_epoch_ms, 5678);
    assert!(legacy.recent_search_epochs_ms.is_empty());
    assert_eq!(legacy.recent_fetch_epochs_ms, vec![100]);

    // 2. Pure search sliding-window planner enforces >= 4.5s spacing, <= 3/12s, <= 9/65s, <= 30/310s
    let base_now = 1_800_000_000_000u64;

    // 2a. Minimum 4.5s spacing after a single recent search
    let mut rl_space = Trade2RateLimitState {
        recent_search_epochs_ms: vec![base_now - 1_000],
        ..Default::default()
    };
    let (w_space, _) = plan_search_slot_at(&mut rl_space, base_now, SEARCH_MIN_PACE_MS);
    assert_eq!(
        w_space,
        SEARCH_MIN_PACE_MS - 1_000,
        "must enforce >= 4,500ms spacing between any two Trade2 searches"
    );

    // 2b. Short window: 3 searches within last 12s -> 4th must wait until oldest expires (>12s)
    let mut rl_short = Trade2RateLimitState {
        recent_search_epochs_ms: vec![base_now - 10_000, base_now - 6_000, base_now - 2_000],
        ..Default::default()
    };
    let (w_short, _) = plan_search_slot_at(&mut rl_short, base_now, 0);
    assert!(
        w_short >= 2_250,
        "4th search in 12s must wait for oldest (now-10s) to exit 12s window, got {w_short}ms"
    );

    // 2c. Medium window: 9 searches within last 65s -> 10th must wait for oldest to exit 65s window
    let mut rl_mid = Trade2RateLimitState {
        recent_search_epochs_ms: (0..SEARCH_MID_MAX_HITS)
            .map(|i| base_now - 60_000 + (i as u64) * 5_000)
            .collect(),
        ..Default::default()
    };
    let (w_mid, _) = plan_search_slot_at(&mut rl_mid, base_now, SEARCH_MIN_PACE_MS);
    assert!(
        w_mid >= 5_250,
        "10th search in 65s must wait for oldest (now-60s) to exit 65s window, got {w_mid}ms"
    );

    // 2d. Long window: 30 searches within last 310s -> 31st must wait for oldest to exit 310s window
    let mut rl_long = Trade2RateLimitState {
        recent_search_epochs_ms: (0..SEARCH_LONG_MAX_HITS)
            .map(|i| base_now - 290_000 + (i as u64) * 8_000)
            .collect(),
        ..Default::default()
    };
    let (w_long, _) = plan_search_slot_at(&mut rl_long, base_now, SEARCH_MIN_PACE_MS);
    assert!(
        w_long >= 20_250,
        "31st search in 310s must wait for oldest (now-290s) to exit 310s window, got {w_long}ms"
    );

    // 3. Multi-rule header parsing (`x-rate-limit-rules: ip,account`) AND fallback when omitted!
    let mut hdrs_both = HashMap::new();
    hdrs_both.insert("x-rate-limit-ip", "5:10:60,15:60:120");
    hdrs_both.insert("x-rate-limit-ip-state", "1:10:0,2:60:0");
    hdrs_both.insert("x-rate-limit-account", "10:60:120");
    hdrs_both.insert("x-rate-limit-account-state", "9:60:0");
    let (_, pace_explicit) =
        parse_rate_limit_header_pairs(Some("ip,account"), None, |k| hdrs_both.get(k).copied());
    assert!(
        pace_explicit >= 60_000,
        "explicit ip,account must honor saturated account 60s window, got {pace_explicit}ms"
    );
    let (_, pace_omitted) =
        parse_rate_limit_header_pairs(None, None, |k| hdrs_both.get(k).copied());
    assert!(
        pace_omitted >= 60_000,
        "missing x-rate-limit-rules must fall back to BOTH ip and account rules, got {pace_omitted}ms"
    );

    // 4. `record_response_headers` on 429 persists `retry_after_epoch_ms` with +5s safety margin
    //    and blocks subsequent search & fetch callers immediately without issuing HTTP!
    let dir = wave_b2_temp_dir("unified_429");
    let rl_path = dir.join("trade2_rate_limit.json");
    let mut hmap = ureq::http::HeaderMap::new();
    hmap.insert("retry-after", "600".parse().unwrap());
    hmap.insert("x-rate-limit-rules", "ip,account".parse().unwrap());
    hmap.insert("x-rate-limit-ip", "5:10:60,15:60:120,60:300:600".parse().unwrap());
    hmap.insert("x-rate-limit-ip-state", "5:10:600,15:60:600,60:300:600".parse().unwrap());

    let (ra, _) = record_response_headers(&rl_path, &hmap, true);
    assert_eq!(ra, Some(600));

    let rem = remaining_cooldown_secs(&rl_path);
    assert!(
        (603..=606).contains(&rem),
        "429 Retry-After: 600 must persist with +5s safety margin (~605s), got {rem}s"
    );
    assert_eq!(format_cooldown_duration(605), "10m 5s");
    assert_eq!(format_cooldown_duration(42), "42s");

    let t0 = Instant::now();
    let search_err = wait_for_search_rate_limit_with_max(&rl_path, 30_000)
        .expect_err("active 605s 429 cooldown must immediately reject search caller");
    assert!(
        search_err.to_string().contains("429 cooldown"),
        "unexpected search err: {search_err}"
    );
    let fetch_err = wait_for_fetch_rate_limit_with_max(&rl_path, FETCH_MIN_PACE_MS, 30_000)
        .expect_err("active 605s 429 cooldown must immediately reject fetch caller");
    assert!(
        fetch_err.to_string().contains("429 cooldown"),
        "unexpected fetch err: {fetch_err}"
    );
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "429 cooldown rejection must be immediate (zero sleep), took {:?}",
        t0.elapsed()
    );

    // Verify search call records its slot into `recent_search_epochs_ms` on an isolated clean dir
    let clean_path = dir.join("clean").join("clean_rl.json");
    let w = wait_for_search_rate_limit_with_max(&clean_path, 1_000)
        .expect("first clean search succeeds immediately");
    assert_eq!(w, 0);
    let st_after = load_trade2_rate_limit(&clean_path);
    assert_eq!(st_after.recent_search_epochs_ms.len(), 1);
    assert!(
        st_after.next_allowed_epoch_ms >= st_after.recent_search_epochs_ms[0] + SEARCH_MIN_PACE_MS,
        "first search must reserve >= 4,500ms next_allowed spacing for cross-process callers"
    );
    let second_err = wait_for_search_rate_limit_with_max(&clean_path, 1_000)
        .expect_err("immediate second search with max_wait=1s must fail because >= 4.5s spacing is reserved");
    assert!(
        second_err.to_string().contains("cooldown"),
        "unexpected second err: {second_err}"
    );

    let _ = fs::remove_dir_all(&dir);
}


#[test]
fn multi_hour_rate_limit_windows_cap_near_limit_pace_while_honoring_penalties() {
    // Regression: GGG's `trade-history` (15:10800:3600) and `trade-search` (600:21600:3600) carry
    // multi-hour windows (3h / 6h). When `used + 1 >= max_hits` WITHOUT an active penalty, capping
    // near-limit pace to <= 600s avoids falsely locking out for 3-6 hours, while explicit
    // `active_penalty_s` / `Retry-After` and short/mid 60s/300s windows are still honored in full.
    let mut hdrs_3h_near = HashMap::new();
    hdrs_3h_near.insert("x-rate-limit-account", "5:60:60,10:600:120,15:10800:3600");
    hdrs_3h_near.insert("x-rate-limit-account-state", "1:60:0,2:600:0,14:10800:0");
    let (_, pace_near) =
        parse_rate_limit_header_pairs(Some("account"), None, |k| hdrs_3h_near.get(k).copied());
    assert_eq!(
        pace_near, 600_000,
        "14/15 on 10800s window must cap near-limit pace at 600s (not 10800s = 3h), got {pace_near}ms"
    );

    let mut hdrs_3h_penalty = HashMap::new();
    hdrs_3h_penalty.insert("x-rate-limit-account", "15:10800:3600");
    hdrs_3h_penalty.insert("x-rate-limit-account-state", "16:10800:3600");
    let (ra_pen, pace_pen) = parse_rate_limit_header_pairs(
        Some("account"),
        Some("3600"),
        |k| hdrs_3h_penalty.get(k).copied(),
    );
    assert_eq!(ra_pen, Some(3600));
    assert_eq!(
        pace_pen, 3_600_000,
        "explicit active penalty (3600s) must still be honored in full, got {pace_pen}ms"
    );
}


#[test]
fn perf_regression_hot_loop_eval_zero_string_allocs_and_10k_ring_leaves_fast() {
    // 1. Structural static guard: NO `eval_*` hot-loop evaluator in `slot_eval.rs` may allocate
    //    heap Strings or per-leaf Vecs via `.to_ascii_lowercase()`, `.to_lowercase()`,
    //    `.minion_mod_count()`, `.has_minion_ring_mod()`, `.has_minion_belt_mod()`,
    //    `Vec::with_capacity(`, or `.to_vec(`!
    //    (Previously caused ~3.5M String allocs + per-leaf Vec allocs and multi-second Ring solves.)
    let mod_src = include_str!("../slot_eval/mod.rs");
    let eval_start = mod_src
        .find("fn eval_in_stratum(")
        .expect("locate eval_in_stratum in slot_eval/mod.rs");
    let eval_end = mod_src
        .find("impl LeafValuator for LiveSurfaceValuator")
        .expect("locate LeafValuator boundary in slot_eval/mod.rs");
    let hot_regions: [(&str, &str); 4] = [
        ("slot_eval/mod.rs::eval_in_stratum", &mod_src[eval_start..eval_end]),
        ("slot_eval/armour.rs", include_str!("../slot_eval/armour.rs")),
        ("slot_eval/jewellery.rs", include_str!("../slot_eval/jewellery.rs")),
        ("slot_eval/weapons.rs", include_str!("../slot_eval/weapons.rs")),
    ];
    for (region_name, hot_region) in hot_regions {
        for forbidden in [
            ".to_ascii_lowercase(",
            ".to_lowercase(",
            ".minion_mod_count(",
            ".has_minion_ring_mod(",
            ".has_minion_belt_mod(",
            "Vec::with_capacity(",
            ".to_vec(",
        ] {
            assert!(
                !hot_region.contains(forbidden),
                "PERF REGRESSION: `{region_name}` hot-loop eval_* region must NOT call `{forbidden}` — precompute per-listing metadata in `from_surface` or use stack TopK64!"
            );
        }
    }

    // 2. End-to-end release-mode latency budget: 10,000 Ring leaf evaluations over a 200-listing
    //    Minion Ring surface MUST stay strictly under 100ms (< 10 us/leaf, down from ~250us/leaf).
    let listings: Vec<SurfaceListing> = (0..200)
        .map(|i| SurfaceListing {
            id: format!("perf_rg_{i}"),
            name: format!("Perf Ring {i}"),
            base_type: if i % 5 == 0 {
                "Gold Ring".into()
            } else {
                "Ruby Ring".into()
            },
            ilvl: 80,
            minion_score: 120.0 + (i % 100) as f64,
            minion_crit_chance: 25.0 + (i % 20) as f64,
            minion_crit_damage: 18.0 + (i % 12) as f64,
            minion_dmg: if i % 3 == 0 { 22.0 + (i % 6) as f64 } else { 0.0 },
            minion_speed: if i % 4 == 0 { 7.0 + (i % 4) as f64 } else { 0.0 },
            minion_life: if i % 3 == 1 { 18.0 + (i % 8) as f64 } else { 0.0 },
            ele_res: 20.0 + (i % 40) as f64,
            rarity: (i % 20) as f64,
            proj_es: 130.0 + (i % 120) as f64,
            eff_res_score: 150.0 + (i % 120) as f64,
            price_div: 0.2 + (i % 30) as f64 * 0.5,
            source_query: "rg_minion_crit".into(),
            key_stats: "i80 · Minions have 35% increased Critical Hit Chance · Minions have 24% increased Critical Damage Bonus".into(),
            ..Default::default()
        })
        .collect();
    let val = LiveSurfaceValuator::from_listings("Ring", listings);
    let st = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_RARITY, 1, 47, 16, 0),
        pack_mod(1, FAM_CRIT_CHANCE, 1, 76, 7, 0),
        pack_mod(1, FAM_CRIT_MULTI, 1, 78, 5, 0),
        pack_mod(1, FAM_GOOD_RES, 4, 40, 28, 0),
    ]);
    let meta = ItemMeta {
        slot_id: SLOT_RING,
        ilvl: 80,
        ..ItemMeta::default()
    };

    let t0 = Instant::now();
    let mut acc = 0.0f64;
    for _ in 0..10_000 {
        if let Some((fast, fair)) = val.eval_state_checked(&st, &meta) {
            acc += fast + fair;
        }
    }
    let elapsed = t0.elapsed();
    assert!(acc > 0.0, "perf benchmark must produce finite non-zero valuations");
    #[cfg(not(debug_assertions))]
    assert!(
        elapsed < Duration::from_millis(100),
        "PERF REGRESSION: 10,000 Ring leaf evals over 200 comps took {:?} (budget < 100ms = 10us/leaf)",
        elapsed
    );
    #[cfg(debug_assertions)]
    assert!(
        elapsed < Duration::from_secs(5),
        "PERF REGRESSION (debug): 10,000 Ring leaf evals took {:?}",
        elapsed
    );
}


#[test]
fn perf_regression_multi_slot_10k_leaf_budgets_and_end_to_end_solves() {
    use poe2_craft_solver::state::{
        FAM_FLAT_ES, FAM_GOOD_INT, FAM_GOOD_RES_T1, FAM_GOOD_SPIRIT, FAM_HORROR, FAM_MINION,
        FAM_MS, FAM_PCT_ES, FAM_SPELL_LVL, FLG_CRAFTED, SCEPTRE_TIER_RATTLING, SLOT_AMULET,
        SLOT_BODY, SLOT_BOOTS, SLOT_FOCUS, SLOT_GLOVES, SLOT_HELMET, SLOT_SCEPTRE,
    };

    // 1. Multi-slot 10,000-leaf latency budgets across 8 major slots in release mode.
    let bench_slot = |label: &str,
                      val: &LiveSurfaceValuator,
                      st: &CraftState,
                      meta: &ItemMeta,
                      release_budget_ms: u64| {
        let t0 = Instant::now();
        let mut acc = 0.0f64;
        for _ in 0..10_000 {
            if let Some((f, m)) = val.eval_state_checked(st, meta) {
                acc += f + m;
            }
        }
        let elapsed = t0.elapsed();
        assert!(acc > 0.0, "{label} must return finite non-zero valuation");
        #[cfg(not(debug_assertions))]
        assert!(
            elapsed < Duration::from_millis(release_budget_ms),
            "PERF REGRESSION [{label}]: 10,000 leaf evals took {:?} (budget < {release_budget_ms}ms)",
            elapsed
        );
        #[cfg(debug_assertions)]
        let _ = (elapsed, release_budget_ms);
    };

    // Boots (INT)
    let val_boots = LiveSurfaceValuator::from_listings(
        "Boots (INT)",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("pb_{i}"),
                base_type: "Sekhema Sandals".into(),
                ilvl: 82,
                sockets: 2,
                ms: 35,
                has_horror: true,
                proj_es: 180.0 + (i % 100) as f64,
                eff_res_score: 40.0 + (i % 80) as f64,
                price_div: 4.0 + (i % 25) as f64 * 0.8,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Boots (INT)",
        &val_boots,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_MS, 1, 82, 35, 0),
            pack_mod(0, FAM_FLAT_ES, 1, 75, 45, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_BOOTS,
            base_es: 62,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        },
        60,
    );

    // Gloves (INT)
    let val_gloves = LiveSurfaceValuator::from_listings(
        "Gloves (INT)",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("pg_{i}"),
                base_type: "Sirenscale Gloves".into(),
                ilvl: 82,
                sockets: 2,
                has_horror: true,
                proj_es: 220.0 + (i % 120) as f64,
                eff_res_score: 40.0 + (i % 80) as f64,
                price_div: 5.0 + (i % 25) as f64 * 0.9,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Gloves (INT)",
        &val_gloves,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 75, 55, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_GLOVES,
            base_es: 54,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        },
        60,
    );

    // Body Armour (INT)
    let val_body = LiveSurfaceValuator::from_listings(
        "Body Armour (INT)",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("pbd_{i}"),
                base_type: "Vile Robe".into(),
                ilvl: 82,
                sockets: 3,
                quality: 26,
                proj_es: 780.0 + (i % 180) as f64,
                eff_res_score: 40.0 + (i % 80) as f64,
                price_div: 12.0 + (i % 30) as f64 * 1.2,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Body Armour (INT)",
        &val_body,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 75, 110, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 42, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_BODY,
            base_es: 221,
            ilvl: 82,
            sockets: 3,
            quality: 26,
            actual_quality: 26,
            ..ItemMeta::default()
        },
        60,
    );

    // Helmet (INT)
    let val_helm = LiveSurfaceValuator::from_listings(
        "Helmet (INT)",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("ph_{i}"),
                base_type: "Ancestral Tiara".into(),
                ilvl: 82,
                sockets: 2,
                minion_skills: 2,
                proj_es: 340.0 + (i % 140) as f64,
                eff_res_score: 35.0 + (i % 70) as f64,
                price_div: 4.0 + (i % 25) as f64 * 0.7,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Helmet (INT)",
        &val_helm,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 75, 70, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 95, 0),
            pack_mod(1, FAM_MINION, 1, 41, 2, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_HELMET,
            base_es: 109,
            ilvl: 82,
            sockets: 2,
            quality: 20,
            ..ItemMeta::default()
        },
        60,
    );

    // Amulet
    let val_amulet = LiveSurfaceValuator::from_listings(
        "Amulet",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("pa_{i}"),
                base_type: "Solar Amulet".into(),
                ilvl: 82,
                minion_skills: 3,
                spirit: 40.0 + (i % 25) as f64,
                proj_es: 40.0 + (i % 25) as f64,
                eff_res_score: 60.0 + (i % 80) as f64,
                price_div: 8.0 + (i % 25) as f64 * 1.1,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Amulet",
        &val_amulet,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 48, 0),
            pack_mod(1, FAM_MINION, 1, 75, 3, 0),
            pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 82,
            quality: 20,
            ..ItemMeta::default()
        },
        60,
    );

    // Focus
    let val_focus = LiveSurfaceValuator::from_listings(
        "Focus",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("pf_{i}"),
                base_type: "Tasalian Focus".into(),
                ilvl: 82,
                spell_skills: 2,
                proj_es: 280.0 + (i % 140) as f64,
                eff_res_score: 50.0 + (i % 80) as f64,
                price_div: 4.0 + (i % 20) as f64 * 0.8,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Focus",
        &val_focus,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 75, 70, 0),
            pack_mod(0, FAM_PCT_ES, 1, 75, 90, 0),
            pack_mod(1, FAM_SPELL_LVL, 1, 75, 2, 0),
            pack_mod(1, FAM_GOOD_INT, 1, 75, 30, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_FOCUS,
            base_es: 112,
            ilvl: 82,
            sockets: 1,
            quality: 20,
            ..ItemMeta::default()
        },
        60,
    );

    // Sceptre
    let val_sceptre = LiveSurfaceValuator::from_listings(
        "Sceptre",
        (0..120)
            .map(|i| SurfaceListing {
                id: format!("ps_{i}"),
                base_type: "Rattling Sceptre".into(),
                ilvl: 82,
                minion_skills: 4,
                spirit: 135.0 + (i % 50) as f64,
                proj_es: 135.0 + (i % 50) as f64,
                eff_res_score: 30.0 + (i % 60) as f64,
                price_div: 6.0 + (i % 20) as f64 * 1.0,
                ..Default::default()
            })
            .collect(),
    );
    bench_slot(
        "Sceptre",
        &val_sceptre,
        &CraftState::from_slice(&[
            pack_mod(0, FAM_MINION, 1, 78, 4, 0),
            pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 45, 0),
            pack_mod(1, FAM_GOOD_INT, 1, 75, 28, 0),
        ]),
        &ItemMeta {
            slot_id: SLOT_SCEPTRE,
            ilvl: 82,
            sockets: 1,
            quality: 20,
            sceptre_base_tier: SCEPTRE_TIER_RATTLING,
            ..ItemMeta::default()
        },
        60,
    );

    // 2. End-to-end depth-3 Expectimax solve latency budget on 2S ES Gloves & 2-open-affix Ring.
    let gloves_txt = concat!(
        "Item Class: Gloves\n",
        "Rarity: Rare\n",
        "Gloom Grip\n",
        "Sirenscale Gloves\n",
        "--------\n",
        "Quality: +20% (augmented)\n",
        "Energy Shield: 245 (augmented)\n",
        "Sockets: S S\n",
        "Item Level: 82\n",
        "--------\n",
        "{ Prefix Modifier \"Dazzling\" (Tier: 1) }\n",
        "+54(49-56) to maximum Energy Shield\n",
        "{ Prefix Modifier \"Unassailable\" (Tier: 1) }\n",
        "96(92-100)% increased Energy Shield\n",
        "{ Suffix Modifier \"of Tzteosh\" (Tier: 1) }\n",
        "+42(41-45)% to Fire Resistance\n",
    );
    let mut eng = poe2_craft_solver::CraftSolverEngine::load_optional(None, None);
    eng.set_prices(poe2_craft_solver::SolverPrices::test_fixture());
    let t_gloves = Instant::now();
    let rep_g = eng
        .solve_item_with_valuator(gloves_txt, 3, &val_gloves)
        .expect("solve 2S ES gloves");
    let gloves_elapsed = t_gloves.elapsed();
    assert!(!rep_g.ranked_lines.is_empty());
    #[cfg(not(debug_assertions))]
    assert!(
        gloves_elapsed < Duration::from_millis(500),
        "PERF REGRESSION: depth-3 2S ES Gloves solve took {:?} (budget < 500ms)",
        gloves_elapsed
    );
    #[cfg(debug_assertions)]
    let _ = gloves_elapsed;
}

#[test]
fn surface_slot_exhaustive_table_and_zero_skill_cap_clamping() {
    use super::super::slot_eval::spec::ALL_SURFACE_SLOTS;

    // 1. All 21 SurfaceSlot variants round-trip cleanly with valid, finite, positive specs.
    assert_eq!(ALL_SURFACE_SLOTS.len(), 21);
    let mut seen_keys = HashSet::new();
    for slot in ALL_SURFACE_SLOTS {
        let k = slot.canonical_key();
        assert!(seen_keys.insert(k), "duplicate canonical key {k}");
        assert_eq!(
            SurfaceSlot::from_key(k, slot.slot_id()),
            Some(slot),
            "SurfaceSlot::from_key must round-trip {k}"
        );
        let sp = slot.spec();
        assert!((0.30..=0.55).contains(&sp.fair_quantile), "{k} fair_quantile={}", sp.fair_quantile);
        assert!(sp.primary_bw > 0.0 && sp.secondary_bw > 0.0 && sp.res_w_scale > 0.0);
        let (min_s, max_s, def_s, min_d) = sp.es_slope_bounds;
        assert!(min_s > 0.0 && min_s <= def_s && def_s <= max_s && min_d > 0.0);
        let (_, half_min, _, wide_min) = sp.band_ratios;
        assert!(half_min > 0.0 && wide_min >= half_min);
    }

    // Quarterstaff & Bow must NOT fall through to Boots primary_bw (28.0)!
    assert!(SurfaceSlot::Quarterstaff.spec().primary_bw >= 50.0);
    assert!(SurfaceSlot::Bow.spec().primary_bw >= 50.0);
    assert_eq!(SurfaceSlot::GlovesStrInt.spec().primary_bw, 22.0);
    assert_eq!(SurfaceSlot::GlovesDexInt.spec().primary_bw, 22.0);

    // 2. Zero `skill_cap` clamping in `extract_state_stats` + Amulet Breach Q34+ `+3 -> +4`
    //    for Catalyst-tagged skills (Spell/Minion/Melee) and NO scaling for `+3 Projectile Skills`
    //    (verified ImplicitTags=[] in PoE2 1.0.1 Mods.datc64)!
    let meta_amu = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_amu_spell3_breach = CraftState::from_slice(&[
        pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, 0),
        pack_mod(0, FAM_CRAFTED_CHASE, 1, 72, 20, FLG_CRAFTED | FLG_FRAC),
    ]);
    let s_amu_spell = LiveSurfaceValuator::extract_state_stats(&st_amu_spell3_breach, &meta_amu);
    assert_eq!(
        s_amu_spell.spell_skills, 4,
        "Amulet Breach Q34+ must upgrade +3 Spell Skills to +4 (caster tag)"
    );
    let st_amu_proj3_breach = CraftState::from_slice(&[
        pack_mod(1, FAM_PROJ_LVL, 1, 75, 3, 0),
        pack_mod(0, FAM_CRAFTED_CHASE, 1, 72, 20, FLG_CRAFTED | FLG_FRAC),
    ]);
    let s_amu = LiveSurfaceValuator::extract_state_stats(&st_amu_proj3_breach, &meta_amu);
    assert_eq!(
        s_amu.proj_skills, 3,
        "Amulet Breach Q34+ must NOT upgrade +3 Projectile Skills to +4 (ImplicitTags=[] in 1.0.1 Mods.datc64)"
    );

    // 2b. Bloodbound Essence / Essence of the Sanguar ("inflicts Corrupted Blood") must NEVER
    //     spoof Corrupted Blood Immunity (`has_cb_imm`) in parse_trade2_surface_entry!
    let cb_hit_entry = serde_json::json!({
        "id": "bloodbound_bow_1",
        "listing": {"price": {"amount": 5, "currency": "divine"}},
        "item": {
            "name": "Blight String",
            "baseType": "Gemini Bow",
            "ilvl": 82,
            "corrupted": false,
            "sockets": [{}, {}],
            "extended": {"dps": 540.0, "pdps": 540.0, "subcategories": ["bow"]},
            "craftedMods": ["Critical Hits with this weapon inflicts Corrupted Blood onHit equal to 25% of Damage Dealt"]
        }
    });
    let parsed_bb = parse_trade2_surface_entry(&cb_hit_entry, 22.5, 250.0, "bw_pdps")
        .expect("parse Bloodbound Bow listing");
    assert!(
        !parsed_bb.has_cb_imm,
        "Bloodbound Essence must NEVER set has_cb_imm=true on weapon listings"
    );
    let cb_imm_entry = serde_json::json!({
        "id": "body_cb_imm_1",
        "listing": {"price": {"amount": 12, "currency": "divine"}},
        "item": {
            "name": "Dread Shroud",
            "baseType": "Vile Robe",
            "ilvl": 82,
            "corrupted": false,
            "sockets": [{}, {}],
            "extended": {"es": 850.0, "ar": 0.0, "ev": 0.0},
            "fracturedMods": ["Corrupted Blood cannot be inflicted on you"]
        }
    });
    let parsed_imm = parse_trade2_surface_entry(&cb_imm_entry, 22.5, 250.0, "b_es800")
        .expect("parse Body CB immunity listing");
    assert!(
        parsed_imm.has_cb_imm,
        "Corrupted Blood cannot be inflicted on you MUST set has_cb_imm=true"
    );

    // Even a +5 skill mod on a Focus/Helmet passes through unclamped (no legacy skill_cap = 2!)
    let meta_helm = ItemMeta {
        slot_id: SLOT_HELMET,
        ilvl: 82,
        base_es: 109,
        sockets: 2,
        ..ItemMeta::default()
    };
    let st_helm_eldra = CraftState::from_slice(&[
        pack_mod(1, FAM_MINION, 1, 41, 3, 0),
        pack_mod(1, FAM_ELDRA_S, 1, 65, 2, FLG_FRAC),
    ]);
    let s_helm = LiveSurfaceValuator::extract_state_stats(&st_helm_eldra, &meta_helm);
    assert_eq!(
        s_helm.minion_skills, 3,
        "extract_state_stats must NOT clamp skill levels via legacy skill_cap"
    );
    assert!(
        !s_helm.has_cbf,
        "FAM_ELDRA_S on Helmet must NEVER fall through to Boots has_cbf"
    );

    // 3. 3S Crossbow and 3S Bow are NOT clamped down to 2S!
    let xbow_3s = LiveSurfaceValuator::from_listings(
        "Crossbow",
        (0..6)
            .map(|i| SurfaceListing {
                id: format!("xb3_{i}"),
                base_type: "Gemini Crossbow".into(),
                ilvl: 82,
                sockets: 3,
                proj_skills: 5,
                proj_es: 620.0 + (i as f64) * 15.0,
                eff_res_score: 40.0,
                price_div: 25.0 + (i as f64) * 3.0,
                ..Default::default()
            })
            .collect(),
    );
    let summaries = xbow_3s.strata_summaries();
    assert!(
        summaries.iter().any(|s| s.label.starts_with("3S")),
        "3S Crossbow must preserve 3S stratum instead of clamping to 2S: {summaries:?}"
    );
}

#[test]
fn empirical_multi_feature_valuator_separates_orthogonal_axes_and_beats_1d_collapse() {
    // 1. Focus: Cast Speed + Spell Crit (14d) vs pure Ele Res (1.5d) at identical ES & similar eff_res!
    let mut focus_listings = Vec::new();
    for i in 0..8 {
        let es = 420.0 + (i as f64) * 6.0;
        focus_listings.push(SurfaceListing {
            id: format!("f_res_{i}"),
            base_type: "Tasalian Focus".into(),
            ilvl: 82,
            sockets: 1,
            spell_skills: 2,
            proj_es: es,
            ele_res: 88.0 + (i % 3) as f64 * 4.0,
            eff_res_score: 90.0,
            price_div: 1.4 + (i as f64) * 0.12,
            ..Default::default()
        });
        focus_listings.push(SurfaceListing {
            id: format!("f_cast_{i}"),
            base_type: "Tasalian Focus".into(),
            ilvl: 82,
            sockets: 1,
            spell_skills: 2,
            proj_es: es,
            cast_speed: 20.0 + (i % 3) as f64 * 2.0,
            spell_crit_chance: 65.0 + (i % 4) as f64 * 5.0,
            spell_crit_damage: 28.0 + (i % 3) as f64 * 3.0,
            crit_score: 93.0,
            eff_res_score: 95.0,
            price_div: 13.5 + (i as f64) * 0.9,
            ..Default::default()
        });
    }
    let val_focus = LiveSurfaceValuator::from_listings("Focus", focus_listings);
    let meta_f = ItemMeta {
        slot_id: SLOT_FOCUS,
        base_es: 112,
        ilvl: 82,
        sockets: 1,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_f_res = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 75, 65, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 90, 0),
        pack_mod(1, FAM_SPELL_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 45, 0),
        pack_mod(1, FAM_GOOD_RES, 1, 75, 44, 0),
    ]);
    let st_f_cast = CraftState::from_slice(&[
        pack_mod(0, FAM_FLAT_ES, 1, 75, 65, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 90, 0),
        pack_mod(1, FAM_SPELL_LVL, 1, 75, 2, 0),
        pack_mod(1, FAM_CAST_SPEED, 1, 75, 22, 0),
        pack_mod(1, FAM_CRIT_CHANCE, 1, 75, 70, 0),
        pack_mod(1, FAM_CRIT_MULTI, 1, 75, 30, 0),
    ]);
    let (_, vf_res) = val_focus.eval_state_checked(&st_f_res, &meta_f).unwrap();
    let (_, vf_cast) = val_focus.eval_state_checked(&st_f_cast, &meta_f).unwrap();
    assert!(
        vf_cast > vf_res * 3.0 && vf_res < 4.0 && vf_cast > 9.0,
        "Focus MF must separate Cast+Crit ({vf_cast:.2}d) from Ele Res ({vf_res:.2}d)"
    );

    // 2. Boots (Void Flux): Chaos Res (12d) vs Ele Res (5d) at identical proj_es AND identical eff_res (~42.5)!
    let mut boot_listings = Vec::new();
    for i in 0..8 {
        let es = 230.0 + (i as f64) * 5.0;
        boot_listings.push(SurfaceListing {
            id: format!("b_ele_{i}"),
            base_type: "Sekhema Sandals".into(),
            ilvl: 82,
            sockets: 2,
            ms: 35,
            has_horror: true,
            proj_es: es,
            ele_res: 43.0,
            chaos_res: 0.0,
            eff_res_score: 43.0,
            price_div: 4.8 + (i as f64) * 0.2,
            ..Default::default()
        });
        boot_listings.push(SurfaceListing {
            id: format!("b_chaos_{i}"),
            base_type: "Sekhema Sandals".into(),
            ilvl: 82,
            sockets: 2,
            ms: 35,
            has_horror: true,
            proj_es: es,
            ele_res: 0.0,
            chaos_res: 25.0,
            eff_res_score: 42.5,
            price_div: 11.5 + (i as f64) * 0.4,
            ..Default::default()
        });
    }
    let val_boots = LiveSurfaceValuator::from_listings("Boots (INT)", boot_listings);
    let meta_b = ItemMeta {
        slot_id: SLOT_BOOTS,
        base_es: 62,
        ilvl: 82,
        sockets: 2,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_b_ele = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 75, 45, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 90, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 43, 0),
    ]);
    let st_b_chaos = CraftState::from_slice(&[
        pack_mod(0, FAM_MS, 1, 82, 35, 0),
        pack_mod(0, FAM_FLAT_ES, 1, 75, 45, 0),
        pack_mod(0, FAM_PCT_ES, 1, 75, 90, 0),
        pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        pack_mod(1, FAM_GOOD_CHAOS_RES, 1, 75, 25, 0),
    ]);
    let (_, vb_ele) = val_boots.eval_state_checked(&st_b_ele, &meta_b).unwrap();
    let (_, vb_chaos) = val_boots.eval_state_checked(&st_b_chaos, &meta_b).unwrap();
    assert!(
        vb_chaos > vb_ele * 1.7,
        "Boots MF must separate Chaos Res ({vb_chaos:.2}d) from Ele Res ({vb_ele:.2}d) at identical eff_res!"
    );

    // 3. Amulet: High Rarity (18d) vs Ele Res (5d) at identical +3 Spell & Spirit=45 & similar eff_res!
    let mut amu_listings = Vec::new();
    for i in 0..8 {
        let sp = 42.0 + (i as f64) * 1.5;
        amu_listings.push(SurfaceListing {
            id: format!("a_res_{i}"),
            base_type: "Solar Amulet".into(),
            ilvl: 82,
            spell_skills: 3,
            spirit: sp,
            proj_es: sp,
            ele_res: 70.0,
            rarity: 0.0,
            eff_res_score: 70.0,
            price_div: 4.5 + (i as f64) * 0.2,
            ..Default::default()
        });
        amu_listings.push(SurfaceListing {
            id: format!("a_rar_{i}"),
            base_type: "Solar Amulet".into(),
            ilvl: 82,
            spell_skills: 3,
            spirit: sp,
            proj_es: sp,
            ele_res: 0.0,
            rarity: 36.0,
            eff_res_score: 72.0,
            price_div: 18.0 + (i as f64) * 0.6,
            ..Default::default()
        });
    }
    let val_amu = LiveSurfaceValuator::from_listings("Amulet", amu_listings);
    let meta_a = ItemMeta {
        slot_id: SLOT_AMULET,
        ilvl: 82,
        quality: 20,
        ..ItemMeta::default()
    };
    let st_a_res = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 45, 0),
        pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, 0),
        pack_mod(1, FAM_GOOD_RES_T1, 1, 75, 40, 0),
        pack_mod(1, FAM_GOOD_RES, 1, 75, 30, 0),
    ]);
    let st_a_rar = CraftState::from_slice(&[
        pack_mod(0, FAM_GOOD_SPIRIT, 1, 75, 45, 0),
        pack_mod(0, FAM_GOOD_RARITY, 1, 47, 19, 0),
        pack_mod(1, FAM_GOOD_RARITY, 1, 40, 17, 0),
        pack_mod(1, FAM_SPELL_LVL, 1, 75, 3, 0),
    ]);
    let (_, va_res) = val_amu.eval_state_checked(&st_a_res, &meta_a).unwrap();
    let (_, va_rar) = val_amu.eval_state_checked(&st_a_rar, &meta_a).unwrap();
    assert!(
        va_rar > va_res * 2.2,
        "Amulet MF must separate High Rarity ({va_rar:.2}d) from Ele Res ({va_res:.2}d) at identical eff_res!"
    );

    // 4. Wand: Extra Elemental Damage (20d) vs plain Spell Damage (3.5d) at identical +5 Spell & similar score!
    let mut wand_listings = Vec::new();
    for i in 0..8 {
        let sc = 110.0 + (i as f64) * 4.0;
        wand_listings.push(SurfaceListing {
            id: format!("w_plain_{i}"),
            base_type: "Siphoning Wand".into(),
            ilvl: 82,
            spell_skills: 5,
            proj_es: sc,
            spell_dmg_inc: 95.0,
            more_spell_dmg: 95.0,
            extra_ele_dmg: 0.0,
            eff_res_score: 70.0,
            price_div: 3.2 + (i as f64) * 0.25,
            ..Default::default()
        });
        wand_listings.push(SurfaceListing {
            id: format!("w_extra_{i}"),
            base_type: "Siphoning Wand".into(),
            ilvl: 82,
            spell_skills: 5,
            proj_es: sc,
            spell_dmg_inc: 80.0,
            more_spell_dmg: 105.0,
            extra_ele_dmg: 28.0,
            eff_res_score: 72.0,
            price_div: 19.5 + (i as f64) * 1.0,
            ..Default::default()
        });
    }
    let val_wand = LiveSurfaceValuator::from_listings("Wand", wand_listings);
    let meta_w = ItemMeta {
        slot_id: SLOT_WAND,
        ilvl: 82,
        ..ItemMeta::default()
    };
    let st_w_plain = CraftState::from_slice(&[
        pack_mod(0, FAM_SPELL_DMG, 1, 75, 95, 0),
        pack_mod(1, FAM_SPELL_LVL, 1, 81, 5, 0),
    ]);
    let st_w_extra = CraftState::from_slice(&[
        pack_mod(0, FAM_SPELL_DMG, 1, 75, 80, 0),
        pack_mod(0, FAM_SPELL_DMG, 1, 75, 28, 0),
        pack_mod(1, FAM_SPELL_LVL, 1, 81, 5, 0),
    ]);
    let (_, vw_plain) = val_wand.eval_state_checked(&st_w_plain, &meta_w).unwrap();
    let (_, vw_extra) = val_wand.eval_state_checked(&st_w_extra, &meta_w).unwrap();
    assert!(
        vw_extra > vw_plain * 2.5,
        "Wand MF must separate Gain-as-Extra Ele ({vw_extra:.2}d) from plain Spell Dmg ({vw_plain:.2}d)!"
    );

    // 5. LOOCV on the synthetic Boots surface achieves sharp accuracy (< 15% MdAPE, 100% within 2x)!
    let loocv = run_loocv_on_surface(val_boots.surface());
    assert_eq!(loocv.n_evaluated, 16);
    assert!(
        loocv.mdape_pct < 15.0 && loocv.within_2x_pct >= 95.0,
        "synthetic orthogonal Boots LOOCV must be tight: {loocv:?}"
    );
}

#[test]
#[ignore]
fn loocv_live_disk_surfaces_benchmark() {
    let local_app = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let dir = std::path::PathBuf::from(local_app)
        .join("poe2-ledger")
        .join("leagues")
        .join("conquerors_of_wraeclast");
    let mut files: Vec<std::path::PathBuf> = fs::read_dir(&dir)
        .expect("read live_surface directory")
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.starts_with("live_surface_") && n.ends_with(".json"))
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "expected live_surface_*.json in {dir:?}");

    println!();
    println!(
        "{:<22} | {:>5} | {:>6} | {:>7} | {:>6} | {:>6} | {:>9}",
        "slot", "n", "eval_n", "MdAPE%", "<=2x%", ">3x%", "med_ratio"
    );
    println!("{}", "-".repeat(78));

    let mut total_n = 0usize;
    let mut total_eval = 0usize;
    let mut weighted_mdape = 0.0f64;
    let mut weighted_w2x = 0.0f64;
    let mut weighted_gt3x = 0.0f64;
    let mut weighted_ratio = 0.0f64;

    for path in &files {
        let Some(surf) = load_live_surface(path) else {
            continue;
        };
        let stats = run_loocv_on_surface(&surf);
        println!(
            "{:<22} | {:>5} | {:>6} | {:>6.1}% | {:>5.1}% | {:>5.1}% | {:>9.3}",
            stats.slot_key,
            stats.total_listings,
            stats.n_evaluated,
            stats.mdape_pct,
            stats.within_2x_pct,
            stats.catastrophic_gt3x_pct,
            stats.median_ratio
        );
        total_n += stats.total_listings;
        total_eval += stats.n_evaluated;
        weighted_mdape += stats.mdape_pct * (stats.n_evaluated as f64);
        weighted_w2x += stats.within_2x_pct * (stats.n_evaluated as f64);
        weighted_gt3x += stats.catastrophic_gt3x_pct * (stats.n_evaluated as f64);
        weighted_ratio += stats.median_ratio * (stats.n_evaluated as f64);
    }
    println!("{}", "-".repeat(78));
    if total_eval > 0 {
        let denom = total_eval as f64;
        println!(
            "{:<22} | {:>5} | {:>6} | {:>6.1}% | {:>5.1}% | {:>5.1}% | {:>9.3}",
            "OVERALL (weighted)",
            total_n,
            total_eval,
            weighted_mdape / denom,
            weighted_w2x / denom,
            weighted_gt3x / denom,
            weighted_ratio / denom
        );
    }
}

