#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use chrono::{Duration as ChronoDuration, Utc};
use poe2_core::client_log::{AreaEvent, ClientLogTailer, LogEvent, parse_client_line};
use poe2_core::market::{Price, PriceBook, RateBucket};
use poe2_core::models::{GameView, PixelBox};
use poe2_core::occluder::BagSnapshot;
use poe2_core::rare::{build_rare_trade_query, parse_clipboard_item};
use poe2_core::rumours::{IslandChartPrint, RumourBook, RumourShapes, match_chart_prints};
use poe2_core::runes::{RemnantReader, RuneBook, RuneChain};
use poe2_core::stash::StashSlot;
use poe2_core::state::{
    HudTheme, MapRunTracker, NameDictionary, PlayerState, Settings, StashHistoryPoint,
    append_stash_history, league_state_dir, load_stash_history, migrate_legacy_state_if_matching,
    sanitize_league_dir,
};
use poe2_core::waystones::{TabletCatalog, WaystoneCatalog, WaystoneReading};
use poe2_cv::ImageBgr;
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

fn data_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("data")
}

#[test]
fn waystone_and_tablet_catalogs_and_queries() {
    let data = data_dir();
    let ws_cat = WaystoneCatalog::load(data.join("waystones/mods.json")).expect("waystone mods");
    let tab_cat = TabletCatalog::load(data.join("tablets/mods.json")).expect("tablet mods");
    assert_eq!(tab_cat.kinds.len(), 8);

    let ws_lines: Vec<String> = [
        "Waystone (Tier 15)",
        "Item Rarity: +85%",
        "Monster Pack Size: +32%",
        "Revives Available: 2",
        "Corrupted",
        "Can be used in a Map Device, allowing you to enter a Map.",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let r = ws_cat.parse_tooltip(&ws_lines);
    assert_eq!(r.tier, Some(15));
    assert_eq!(r.item_rarity, Some(85));
    assert_eq!(r.pack_size, Some(32));
    assert_eq!(r.revives, Some(2));
    assert!(r.corrupted);

    let q = WaystoneCatalog::build_trade_query(&r, 10, false);
    assert_eq!(q["query"]["status"]["option"], "securable");
    assert_eq!(q["query"]["filters"]["map_filters"]["filters"]["map_tier"]["min"], 15);
    assert_eq!(q["query"]["filters"]["map_filters"]["filters"]["map_iir"]["min"], 77);

    let tab_lines: Vec<String> = [
        "Overseer Precursor Tablet",
        "Uses Remaining: 7",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let tr = tab_cat.parse_tooltip(&tab_lines);
    assert_eq!(tr.kind.as_deref(), Some("Overseer Tablet"));
    assert_eq!(tr.uses_remaining, Some(7));
    let tq = TabletCatalog::build_trade_query(&tr, 10, false);
    assert_eq!(tq["query"]["status"]["option"], "securable");
}

#[test]
fn runes_remnants_rumours_and_i18n() {
    let data = data_dir();
    let rb = RuneBook::load(data.join("runes")).expect("load 33 runes");
    assert_eq!(rb.len(), 33);

    assert_eq!(
        RemnantReader::parse_reward_line("3x Exalted Orb"),
        Some((3, "Exalted Orb".to_string()))
    );
    assert_eq!(
        RemnantReader::parse_reward_line("Ox Divine Orb"),
        None
    );
    assert_eq!(
        RemnantReader::parse_reward_line("1O x Chaos Orb"),
        Some((10, "Chaos Orb".to_string()))
    );

    let mut chain = RuneChain::default();
    chain.record_choice("k1".into(), vec!["r1".into()], false);
    assert_eq!(chain.active_rune_ids(), vec!["r1"]);
    chain.complete_expedition();
    assert!(chain.active_expedition.is_empty());
    assert_eq!(chain.completed.len(), 1);

    let shapes = RumourShapes::load(data.join("rumours/en-lines.json")).expect("en-lines.json");
    let _ = shapes;

    let mut book = RumourBook::default();
    book.parse_csv("Rumour,Map,Mods,Rating\nSomething Fishy,Wrong Map,Lots of loot,S+ (top)\n");
    assert_eq!(book.entries[0].map, "Barren Atoll");
    assert_eq!(book.entries[0].tier, "S+");
    assert_eq!(book.expedition_tier(&["S+", "A"]).as_deref(), Some("A+"));

    let print = IslandChartPrint {
        dots: vec![(10, 20), (22, 24), (35, 30)],
        glows: vec![(-50, 80)],
    };
    let (score, ev) = match_chart_prints(&print, &print);
    assert!(score > 0.99);
    assert_eq!(ev, 4);

    let de = NameDictionary::load_de(data.join("names/de.json")).expect("de.json");
    assert_eq!(de.to_en(de.to_de("Divine Orb")), "Divine Orb");
}

#[test]
fn client_log_and_map_run_ledger_roundtrip() {
    let enter_map = parse_client_line(
        r#"2026/12/05 16:00:00 123 [INFO Client 1] Generating level 82 area "MapMire" with seed 987654321"#,
    )
    .expect("parse map line");
    let return_ho = parse_client_line(
        r#"2026/12/05 16:04:00 123 [INFO Client 1] Generating level 60 area "HideoutCanal" with seed 111"#,
    )
    .expect("parse hideout line");

    match &enter_map {
        LogEvent::Area(a) => {
            assert_eq!(a.area_name, "MapMire");
            assert_eq!(a.area_level, 82);
            assert!(!a.is_haven);
        }
        _ => panic!("expected area"),
    }

    let tmp = std::env::temp_dir().join("poe2_ledger_test_ledger");
    let _ = std::fs::remove_dir_all(&tmp);
    let runs_path = tmp.join("runs.jsonl");
    let state_path = tmp.join("state.json");

    let mut book = PriceBook::new("Forbidden Rites");
    book.ex_per_div = 200.0;
    book.by_name.insert(
        "Divine Orb".into(),
        Price {
            divine: 1.0,
            exalted: 200.0,
            chaos: 10.0,
            listings: None,
            category: "Currency".into(),
            ..Default::default()
        },
    );
    book.by_name.insert(
        "Exalted Orb".into(),
        Price {
            divine: 0.005,
            exalted: 1.0,
            chaos: 0.05,
            listings: None,
            category: "Currency".into(),
            ..Default::default()
        },
    );

    let mut tracker = MapRunTracker::new(&runs_path, "Forbidden Rites");
    let before = BagSnapshot {
        items: HashMap::from([("Exalted Orb".into(), 10)]),
        cells_occupied: 1,
    };
    let after = BagSnapshot {
        items: HashMap::from([("Exalted Orb".into(), 30), ("Divine Orb".into(), 2)]),
        cells_occupied: 2,
    };
    tracker.observe_hideout_bag(before);
    assert!(tracker.on_log_event(&enter_map, None, &book).is_none());
    let run = tracker
        .on_log_event(&return_ho, Some(&after), &book)
        .expect("finalized map run");
    assert_eq!(run.area, "MapMire");
    assert!((run.gross_div - 2.1).abs() < 1e-6);
    assert!((run.net_div - 2.1).abs() < 1e-6);
    assert!(runs_path.exists());

    let mut ps = PlayerState {
        league: "Forbidden Rites".into(),
        ..Default::default()
    };
    ps.update_inventory(&after, &book);
    ps.save_atomic(&state_path).expect("save state.json");
    let reloaded = PlayerState::load_or_default(&state_path);
    assert!((reloaded.inventory_total_div - 2.15).abs() < 1e-6);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn rare_clipboard_parser_and_trade_query() {
    let text = "Item Class: Rings\nRarity: Rare\nGale Loop\nGold Ring\n--------\nItem Level: 82\n--------\n15% increased Rarity of Items found (implicit)\n--------\n+112 to maximum Life\n+16% to all Elemental Resistances\n--------\nCorrupted\n";
    let item = parse_clipboard_item(text).expect("parse rare ring");
    assert_eq!(item.rarity, "Rare");
    assert_eq!(item.base_type, "Gold Ring");
    assert_eq!(item.item_level, Some(82));
    assert!(item.corrupted);
    assert_eq!(item.implicits.len(), 1);
    assert_eq!(item.explicits.len(), 2);

    let q = build_rare_trade_query(&item, 10, false);
    assert_eq!(q["query"]["status"]["option"], "securable");
    assert_eq!(q["query"]["type"], "Gold Ring");
}

fn make_price(divine: f64, category: &str) -> Price {
    Price {
        divine,
        exalted: divine * 200.0,
        chaos: divine * 10.0,
        listings: None,
        category: category.into(),
        ..Default::default()
    }
}

#[test]
fn player_state_reprice_updates_resorts_and_ignores_empty_book() {
    let mut book1 = PriceBook::new("TestLeague");
    book1.by_name.insert("Divine Orb".into(), make_price(1.0, "Currency"));
    book1.by_name.insert("Exalted Orb".into(), make_price(0.01, "Currency"));

    let slots = vec![
        StashSlot {
            index: 0,
            name: Some("Divine Orb".into()),
            bounds: PixelBox::default(),
            present: true,
            blue: 0.5,
            bright: 200,
            free: false,
            named_by: None,
            alternatives: None,
            covered: false,
            stack_count: Some(2),
        },
        StashSlot {
            index: 1,
            name: Some("Exalted Orb".into()),
            bounds: PixelBox::default(),
            present: true,
            blue: 0.5,
            bright: 200,
            free: false,
            named_by: None,
            alternatives: None,
            covered: false,
            stack_count: Some(50),
        },
    ];

    let mut ps = PlayerState {
        league: "TestLeague".into(),
        ..Default::default()
    };
    ps.update_stash_tab("Orbs", &slots, &book1);
    ps.update_inventory(
        &BagSnapshot {
            items: HashMap::from([("Exalted Orb".into(), 100)]),
            cells_occupied: 1,
        },
        &book1,
    );
    assert!((ps.stash_total_div - 2.5).abs() < 1e-6);
    assert!((ps.inventory_total_div - 1.0).abs() < 1e-6);
    assert_eq!(ps.stash["Orbs"].items[0].name, "Divine Orb");

    // Empty PriceBook must NEVER clobber existing prices
    let empty_book = PriceBook::new("TestLeague");
    assert!(!ps.reprice(&empty_book));
    assert!((ps.stash_total_div - 2.5).abs() < 1e-6);
    assert!((ps.inventory_total_div - 1.0).abs() < 1e-6);

    // Same prices -> no change
    assert!(!ps.reprice(&book1));

    // Updated prices: Exalted Orb jumps to 0.1d (50 * 0.1 = 5.0d > 2.0d Divine Orb)
    let mut book2 = PriceBook::new("TestLeague");
    book2.by_name.insert("Divine Orb".into(), make_price(1.0, "Currency"));
    book2.by_name.insert("Exalted Orb".into(), make_price(0.1, "Currency"));
    assert!(ps.reprice(&book2));
    assert!((ps.stash_total_div - 7.0).abs() < 1e-6);
    assert!((ps.inventory_total_div - 10.0).abs() < 1e-6);
    // Re-sorted descending by total_div
    assert_eq!(ps.stash["Orbs"].items[0].name, "Exalted Orb");
    assert_eq!(ps.stash["Orbs"].items[1].name, "Divine Orb");
}

#[test]
fn map_run_tracker_hideout_pause_same_seed_resume_bag_diff_and_reload() {
    let tmp = std::env::temp_dir().join(format!("poe2_ledger_test_tracker_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let runs_path = tmp.join("runs.jsonl");

    let mut book = PriceBook::new("Dawn");
    book.by_name.insert("Divine Orb".into(), make_price(1.0, "Currency"));
    book.by_name.insert("Exalted Orb".into(), make_price(0.01, "Currency"));

    let t0 = Utc::now() - ChronoDuration::seconds(300);
    let map_enter = LogEvent::Area(AreaEvent {
        timestamp: t0,
        area_level: 82,
        area_name: "MapMire".into(),
        display_name: None,
        seed: 777,
        is_haven: false,
        is_logbook: false,
    });
    let portal_out_1 = LogEvent::Area(AreaEvent {
        timestamp: t0 + ChronoDuration::seconds(60),
        area_level: 60,
        area_name: "HideoutCanal".into(),
        display_name: None,
        seed: 1,
        is_haven: true,
        is_logbook: false,
    });
    let portal_back_same = LogEvent::Area(AreaEvent {
        timestamp: t0 + ChronoDuration::seconds(90), // 30s in hideout
        area_level: 82,
        area_name: "MapMire".into(),
        display_name: None,
        seed: 777,
        is_haven: false,
        is_logbook: false,
    });
    let portal_out_final = LogEvent::Area(AreaEvent {
        timestamp: t0 + ChronoDuration::seconds(150), // total 150s, 30s hideout -> 120s active
        area_level: 60,
        area_name: "HideoutCanal".into(),
        display_name: None,
        seed: 2,
        is_haven: true,
        is_logbook: false,
    });

    let mut tracker = MapRunTracker::new(&runs_path, "Dawn");
    let before = BagSnapshot {
        items: HashMap::from([("Exalted Orb".into(), 10)]),
        cells_occupied: 1,
    };
    tracker.observe_hideout_bag(before);
    tracker.stage_waystone(
        WaystoneReading {
            tier: Some(15),
            ..Default::default()
        },
        0.2,
    );

    // Enter map
    assert!(tracker.on_log_event(&map_enter, None, &book).is_none());
    assert_eq!(tracker.active_map_identity(), Some(("MapMire", 777)));

    // Portal to hideout without bag scan yet -> pauses WITHOUT finalizing or wiping active_area
    assert!(tracker.on_log_event(&portal_out_1, None, &book).is_none());
    assert_eq!(tracker.active_map_identity(), Some(("MapMire", 777)));
    assert!(tracker.session_runs.is_empty());

    // Portal back into SAME (area, seed) -> resumes cleanly, accumulating 30s hideout pause
    assert!(tracker.on_log_event(&portal_back_same, None, &book).is_none());
    assert_eq!(tracker.active_map_identity(), Some(("MapMire", 777)));
    assert!(tracker.session_runs.is_empty());

    // Final exit to hideout without bag -> paused pending bag diff
    assert!(tracker.on_log_event(&portal_out_final, None, &book).is_none());
    assert!(tracker.session_runs.is_empty());

    // Player opens inventory in hideout -> real loot diff finalizes the run!
    let after = BagSnapshot {
        items: HashMap::from([("Exalted Orb".into(), 30), ("Divine Orb".into(), 1)]),
        cells_occupied: 2,
    };
    let rec = tracker
        .on_hideout_bag(&after, &book)
        .expect("on_hideout_bag should finalize paused run");
    assert_eq!(rec.area, "MapMire");
    assert_eq!(rec.seed, 777);
    assert!((rec.duration_s - 150.0).abs() < 1e-3);
    assert!((rec.active_s - 120.0).abs() < 1e-3);
    assert!((rec.gross_div - 1.2).abs() < 1e-6);
    assert!((rec.cost_div - 0.2).abs() < 1e-6);
    assert!((rec.net_div - 1.0).abs() < 1e-6);
    assert_eq!(rec.waystone.as_ref().and_then(|w| w.tier), Some(15));
    assert_eq!(tracker.active_map_identity(), None);

    // Append a malformed line and a different-league run to runs.jsonl, then reload tracker
    {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&runs_path)
            .unwrap();
        writeln!(f, "{{not valid json").unwrap();
        let mut other = rec.clone();
        other.league = "Standard".into();
        writeln!(f, "{}", serde_json::to_string(&other).unwrap()).unwrap();
    }
    let reloaded = MapRunTracker::new(&runs_path, "Dawn");
    assert_eq!(reloaded.session_runs.len(), 1);
    assert_eq!(reloaded.session_runs[0].area, "MapMire");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn client_log_tailer_handles_non_utf8_and_partial_lines() {
    let tmp = std::env::temp_dir().join(format!("poe2_ledger_test_log_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let log_path = tmp.join("Client.txt");
    std::fs::write(&log_path, b"2026/12/05 10:00:00 [INFO] startup\n").unwrap();

    let mut tailer = ClientLogTailer::new(&log_path);
    assert_eq!(tailer.path(), log_path.as_path());

    // Append invalid UTF-8 bytes + partial line (no trailing newline)
    {
        let mut f = std::fs::OpenOptions::new().append(true).open(&log_path).unwrap();
        f.write_all(b"2026/12/05 \xff\xfe bad utf8 line\n").unwrap();
        f.write_all(b"2026/12/05 [INFO] Generating level 81 area \"Map")
            .unwrap();
    }
    let evs1 = tailer.poll();
    assert!(evs1.is_empty(), "partial line must not emit prematurely");

    // Finish writing the partial line with newline
    {
        let mut f = std::fs::OpenOptions::new().append(true).open(&log_path).unwrap();
        f.write_all(b"Vault\" with seed 555123\n").unwrap();
    }
    let evs2 = tailer.poll();
    assert_eq!(evs2.len(), 1);
    match &evs2[0] {
        LogEvent::Area(a) => {
            assert_eq!(a.area_name, "MapVault");
            assert_eq!(a.area_level, 81);
            assert_eq!(a.seed, 555123);
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn rate_bucket_multi_window_enforces_long_window_without_pruning_early() {
    let mut bucket = RateBucket::with_rules(vec![
        (5, Duration::from_secs(10)),
        (15, Duration::from_secs(60)),
    ]);
    let t0 = Instant::now();
    // 3 bursts of 5 hits spaced 12s apart (t=0, t=12, t=24 -> 15 hits total)
    for burst in 0..3u64 {
        let ts = t0 + Duration::from_secs(burst * 12);
        for _ in 0..5 {
            bucket.record_hit_at(ts);
        }
    }
    // At t=36s, the 10s window has 0 hits, but the 60s window still has all 15 hits!
    // Must wait 24s until the t=0 hits age out of the 60s window.
    let wait = bucket.wait_needed_at(t0 + Duration::from_secs(36));
    assert_eq!(wait, Duration::from_secs(24));

    // At t=61s, the first 5 hits aged out -> only 10 hits remain in the 60s window -> 0 wait!
    let wait_after = bucket.wait_needed_at(t0 + Duration::from_secs(61));
    assert_eq!(wait_after, Duration::ZERO);

    // Retry-After block is respected
    bucket.block_until(t0 + Duration::from_secs(80));
    let blocked = bucket.wait_needed_at(t0 + Duration::from_secs(65));
    assert_eq!(blocked, Duration::from_secs(15));
}

#[test]
fn settings_forward_compat_and_league_isolation() {
    let minimal: Settings = serde_json::from_str("{}").expect("empty JSON -> default Settings");
    assert_eq!(minimal.price_refresh_minutes, 5);
    assert!(!minimal.start_minimized);
    assert!(minimal.auto_map_runs);
    assert!(minimal.enable_rare_check);
    assert_eq!(minimal.pob2_exe, None);
    assert_eq!(minimal.theme, HudTheme::default());

    let partial_theme: HudTheme =
        serde_json::from_str(r##"{"lowColor":"#112233"}"##).expect("partial theme");
    assert_eq!(partial_theme.low_color, "#112233");
    assert_eq!(partial_theme.high_color, HudTheme::default().high_color);

    assert_eq!(sanitize_league_dir("Fate of the Vaal"), "fate_of_the_vaal");
    assert_eq!(sanitize_league_dir("  ..//  "), "standard");
    assert_eq!(sanitize_league_dir("HC-Dawn_02"), "hc-dawn_02");

    // Legacy state migration & history 500-point cap
    let tmp = std::env::temp_dir().join(format!("poe2_ledger_test_mig_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let legacy = PlayerState {
        league: "Fate of the Vaal".into(),
        stash_total_div: 42.0,
        ..Default::default()
    };
    legacy.save_atomic(&tmp.join("state.json")).unwrap();
    let hist_path = tmp.join("history.jsonl");
    for i in 0..550 {
        append_stash_history(
            &hist_path,
            &StashHistoryPoint {
                timestamp: Utc::now(),
                total_div: i as f64,
            },
        )
        .unwrap();
    }

    migrate_legacy_state_if_matching(&tmp, "Standard");
    assert!(!league_state_dir(&tmp, "Standard").join("state.json").exists());

    migrate_legacy_state_if_matching(&tmp, "Fate of the Vaal");
    let migrated_dir = league_state_dir(&tmp, "Fate of the Vaal");
    let loaded = PlayerState::load_or_default(&migrated_dir.join("state.json"));
    assert!((loaded.stash_total_div - 42.0).abs() < 1e-6);
    let hist = load_stash_history(&migrated_dir.join("history.jsonl"));
    assert_eq!(hist.len(), 500);
    assert!((hist[0].total_div - 50.0).abs() < 1e-6);
    assert!((hist[499].total_div - 549.0).abs() < 1e-6);

    // Zero-copy GameView::normalize at native 1440p vs Owned at 1080p
    let img_1440 = ImageBgr::new(2560, 1440, [0, 0, 0]);
    let v1440 = GameView::new(2560, 1440);
    assert!(matches!(v1440.normalize(&img_1440), Cow::Borrowed(_)));
    let img_1080 = ImageBgr::new(1920, 1080, [0, 0, 0]);
    let v1080 = GameView::new(1920, 1080);
    assert!(matches!(v1080.normalize(&img_1080), Cow::Owned(_)));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn hud_theme_dynamic_tiers_resolve_sync_and_preserve_legacy_json() {
    use poe2_core::state::HudTier;

    // 1. Legacy JSON without `tiers` synthesizes 3 tiers preserving custom legacy fields
    let legacy: HudTheme = serde_json::from_str(
        r##"{"lowColor":"#112233","midThresholdDiv":2.0,"highThresholdDiv":10.0}"##,
    )
    .expect("legacy theme json");
    let eff = legacy.effective_tiers();
    assert_eq!(eff.len(), 3);
    assert_eq!(eff[0].color, "#112233");
    assert_eq!(eff[1].min_div, 2.0);
    assert_eq!(eff[2].min_div, 10.0);
    assert_eq!(legacy.resolve_tier(0.5).0, 0);
    assert_eq!(legacy.resolve_tier(2.0).0, 1);
    assert_eq!(legacy.resolve_tier(10.0).0, 2);

    // 2. Adding custom thresholds (5-tier Mirror preset) resolves every boundary accurately
    let mut five = HudTheme {
        tiers: vec![
            HudTier { label: "Low".into(), min_div: 0.0, color: "#8f96a3".into(), size: 9.5 },
            HudTier { label: "Mid".into(), min_div: 0.5, color: "#e6d28a".into(), size: 11.0 },
            HudTier { label: "High".into(), min_div: 2.0, color: "#63e6be".into(), size: 12.5 },
            HudTier { label: "Mega".into(), min_div: 10.0, color: "#5ec8ff".into(), size: 14.0 },
            HudTier { label: "Mirror".into(), min_div: 50.0, color: "#f472ff".into(), size: 16.0 },
        ],
        ..Default::default()
    };
    five.sync_legacy_fields();
    assert_eq!(five.low_color, "#8f96a3");
    assert_eq!(five.mid_threshold_div, 0.5);
    assert_eq!(five.high_threshold_div, 50.0);
    assert_eq!(five.high_color, "#f472ff");

    assert_eq!(five.resolve_tier(0.2).1.label, "Low");
    assert_eq!(five.resolve_tier(0.5).1.label, "Mid");
    assert_eq!(five.resolve_tier(1.99).1.label, "Mid");
    assert_eq!(five.resolve_tier(2.0).1.label, "High");
    assert_eq!(five.resolve_tier(10.0).1.label, "Mega");
    assert_eq!(five.resolve_tier(49.9).1.label, "Mega");
    assert_eq!(five.resolve_tier(50.0).1.label, "Mirror");
    assert_eq!(five.resolve_tier(1265.0).1.label, "Mirror");

    // JSON round-trip preserves all 5 dynamic tiers
    let raw = serde_json::to_string(&five).expect("serialize 5-tier");
    let reloaded: HudTheme = serde_json::from_str(&raw).expect("deserialize 5-tier");
    assert_eq!(reloaded.tiers.len(), 5);
    assert_eq!(reloaded.resolve_tier(60.0).1.color, "#f472ff");

    // 3. Deleting thresholds down to 1 single base tier works for all values
    let single = HudTheme {
        tiers: vec![HudTier {
            label: "Uniform".into(),
            min_div: 0.0,
            color: "#ffd45c".into(),
            size: 12.0,
        }],
        ..Default::default()
    };
    assert_eq!(single.effective_tiers().len(), 1);
    assert_eq!(single.resolve_tier(0.05).0, 0);
    assert_eq!(single.resolve_tier(500.0).0, 0);
    assert_eq!(single.resolve_tier(500.0).1.color, "#ffd45c");
}

#[test]
fn migrate_legacy_app_dir_copies_settings_leagues_cache_once_and_never_clobbers() {
    use poe2_core::state::migrate_legacy_app_dir;

    let root = std::env::temp_dir().join(format!("poe2_ledger_mig_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let legacy = root.join("poe2-hud");
    let target = root.join("poe2-ledger");

    // Non-existent legacy dir -> false
    assert!(!migrate_legacy_app_dir(&legacy, &target));

    // Seed legacy poe2-hud data (settings + nested league + cache)
    std::fs::create_dir_all(legacy.join("leagues").join("forbidden_rites")).unwrap();
    std::fs::create_dir_all(legacy.join("cache")).unwrap();
    std::fs::write(legacy.join("settings.json"), r#"{"league":"Forbidden Rites"}"#).unwrap();
    std::fs::write(
        legacy.join("leagues").join("forbidden_rites").join("state.json"),
        r#"{"stash_total_div":2010.0}"#,
    )
    .unwrap();
    std::fs::write(legacy.join("cache").join("ninja.json"), r#"{"ok":true}"#).unwrap();

    // First migration copies everything cleanly
    assert!(migrate_legacy_app_dir(&legacy, &target));
    assert_eq!(
        std::fs::read_to_string(target.join("settings.json")).unwrap(),
        r#"{"league":"Forbidden Rites"}"#
    );
    assert_eq!(
        std::fs::read_to_string(target.join("leagues").join("forbidden_rites").join("state.json"))
            .unwrap(),
        r#"{"stash_total_div":2010.0}"#
    );
    assert!(target.join("cache").join("ninja.json").is_file());

    // Subsequent run never overwrites newer target settings
    std::fs::write(target.join("settings.json"), r#"{"league":"Standard"}"#).unwrap();
    assert!(!migrate_legacy_app_dir(&legacy, &target));
    assert_eq!(
        std::fs::read_to_string(target.join("settings.json")).unwrap(),
        r#"{"league":"Standard"}"#
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn combat_zone_detection_covers_maps_and_arenas_while_recognizing_havens() {
    let check_haven = |area: &str| -> bool {
        let line = format!(
            r#"2026/12/06 00:57:38 12345 [DEBUG Client 1] Generating level 79 area "{area}" with seed 123456"#
        );
        match parse_client_line(&line) {
            Some(LogEvent::Area(a)) => a.is_haven,
            other => panic!("expected Area event for {area}, got {other:?}"),
        }
    };

    // Havens (stash accessible)
    assert!(check_haven("HideoutSummit"));
    assert!(check_haven("PlayerAtlasHideout"));
    assert!(check_haven("Kingsmarch"));
    assert!(check_haven("G1_town"));
    assert!(check_haven("G5_town"));
    assert!(check_haven("G6_town"));
    assert!(check_haven("G_Endgame_Town"));
    assert!(check_haven("Abyss_Hub"));
    assert!(check_haven("ZigguratRefuge"));
    assert!(check_haven("Clearfell_Encampment"));

    // Combat zones (no stash; low-CPU map mode active)
    assert!(!check_haven("MapSandspit"));
    assert!(!check_haven("MapVaalCity"));
    assert!(!check_haven("MapHideoutCanal_Claimable"));
    assert!(!check_haven("Conquerors_Caravan"));
    assert!(!check_haven("Conquerors_Caravan_Endgame"));
    assert!(!check_haven("Conquerors_Ziggurat"));
    assert!(!check_haven("Conquerors_Ziggurat_Endgame"));
    assert!(!check_haven("Conquerors_TownMapEzomyte"));
    assert!(!check_haven("Delirium_Act1Town"));
    assert!(!check_haven("ChayulaLeague"));
    assert!(!check_haven("ExpeditionLogBook_Lush"));
    assert!(!check_haven("G2_3"));
    assert!(!check_haven("G5_12"));
}

#[test]
fn market_exchange_types_include_poe2_1_0_forgemarks() {
    assert!(
        poe2_core::market::EXCHANGE_TYPES.contains(&"Forgemarks"),
        "PoE2 1.0 Forgemarks & Bloodmarks must be fetched from poe.ninja exchange API"
    );
}

#[test]
fn client_log_seeds_mid_map_zone_across_large_tail_on_startup() {
    use std::io::Write;
    let dir = std::env::temp_dir().join(format!("poe2_ledger_midmap_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let log_path = dir.join("Client.txt");
    {
        let mut f = std::fs::File::create(&log_path).unwrap();
        writeln!(
            f,
            "2026/12/06 02:47:42 12345 1 [INFO Client 1] Generating level 79 area \"MapExcavation\" with seed 998877"
        )
        .unwrap();
        // Append >350 KB of noisy chat/combat lines (exceeding the old 256 KB tail!)
        let noise = "2026/12/06 02:48:00 12346 1 [INFO Client 1] #Global: trading divines in hideout 1234567890\n";
        for _ in 0..4200 {
            f.write_all(noise.as_bytes()).unwrap();
        }
    }
    let tailer = ClientLogTailer::new(&log_path);
    let area = tailer
        .current_area
        .as_ref()
        .expect("must find MapExcavation beyond 350 KB of trailing log noise");
    assert_eq!(area.area_name, "MapExcavation");
    assert!(!area.is_haven);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_scan_key_defaults_to_tilde_and_migrates_legacy_json() {
    let def = Settings::default();
    assert_eq!(def.scan_key, "~");
    assert_eq!(def.bag_skip_left_cols, 0);

    // Legacy settings.json without scanKey/bagSkipLeftCols must deserialize cleanly with defaults
    let legacy_json = r#"{"league":"Dawn","toggleKey":"Alt+F","autoStash":true}"#;
    let parsed: Settings = serde_json::from_str(legacy_json).expect("legacy Settings parse");
    assert_eq!(parsed.scan_key, "~");
    assert!(parsed.enable_hideout_key);
    assert_eq!(parsed.bag_skip_left_cols, 0);
    assert_eq!(parsed.league.as_deref(), Some("Dawn"));
    assert!(parsed.auto_stash);

    let custom_json = r#"{"bagSkipLeftCols":1}"#;
    let parsed_custom: Settings = serde_json::from_str(custom_json).expect("bagSkipLeftCols parse");
    assert_eq!(parsed_custom.bag_skip_left_cols, 1);

    // Waystones & Wombgifts are explicitly ignored as bag loot distractors
    assert!(poe2_core::occluder::is_ignored_bag_item("Waystone (Tier 15)"));
    assert!(poe2_core::occluder::is_ignored_bag_item("Waystone (Tier 16)"));
    assert!(poe2_core::occluder::is_ignored_bag_item("Lavish Wombgift"));
    assert!(!poe2_core::occluder::is_ignored_bag_item("Divine Orb"));
    assert!(!poe2_core::occluder::is_ignored_bag_item("Greater Chaos Orb"));
}

#[test]
fn trade_whisper_parser_pairs_standard_bulk_duration_and_currency_conversion() {
    use poe2_core::market::{Price, PriceBook};
    use poe2_core::trades::{
        TradeWhisperMatcher, convert_price_to_div, is_trade_accepted_line,
        parse_trade_whisper_line,
    };
    use poe2_merchant::trades::{TradeSide, TradeSource};

    let mut book = PriceBook::new("Conquerors of Wraeclast");
    book.chaos_per_div = 25.0;
    book.ex_per_div = 120.0;
    book.by_name.insert(
        "Orb of Annulment".to_string(),
        Price {
            divine: 0.2,
            exalted: 24.0,
            chaos: 5.0,
            listings: Some(100),
            category: "Currency".to_string(),
            ..Default::default()
        },
    );

    // 1) Standard @From sell whisper with guild tag + stash position
    let w_sell = "2026/12/18 21:42:15 100001 cff945b9 [INFO Client 1234] @From <GUILD> ExileBuyer: Hi, I would like to buy your Woe Spur, Lattice Studded Vest listed for 1 chaos in Conquerors of Wraeclast (stash tab \"Sell\"; position: left 1, top 1)";
    let parsed_sell = parse_trade_whisper_line(w_sell).expect("parse @From sell whisper");
    assert_eq!(parsed_sell.side, TradeSide::Sell);
    assert_eq!(parsed_sell.player, "ExileBuyer");
    assert_eq!(parsed_sell.item_name, "Woe Spur, Lattice Studded Vest");
    assert_eq!(parsed_sell.item_qty, 1);
    assert!((parsed_sell.price_amount - 1.0).abs() < 1e-6);
    assert_eq!(parsed_sell.price_currency, "chaos");
    assert_eq!(parsed_sell.league.as_deref(), Some("Conquerors of Wraeclast"));

    // 2) Standard @To buy whisper
    let w_buy = "2026/12/18 21:43:00 100046 cff945b9 [INFO Client 1234] @To ExileSeller: Hi, I would like to buy your Enfolding Dawn, Pilgrim Vestments listed for 3 chaos in Conquerors of Wraeclast (stash tab \"B\"; position: left 3, top 2)";
    let parsed_buy = parse_trade_whisper_line(w_buy).expect("parse @To buy whisper");
    assert_eq!(parsed_buy.side, TradeSide::Buy);
    assert_eq!(parsed_buy.player, "ExileSeller");
    assert_eq!(parsed_buy.item_name, "Enfolding Dawn, Pilgrim Vestments");
    assert!((parsed_buy.price_amount - 3.0).abs() < 1e-6);

    // 3) Bulk exchange whisper
    let w_bulk = "2026/12/18 21:45:00 100166 cff945b9 [INFO Client 1234] @To BulkTrader: Hi, I'd like to buy your 10 Chaos Orb for my 48 exalted in Conquerors of Wraeclast";
    let parsed_bulk = parse_trade_whisper_line(w_bulk).expect("parse bulk whisper");
    assert_eq!(parsed_bulk.side, TradeSide::Buy);
    assert_eq!(parsed_bulk.player, "BulkTrader");
    assert_eq!(parsed_bulk.item_qty, 10);
    assert_eq!(parsed_bulk.item_name, "Chaos Orb");
    assert!((parsed_bulk.price_amount - 48.0).abs() < 1e-6);
    assert_eq!(parsed_bulk.price_currency, "exalted");

    // 4) Trade accepted detection rejects spoofed whispers
    let accept_ok = "2026/12/18 21:42:47 100033 cff945b9 [INFO Client 1234] : Trade accepted.";
    let accept_spoof = "2026/12/18 21:42:47 100033 cff945b9 [INFO Client 1234] @From Faker: Trade accepted.";
    assert!(is_trade_accepted_line(accept_ok));
    assert!(!is_trade_accepted_line(accept_spoof));

    // 5) Stateful pairing & duration calculation
    let mut matcher = TradeWhisperMatcher::new(Some("Conquerors of Wraeclast"));
    assert!(matcher.feed_line(w_sell, &book).is_none());
    let rec1 = matcher
        .feed_line(accept_ok, &book)
        .expect("pair sell whisper with accept");
    assert_eq!(rec1.side, TradeSide::Sell);
    assert_eq!(rec1.source, TradeSource::Whisper);
    assert_eq!(rec1.player, "ExileBuyer");
    assert_eq!(rec1.duration_secs, Some(32));
    assert_eq!(rec1.price_currency, "Chaos Orb");
    assert!((rec1.div_value - (1.0 / 25.0)).abs() < 1e-6);
    assert!((rec1.chaos_per_div_at_time - 25.0).abs() < 1e-6);
    assert!((rec1.ex_per_div_at_time - 120.0).abs() < 1e-6);

    // Bulk trade pair + exalted conversion (48 ex / 120 ex_per_div = 0.4 div)
    assert!(matcher.feed_line(w_bulk, &book).is_none());
    let accept_bulk = "2026/12/18 21:45:42 100208 cff945b9 [INFO Client 1234] : Trade accepted.";
    let rec_bulk = matcher
        .feed_line(accept_bulk, &book)
        .expect("pair bulk whisper");
    assert_eq!(rec_bulk.side, TradeSide::Buy);
    assert_eq!(rec_bulk.item_qty, 10);
    assert_eq!(rec_bulk.item_name, "Chaos Orb");
    assert_eq!(rec_bulk.duration_secs, Some(42));
    assert_eq!(rec_bulk.price_currency, "Exalted Orb");
    assert!((rec_bulk.div_value - 0.4).abs() < 1e-6);

    // Expired whisper (> 10 minutes) does not pair
    let w_old = "2026/12/18 22:00:00 101000 cff945b9 [INFO Client 1234] @From SlowBuyer: Hi, I would like to buy your Ring listed for 2 divine in Conquerors of Wraeclast";
    let accept_late = "2026/12/18 22:15:01 101901 cff945b9 [INFO Client 1234] : Trade accepted.";
    assert!(matcher.feed_line(w_old, &book).is_none());
    assert!(matcher.feed_line(accept_late, &book).is_none());

    // Wrong league whisper is ignored
    let w_std = "2026/12/18 22:20:00 102000 cff945b9 [INFO Client 1234] @From StdBuyer: Hi, I would like to buy your Ring listed for 2 divine in Standard";
    let accept_std = "2026/12/18 22:20:10 102010 cff945b9 [INFO Client 1234] : Trade accepted.";
    assert!(matcher.feed_line(w_std, &book).is_none());
    assert!(matcher.feed_line(accept_std, &book).is_none());

    // PriceBook currency lookup for Orb of Annulment
    let (curr, div_v, _, _) = convert_price_to_div(5.0, "annul", &book);
    assert_eq!(curr, "Orb of Annulment");
    assert!((div_v - 1.0).abs() < 1e-6);
}

#[test]
fn sync_trades_from_client_log_is_idempotent_and_imports_merchant_sales() {
    use poe2_core::market::PriceBook;
    use poe2_core::trades::sync_trades_from_client_log;
    use poe2_merchant::paths::merchant_sales_path;
    use poe2_merchant::trades::{TradeSide, TradeSource, read_trades};

    let dir = std::env::temp_dir().join(format!("poe2_ledger_trades_sync_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let league = "Conquerors of Wraeclast";
    let log_path = dir.join("Client.txt");
    let log_body = "\
2026/12/18 20:00:00 1000 1 [INFO Client 1] @From BuyerOne: Hi, I would like to buy your Storm Loop, Sapphire Ring listed for 2 divine in Conquerors of Wraeclast (stash tab \"S\"; position: left 1, top 1)
2026/12/18 20:00:25 1025 1 [INFO Client 1] : Trade accepted.
2026/12/18 20:05:00 1300 1 [INFO Client 1] @To SellerTwo: Hi, I would like to buy your Headhunter listed for 50 chaos in Conquerors of Wraeclast
2026/12/18 20:06:10 1370 1 [INFO Client 1] : Trade accepted.
";
    std::fs::write(&log_path, log_body).unwrap();

    // Optional Merchant / Ange sales JSONL
    let ms_path = merchant_sales_path(&dir, league);
    std::fs::create_dir_all(ms_path.parent().unwrap()).unwrap();
    std::fs::write(
        &ms_path,
        r#"{"ts_utc":"2026-12-18T19:00:00Z","item_name":"Sekhema Sandals","price_amount":4.5,"price_currency":"divine","player":"Ange"}"#,
    )
    .unwrap();

    let mut book = PriceBook::new(league);
    book.chaos_per_div = 25.0;
    book.ex_per_div = 100.0;

    let rep1 = sync_trades_from_client_log(&log_path, league, &dir, &book).expect("first sync");
    assert_eq!(rep1.matched_trades, 2);
    assert_eq!(rep1.merchant_imported, 1);
    assert_eq!(rep1.newly_appended, 3);
    assert_eq!(rep1.total_trades, 3);

    // Second sync is 100% idempotent
    let rep2 = sync_trades_from_client_log(&log_path, league, &dir, &book).expect("second sync");
    assert_eq!(rep2.newly_appended, 0);
    assert_eq!(rep2.total_trades, 3);

    let all = read_trades(&rep1.trades_path);
    assert_eq!(all.len(), 3);
    assert_eq!(
        all.iter().filter(|t| t.source == TradeSource::Whisper).count(),
        2
    );
    assert_eq!(
        all.iter().filter(|t| t.source == TradeSource::Merchant).count(),
        1
    );
    assert_eq!(all.iter().filter(|t| t.side == TradeSide::Sell).count(), 2);
    assert_eq!(all.iter().filter(|t| t.side == TradeSide::Buy).count(), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn trade2_live_comps_maps_every_poe2_1_0_slot_and_two_hand_sword_category() {
    use poe2_merchant::{
        LiveCompQueryInput, VALID_TRADE2_CATEGORIES, build_live_comp_search_query,
        slot_key_to_trade2_category,
    };

    let all_54_slots = [
        "Amulet",
        "Belt",
        "Body Armour (DEX)",
        "Body Armour (DEX/INT)",
        "Body Armour (INT)",
        "Body Armour (STR)",
        "Body Armour (STR/DEX)",
        "Body Armour (STR/DEX/INT)",
        "Body Armour (STR/INT)",
        "Boots (DEX)",
        "Boots (DEX/INT)",
        "Boots (INT)",
        "Boots (STR)",
        "Boots (STR/DEX)",
        "Boots (STR/INT)",
        "Bow",
        "Buckler",
        "Claw",
        "Crest Shield",
        "Crossbow",
        "Dagger",
        "Emerald Jewel",
        "Flail",
        "Focus",
        "Gloves (DEX)",
        "Gloves (DEX/INT)",
        "Gloves (INT)",
        "Gloves (STR)",
        "Gloves (STR/DEX)",
        "Gloves (STR/INT)",
        "Helmet (DEX)",
        "Helmet (DEX/INT)",
        "Helmet (INT)",
        "Helmet (STR)",
        "Helmet (STR/DEX)",
        "Helmet (STR/INT)",
        "One-Hand Axe",
        "One-Hand Mace",
        "One-Hand Sword",
        "Quarterstaff",
        "Quiver",
        "Ring",
        "Ruby Jewel",
        "Sapphire Jewel",
        "Sceptre",
        "Spear",
        "Staff",
        "Talisman",
        "Targe",
        "Tower Shield",
        "Two-Hand Axe",
        "Two-Hand Mace",
        "Two-Hand Sword",
        "Wand",
    ];
    for slot in all_54_slots {
        let cat = slot_key_to_trade2_category(slot)
            .unwrap_or_else(|| panic!("PoE2 1.0 slot '{slot}' must map to a Trade2 category"));
        assert!(
            VALID_TRADE2_CATEGORIES.contains(&cat),
            "PoE2 1.0 slot '{slot}' mapped to invalid Trade2 category '{cat}'"
        );
    }

    let sword_query = build_live_comp_search_query(&LiveCompQueryInput {
        league: "Conquerors of Wraeclast".into(),
        slot_key: "Two-Hand Sword".into(),
        base_type: "Holy Longsword".into(),
        ilvl: 81,
        corrupted: false,
        es: 0.0,
        ev: 0.0,
        ar: 0.0,
        total_dps: 428.0,
        mods: vec!["111% increased Physical Damage".into(), "+26 to Dexterity".into()],
        mod_factors: Vec::new(),
        ..Default::default()
    });
    assert_eq!(
        sword_query.query_body["query"]["filters"]["type_filters"]["filters"]["category"]["option"],
        "weapon.twosword"
    );
}

#[test]
fn map_overlay_ocr_parses_poe2_1_0_plantation_mods_and_rejects_noise() {
    use poe2_core::waystones::parse_map_overlay_lines;

    let lines: Vec<String> = [
        "Plantation",
        "Monster Level: 80",
        "Conquerors of Wraeclast League",
        "Free for All",
        "Washington, D.C. (US) Realm",
        "More than 50 monsters remain",
        "Area contains a Mirror of Delirium",
        "Breaches have 8% reduced Monster density",
        "Area contains 2 additional Breaches",
        "Area contains Breaches",
        "Monsters have 45% increased Accuracy Rating",
        "Area has 400% increased chance to contain Azmeri Spirits",
        "49% increased Rarity of Items found in this Area",
        "41% more Rarity of Items found in this Area",
        "6% increased Pack size",
        "8% more Pack size",
        "142% increased number of Rare Monsters",
        "34% increased Monster Rarity",
        "Rare Monsters have a 148% increased chance of Monster Modifiers",
        "25% more Magic and Rare Monsters",
        "Rare Monsters have 25% more chance of Monster Modifiers",
        "Monsters have 17% more Effectiveness",
        "88% more Waystones found in Area",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();

    let parsed = parse_map_overlay_lines(&lines).expect("must parse PoE2 1.0 map overlay");
    assert_eq!(parsed.map_name.as_deref(), Some("Plantation"));
    assert_eq!(parsed.area_level, Some(80));
    assert_eq!(parsed.rarity_inc_pct, Some(49));
    assert_eq!(parsed.rarity_more_pct, Some(41));
    assert_eq!(parsed.pack_size_inc_pct, Some(6));
    assert_eq!(parsed.pack_size_more_pct, Some(8));
    assert_eq!(parsed.rare_monsters_inc_pct, Some(142));
    assert_eq!(parsed.monster_rarity_inc_pct, Some(34));
    assert_eq!(parsed.rare_mods_inc_pct, Some(148));
    assert_eq!(parsed.magic_rare_more_pct, Some(25));
    assert_eq!(parsed.rare_mods_more_pct, Some(25));
    assert_eq!(parsed.effectiveness_more_pct, Some(17));
    assert_eq!(parsed.waystones_more_pct, Some(88));
    assert_eq!(
        parsed.mechanics,
        vec![
            "Delirium".to_string(),
            "Breach (3)".to_string(),
            "Azmeri Spirits (400%)".to_string()
        ]
    );
    assert!(parsed.hud_summary().contains("Plantation Lv80"));
    assert!(parsed.hud_summary().contains("+49% inc / +41% more"));

    // Non-overlay chatter & right-side quest tracker must return None
    let noise = vec!["Hello world".to_string(), "Press I for Inventory".to_string()];
    assert!(parse_map_overlay_lines(&noise).is_none());

    let quest_tracker: Vec<String> = [
        "MAP OBJECTIVES",
        "+ Map Completed",
        "MAP CONTENT.",
        "Abyssal Power",
        "Close the Southern Abyssal Wounds",
        "The Grand Expedition",
        "Explore the Islands in search of Gwennen",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert!(
        parse_map_overlay_lines(&quest_tracker).is_none(),
        "Quest tracker text must never falsely parse as a map overlay"
    );

    // Verify 1440p bag_cell_bounds matches real inventory grid interior (1694, 786) when panel=(1680, 94)
    let inv = poe2_core::occluder::InventoryWindow {
        mode: poe2_core::models::UiMode::KeyboardMouse,
        panel: poe2_core::models::PixelBox::new(1680, 94, 873, 679),
        score: 0.99,
    };
    let c00 = poe2_core::occluder::InventoryPanel::bag_cell_bounds(&inv, 0, 0);
    assert_eq!((c00.x, c00.y), (1694, 786));
    assert!((c00.width - 70).abs() <= 1 && (c00.height - 70).abs() <= 1);
}

#[test]
fn map_run_tracker_finalizes_without_pre_map_scan_and_auto_writes_farming_csv() {
    use chrono::Duration;
    use poe2_core::client_log::{AreaEvent, LogEvent};
    use poe2_core::market::{Price, PriceBook};
    use poe2_core::occluder::BagSnapshot;
    use poe2_core::state::{FARMING_CSV_HEADER, MapRunTracker};
    use poe2_core::waystones::parse_map_overlay_lines;
    use std::collections::HashMap;

    let dir = std::env::temp_dir().join(format!("poe2_ledger_map_csv_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let runs_path = dir.join("runs.jsonl");
    let extra_csv = dir.join("custom_farming.csv");

    let mut book = PriceBook::new("Conquerors of Wraeclast");
    book.by_name.insert(
        "Divine Orb".into(),
        Price {
            divine: 1.0,
            exalted: 300.0,
            chaos: 27.0,
            listings: Some(500),
            category: "Currency".into(),
            ..Default::default()
        },
    );
    book.by_name.insert(
        "Exalted Orb".into(),
        Price {
            divine: 1.0 / 300.0,
            exalted: 1.0,
            chaos: 0.09,
            listings: Some(500),
            category: "Currency".into(),
            ..Default::default()
        },
    );
    book.by_name.insert(
        "Greater Chaos Orb".into(),
        Price {
            divine: 0.1,
            exalted: 30.0,
            chaos: 2.7,
            listings: Some(200),
            category: "Currency".into(),
            ..Default::default()
        },
    );

    let mut tracker = MapRunTracker::new(&runs_path, "Conquerors of Wraeclast");
    tracker.set_csv_export_path(Some(extra_csv.clone()));

    let t0 = chrono::Utc::now();
    // 1. Enter Map #1 with NO prior hideout bag scan
    assert!(
        tracker
            .on_log_event(
                &LogEvent::Area(AreaEvent {
                    timestamp: t0,
                    area_name: "MapPlantation".into(),
                    display_name: None,
                    area_level: 80,
                    seed: 1001,
                    is_haven: false,
                    is_logbook: false,
                }),
                None,
                &book,
            )
            .is_none()
    );

    // 2. Press scan hotkey inside map -> capture overlay mods
    let overlay = parse_map_overlay_lines(&[
        "Plantation".into(),
        "Monster Level: 80".into(),
        "Area contains a Mirror of Delirium".into(),
        "49% increased Rarity of Items found in this Area".into(),
        "41% more Rarity of Items found in this Area".into(),
    ])
    .unwrap();
    tracker.capture_map_overlay(overlay);

    // 3. Portal back to hideout after 5 minutes
    assert!(
        tracker
            .on_log_event(
                &LogEvent::Area(AreaEvent {
                    timestamp: t0 + Duration::seconds(300),
                    area_name: "HideoutCanal".into(),
                    display_name: None,
                    area_level: 65,
                    seed: 1,
                    is_haven: true,
                    is_logbook: false,
                }),
                None,
                &book,
            )
            .is_none()
    );

    // 4. Press scan hotkey in hideout with loot in bag
    let mut bag1_items = HashMap::new();
    bag1_items.insert("Divine Orb".to_string(), 1);
    bag1_items.insert("Greater Chaos Orb".to_string(), 2);
    let bag1 = BagSnapshot {
        items: bag1_items,
        cells_occupied: 2,
    };
    let run1 = tracker
        .on_hideout_bag(&bag1, &book)
        .expect("Map 1 must finalize even with no pre-map bag scan");
    assert!((run1.gross_div - 1.2).abs() < 1e-6);
    assert_eq!(
        run1.map_overlay.as_ref().and_then(|o| o.map_name.as_deref()),
        Some("Plantation")
    );

    // 5. Accidental duplicate scan in hideout before stashing must NOT poison Map 2's baseline
    assert!(tracker.on_hideout_bag(&bag1, &book).is_none());

    // 6. Enter Map #2, finish, and scan Map #2's bag (only 1 Greater Chaos Orb)
    assert!(
        tracker
            .on_log_event(
                &LogEvent::Area(AreaEvent {
                    timestamp: t0 + Duration::seconds(360),
                    area_name: "MapSavannah".into(),
                    display_name: None,
                    area_level: 80,
                    seed: 2002,
                    is_haven: false,
                    is_logbook: false,
                }),
                None,
                &book,
            )
            .is_none()
    );
    assert!(
        tracker
            .on_log_event(
                &LogEvent::Area(AreaEvent {
                    timestamp: t0 + Duration::seconds(600),
                    area_name: "HideoutCanal".into(),
                    display_name: None,
                    area_level: 65,
                    seed: 1,
                    is_haven: true,
                    is_logbook: false,
                }),
                None,
                &book,
            )
            .is_none()
    );
    let mut bag2_items = HashMap::new();
    bag2_items.insert("Greater Chaos Orb".to_string(), 1);
    let bag2 = BagSnapshot {
        items: bag2_items,
        cells_occupied: 1,
    };
    let run2 = tracker
        .on_hideout_bag(&bag2, &book)
        .expect("Map 2 must finalize cleanly with empty baseline");
    assert!(
        (run2.gross_div - 0.1).abs() < 1e-6,
        "Map 2 must NOT subtract Map 1's finalized loot bag (got {})",
        run2.gross_div
    );
    assert!(run2.map_overlay.is_none(), "Map 1 overlay must not leak into Map 2");

    // 7. Verify both default and custom farming CSVs were created with header + 2 sequential rows
    for csv_p in [dir.join("farming_runs.csv"), extra_csv] {
        let body = std::fs::read_to_string(&csv_p).expect("farming CSV must exist");
        let lines: Vec<&str> = body.lines().collect();
        assert_eq!(lines.len(), 3, "expected header + 2 run rows in {:?}", csv_p);
        assert_eq!(lines[0], FARMING_CSV_HEADER);
        assert!(lines[1].starts_with("1,"));
        assert!(lines[1].contains("Plantation,80,,Delirium,49,41,"));
        assert!(lines[2].starts_with("2,"));
        assert!(lines[2].contains("Savannah,80,,"));
    }

    // 8. Verify mid-map startup seeding allows capturing overlay + finalizing after app restart
    let mut restarted = MapRunTracker::new(&runs_path, "Conquerors of Wraeclast");
    restarted.seed_active_area(AreaEvent {
        timestamp: t0 + Duration::seconds(700),
        area_name: "MapDesert".into(),
        display_name: None,
        area_level: 80,
        seed: 3003,
        is_haven: false,
        is_logbook: false,
    });
    assert_eq!(restarted.active_map_identity(), Some(("MapDesert", 3003)));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn detect_tier_roman_badge_distinguishes_base_greater_and_perfect_orbs() {
    use poe2_core::stash::detect_tier_roman_badge;
    use poe2_cv::ImageBgr;

    let make_slot = |bars: usize| -> ImageBgr {
        let w = 70usize;
        let h = 70usize;
        let mut img = ImageBgr::new(w, h, [0, 0, 0]);
        // Paint `bars` vertical crisp white strokes in the bottom-right Roman badge area
        let xs: &[usize] = match bars {
            2 => &[52, 58],
            3 => &[46, 52, 58],
            _ => &[],
        };
        for &bx in xs {
            for y in 49..63 {
                for dx in 0..2 {
                    let off = (y * w + (bx + dx)) * 3;
                    img.data[off] = 245;
                    img.data[off + 1] = 245;
                    img.data[off + 2] = 245;
                }
            }
        }
        img
    };

    assert_eq!(detect_tier_roman_badge(&make_slot(0)), 1);
    assert_eq!(detect_tier_roman_badge(&make_slot(2)), 2);
    assert_eq!(detect_tier_roman_badge(&make_slot(3)), 3);
}

#[test]
fn map_run_tracker_is_robust_to_double_clicks_stash_scans_and_multi_portal_runs() {
    use chrono::Duration;
    use poe2_core::client_log::{AreaEvent, LogEvent};
    use poe2_core::market::{Price, PriceBook};
    use poe2_core::occluder::BagSnapshot;
    use poe2_core::state::MapRunTracker;
    use poe2_core::waystones::parse_map_overlay_lines;
    use std::collections::HashMap;

    let dir = std::env::temp_dir().join(format!("poe2_ledger_robust_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let runs_path = dir.join("runs.jsonl");
    let csv_path = dir.join("farming_runs.csv");

    let mut book = PriceBook::new("Conquerors of Wraeclast");
    book.by_name.insert(
        "Divine Orb".into(),
        Price {
            divine: 1.0,
            exalted: 300.0,
            chaos: 27.0,
            listings: Some(500),
            category: "Currency".into(),
            ..Default::default()
        },
    );
    book.by_name.insert(
        "Chaos Orb".into(),
        Price {
            divine: 0.04,
            exalted: 12.0,
            chaos: 1.0,
            listings: Some(500),
            category: "Currency".into(),
            ..Default::default()
        },
    );
    book.by_name.insert(
        "Exalted Orb".into(),
        Price {
            divine: 1.0 / 300.0,
            exalted: 1.0,
            chaos: 0.09,
            listings: Some(500),
            category: "Currency".into(),
            ..Default::default()
        },
    );

    let mut tracker = MapRunTracker::new(&runs_path, "Conquerors of Wraeclast");
    let t0 = chrono::Utc::now();

    // Enter Map 1
    assert!(
        tracker
            .on_log_event(
                &LogEvent::Area(AreaEvent {
                    timestamp: t0,
                    area_name: "MapWaywardIsle".into(),
                    display_name: None,
                    area_level: 80,
                    seed: 5555,
                    is_haven: false,
                    is_logbook: false,
                }),
                None,
                &book,
            )
            .is_none()
    );

    // 1. In-map double-click: rich capture must NOT be overwritten by a weaker capture
    let rich = parse_map_overlay_lines(&[
        "Wayward Isle".into(),
        "Monster Level: 80".into(),
        "49% INCREASED RARITY OF ITEMS FOUND IN THIS AREA".into(),
        "65% MORE RARITY OF ITEMS FOUND IN THIS AREA".into(),
        "AREA CONTAINS 2 ADDITIONAL BREACHES".into(),
        "MAP 0B ECTIVES".into(),
        "+ Defeat Lord of the Pit".into(),
    ])
    .unwrap();
    assert!(!rich.mods_summary().contains("Defeat Lord"));
    assert!(tracker.capture_map_overlay(rich));
    let weak = parse_map_overlay_lines(&["Monster Level: 80".into()]).unwrap();
    assert!(!tracker.capture_map_overlay(weak));
    assert_eq!(
        tracker
            .active_map_overlay()
            .and_then(|o| o.rarity_more_pct),
        Some(65)
    );

    // 2. Portal 1 to hideout after 120s
    assert!(
        tracker
            .on_log_event(
                &LogEvent::Area(AreaEvent {
                    timestamp: t0 + Duration::seconds(120),
                    area_name: "HideoutSummit".into(),
                    display_name: None,
                    area_level: 65,
                    seed: 1,
                    is_haven: true,
                    is_logbook: false,
                }),
                None,
                &book,
            )
            .is_none()
    );

    // First hideout ~ press (1 Divine + 2 Chaos = 1.08 div)
    let bag_p1 = BagSnapshot {
        items: HashMap::from([("Divine Orb".into(), 1), ("Chaos Orb".into(), 2)]),
        cells_occupied: 2,
    };
    let r1 = tracker.on_hideout_bag(&bag_p1, &book).expect("first scan logs run");
    assert!((r1.gross_div - 1.08).abs() < 1e-6);

    // 3. Double-click ~ on exact same bag -> no-op
    assert!(tracker.on_hideout_bag(&bag_p1, &book).is_none());

    // 4. Re-scan after dismissing a tooltip that hid 3 more Chaos -> upserts in-place (1.20 div)
    let bag_p1_full = BagSnapshot {
        items: HashMap::from([("Divine Orb".into(), 1), ("Chaos Orb".into(), 5)]),
        cells_occupied: 2,
    };
    let r1_upd = tracker
        .on_hideout_bag(&bag_p1_full, &book)
        .expect("larger re-scan must upsert run in-place");
    assert_eq!(r1_upd.run_id, r1.run_id);
    assert!((r1_upd.gross_div - 1.20).abs() < 1e-6);

    // 5. Player dumps half bag & presses ~ on stash tabs -> ignored, never overwrites
    let bag_half = BagSnapshot {
        items: HashMap::from([("Chaos Orb".into(), 2)]),
        cells_occupied: 1,
    };
    let bag_empty = BagSnapshot {
        items: HashMap::new(),
        cells_occupied: 0,
    };
    assert!(tracker.on_hideout_bag(&bag_half, &book).is_none());
    assert!(tracker.on_hideout_bag(&bag_empty, &book).is_none());

    // 6. Multi-portal: player re-enters SAME map seed after 30s hideout break, loots 10 more Chaos
    assert!(
        tracker
            .on_log_event(
                &LogEvent::Area(AreaEvent {
                    timestamp: t0 + Duration::seconds(150),
                    area_name: "MapWaywardIsle".into(),
                    display_name: None,
                    area_level: 80,
                    seed: 5555,
                    is_haven: false,
                    is_logbook: false,
                }),
                None,
                &book,
            )
            .is_none()
    );
    assert!(
        tracker
            .on_log_event(
                &LogEvent::Area(AreaEvent {
                    timestamp: t0 + Duration::seconds(270),
                    area_name: "HideoutSummit".into(),
                    display_name: None,
                    area_level: 65,
                    seed: 1,
                    is_haven: true,
                    is_logbook: false,
                }),
                None,
                &book,
            )
            .is_none()
    );
    let bag_p2 = BagSnapshot {
        items: HashMap::from([("Chaos Orb".into(), 10)]),
        cells_occupied: 1,
    };
    let r1_merged = tracker
        .on_hideout_bag(&bag_p2, &book)
        .expect("portal 2 must merge & upsert");
    assert_eq!(r1_merged.run_id, r1.run_id);
    // Combined: 1 Divine (1.0) + 15 Chaos (0.60) = 1.60 div; active time = 270 - 30 = 240s
    assert!((r1_merged.gross_div - 1.60).abs() < 1e-6);
    assert!((r1_merged.active_s - 240.0).abs() < 1e-3);
    assert_eq!(
        r1_merged
            .map_overlay
            .as_ref()
            .and_then(|o| o.rarity_more_pct),
        Some(65),
        "map overlay must survive multi-portal merge"
    );

    // Double-click after portal 2 -> no-op
    assert!(tracker.on_hideout_bag(&bag_p2, &book).is_none());

    // Verify EXACTLY ONE row in session_runs, runs.jsonl, and farming_runs.csv!
    assert_eq!(tracker.session_runs.len(), 1);
    let jsonl_count = std::fs::read_to_string(&runs_path)
        .unwrap()
        .lines()
        .count();
    assert_eq!(jsonl_count, 1, "runs.jsonl must have exactly 1 upserted row");
    let csv_lines: Vec<String> = std::fs::read_to_string(&csv_path)
        .unwrap()
        .lines()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(csv_lines.len(), 2, "farming_runs.csv must have header + exactly 1 upserted row");
    assert!(csv_lines[1].starts_with("1,"));
    assert!(csv_lines[1].contains("1.600"));

    // 7. Entering a NEW map cleanly logs as Row 2 with zero bleed-over from Map 1
    assert!(
        tracker
            .on_log_event(
                &LogEvent::Area(AreaEvent {
                    timestamp: t0 + Duration::seconds(300),
                    area_name: "MapSinkhole".into(),
                    display_name: None,
                    area_level: 80,
                    seed: 6666,
                    is_haven: false,
                    is_logbook: false,
                }),
                None,
                &book,
            )
            .is_none()
    );
    assert!(
        tracker
            .on_log_event(
                &LogEvent::Area(AreaEvent {
                    timestamp: t0 + Duration::seconds(420),
                    area_name: "HideoutSummit".into(),
                    display_name: None,
                    area_level: 65,
                    seed: 1,
                    is_haven: true,
                    is_logbook: false,
                }),
                None,
                &book,
            )
            .is_none()
    );
    let bag_m2 = BagSnapshot {
        items: HashMap::from([("Chaos Orb".into(), 3)]),
        cells_occupied: 1,
    };
    let r2 = tracker.on_hideout_bag(&bag_m2, &book).expect("Map 2 logs cleanly");
    assert!((r2.gross_div - 0.12).abs() < 1e-6);
    assert_eq!(tracker.session_runs.len(), 2);
    let csv_lines_2: Vec<String> = std::fs::read_to_string(&csv_path)
        .unwrap()
        .lines()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(csv_lines_2.len(), 3);
    assert!(csv_lines_2[2].starts_with("2,"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn biome_catalog_loads_poe2_1_0_maps_and_applies_bridges_and_mastered_domain() {
    use poe2_core::waystones::{AtlasBiomeBridges, BiomeCatalog, MapOverlayReading};

    let biomes_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("data")
        .join("waystones")
        .join("biomes.json");
    let cat = BiomeCatalog::load(&biomes_path).expect("load data/waystones/biomes.json");
    assert!(cat.len() >= 180, "expected >= 180 mapped PoE2 1.0 maps, got {}", cat.len());

    let none = AtlasBiomeBridges::default();
    assert_eq!(
        cat.resolve("MapWaywardIsle", Some("Wayward Isle"), None, &none),
        vec!["Water".to_string(), "Ocean".to_string()]
    );
    assert_eq!(
        cat.resolve("MapPlantation", Some("Plantation"), None, &none),
        vec![
            "Island".to_string(),
            "Grass".to_string(),
            "Breach Stronghold".to_string()
        ]
    );
    assert_eq!(
        cat.resolve("MapUniqueMerchant05", Some("Guidance on the Peaks"), None, &none),
        vec!["Mountain".to_string()]
    );
    assert_eq!(
        cat.resolve("MapGreenhouse", None, None, &none),
        vec!["Forest".to_string(), "Swamp".to_string()]
    );

    // Cultivate the Sea adds chosen biome to Ocean & Island maps
    let bridges = AtlasBiomeBridges {
        cultivate_the_sea: Some("Swamp".into()),
        ..Default::default()
    };
    let with_sea = cat.resolve("MapWaywardIsle", None, None, &bridges);
    assert!(with_sea.contains(&"Swamp".to_string()));

    // Mastered Domain tablet line adds Water
    let ov = MapOverlayReading {
        raw_lines: vec!["Map also counts as a Water Map".into()],
        ..Default::default()
    };
    let with_tablet = cat.resolve("MapUniqueMerchant05", None, Some(&ov), &none);
    assert_eq!(
        with_tablet,
        vec!["Mountain".to_string(), "Water".to_string()]
    );
}

#[test]
fn trade_client_instances_share_cross_process_rate_limit_and_429_cooldown() {
    use poe2_core::market::TradeClient;
    use poe2_core::state::league_state_dir;
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!(
        "poe2_trade_client_shared_rl_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).expect("create temp dir");

    let league = "Conquerors of Wraeclast";
    let expected_rl = poe2_merchant::trade2_rate_limit_path(&league_state_dir(&tmp, league));

    // Two independent TradeClient instances (simulating reprice.rs and craft_stash.rs)
    let client_reprice = TradeClient::with_state_dir(&tmp);
    let client_craft_stash = TradeClient::with_state_dir(&tmp);
    assert_eq!(client_reprice.rate_limit_path_for_league(league), expected_rl);
    assert_eq!(
        client_craft_stash.rate_limit_path_for_league(league),
        expected_rl
    );

    // Simulate a 429 Retry-After: 600 persisted from ANY worker/process
    let mut hmap = ureq::http::HeaderMap::new();
    hmap.insert("retry-after", "600".parse().unwrap());
    hmap.insert("x-rate-limit-rules", "ip,account".parse().unwrap());
    hmap.insert("x-rate-limit-ip", "5:10:60,15:60:120,60:300:600".parse().unwrap());
    hmap.insert(
        "x-rate-limit-ip-state",
        "5:10:600,15:60:600,60:300:600".parse().unwrap(),
    );
    let (ra, _) = poe2_merchant::record_response_headers(&expected_rl, &hmap, true);
    assert_eq!(ra, Some(600));

    // Both independent TradeClient instances immediately observe >= 603s cooldown
    assert!(
        client_reprice.remaining_cooldown_secs(league) >= 603,
        "reprice client must observe shared 429 cooldown with +5s margin"
    );
    assert!(
        client_craft_stash.remaining_cooldown_secs(league) >= 603,
        "craft_stash client must observe shared 429 cooldown with +5s margin"
    );

    // Every Trade2 entrypoint fails fast immediately WITHOUT issuing HTTP requests!
    let t0 = Instant::now();
    let buyout_err = client_craft_stash
        .fetch_account_buyout_stash(league, "TestExile#1234", "wisdom", &[997, 998, 999])
        .expect_err("Wisdom buyout scan must abort immediately during shared 429 cooldown");
    assert!(
        buyout_err.to_string().contains("429 cooldown"),
        "unexpected buyout err: {buyout_err}"
    );

    let merchant_err = client_reprice
        .fetch_account_merchant_stash(league, "TestExile#1234", Some("wisdom"))
        .expect_err("Merchant stash scan must abort immediately during shared 429 cooldown");
    assert!(
        merchant_err.to_string().contains("429 cooldown"),
        "unexpected merchant err: {merchant_err}"
    );

    // Separate client pinned directly to `expected_rl` sees identical shared state
    let client_direct = TradeClient::with_rate_limit_path(&expected_rl);
    assert!(client_direct.remaining_cooldown_secs(league) >= 603);
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "shared 429 rejection must be immediate (zero network), took {:?}",
        t0.elapsed()
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn all_workspace_trade2_search_and_fetch_callers_use_unified_rate_limit_guard() {
    use std::path::{Path, PathBuf};

    fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                collect_rs_files(&p, out);
            } else if p.extension().is_some_and(|e| e == "rs") {
                out.push(p);
            }
        }
    }

    fn strip_comments_and_tests(src: &str) -> String {
        let prod = src.split("mod tests {").next().unwrap_or(src);
        let mut out = String::with_capacity(prod.len());
        for line in prod.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
        out
    }

    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..");
    let crates_dir = workspace_root.join("crates");
    let mut files = Vec::new();
    collect_rs_files(&crates_dir, &mut files);

    let mut checked_search_files = Vec::new();
    let mut checked_fetch_files = Vec::new();

    for path in files {
        let norm = path.to_string_lossy().replace('\\', "/");
        if !norm.contains("/src/") || norm.ends_with("/tests.rs") {
            continue;
        }
        let raw = std::fs::read_to_string(&path).expect("read workspace source file");
        let prod = strip_comments_and_tests(&raw);

        let calls_search = prod.contains("/api/trade2/search");
        let calls_fetch = prod.contains("/api/trade2/fetch");
        if !calls_search && !calls_fetch {
            continue;
        }

        if calls_search {
            let has_search_guard = prod.contains("wait_for_search_rate_limit_with_max")
                || prod.contains("wait_for_search_rate_limit_with_options")
                || prod.contains("wait_for_rate_limit_with_max")
                || prod.contains("wait_for_rate_limit_with_options");
            assert!(
                has_search_guard,
                "STRUCTURAL INVARIANT VIOLATION: `{norm}` calls `/api/trade2/search` without routing through `poe2_merchant` unified cross-process search rate-limit guard!"
            );
            assert!(
                prod.contains("record_search_response_headers")
                    || prod.contains("record_response_headers"),
                "STRUCTURAL INVARIANT VIOLATION: `{norm}` calls `/api/trade2/search` without recording GGG rate-limit headers via `record_search_response_headers` / `record_response_headers`!"
            );
            checked_search_files.push(norm.clone());
        }
        if calls_fetch {
            assert!(
                prod.contains("wait_for_fetch_rate_limit_with_max")
                    || prod.contains("wait_for_fetch_rate_limit_with_options"),
                "STRUCTURAL INVARIANT VIOLATION: `{norm}` calls `/api/trade2/fetch` without routing through `poe2_merchant` unified cross-process fetch rate-limit guard!"
            );
            assert!(
                prod.contains("record_fetch_response_headers")
                    || prod.contains("record_response_headers"),
                "STRUCTURAL INVARIANT VIOLATION: `{norm}` calls `/api/trade2/fetch` without recording GGG rate-limit headers via `record_fetch_response_headers` / `record_response_headers`!"
            );
            checked_fetch_files.push(norm);
        }
    }

    // Ensure the scan actually verified all known Trade2 production callers (non-vacuous invariant)
    for expected in [
        "poe2-core/src/market.rs",
        "poe2-merchant/src/live_comps/fetch.rs",
        "poe2-merchant/src/sheet.rs",
    ] {
        assert!(
            checked_search_files.iter().any(|p| p.ends_with(expected)),
            "expected static invariant scan to cover search caller `{expected}`, got: {checked_search_files:?}"
        );
        assert!(
            checked_fetch_files.iter().any(|p| p.ends_with(expected)),
            "expected static invariant scan to cover fetch caller `{expected}`, got: {checked_fetch_files:?}"
        );
    }
}
