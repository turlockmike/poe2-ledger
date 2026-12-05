use poe2_core::client_log::{LogEvent, parse_client_line};
use poe2_core::market::{Price, PriceBook};
use poe2_core::occluder::BagSnapshot;
use poe2_core::rare::{build_rare_trade_query, parse_clipboard_item};
use poe2_core::rumours::{IslandChartPrint, RumourBook, RumourShapes, match_chart_prints};
use poe2_core::runes::{RemnantReader, RuneBook, RuneChain};
use poe2_core::state::{MapRunTracker, NameDictionary, PlayerState};
use poe2_core::waystones::{TabletCatalog, WaystoneCatalog};
use std::collections::HashMap;
use std::path::Path;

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

    let tmp = std::env::temp_dir().join("poe2pricer_test_ledger");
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
