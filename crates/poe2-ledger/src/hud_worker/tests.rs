//! Characterization tests for the worker phases, driven through a fake overlay window.
//!
//! Nothing here may read the clipboard or the screen, poll the PoE2 window, or start a network
//! job: the price and Trade2 flags are pre-armed, and Unique tests assert that no live lookup is
//! due before running the phase that would start one.

use super::*;
use crate::build_worker::{BuildEvt, BuildReq};
use crate::craft_lab_worker::{CraftLabEvt, CraftLabReq, CraftLabSnapshot};
use crate::worker_commands::tests::offline_tasks;
use decide::{empty_scene, ninja_floor_div};
use poe2_core::market::{Price, PriceBook};
use poe2_core::models::{HudScene, HudUpgradeCard, PixelBox};
use poe2_core::state::{Settings, league_state_dir};
use poe2_win::capture::GameWindowInfo;
use poe2_win::input::HotkeyAction;
use poe2_win::input::win::KeyEdgeTracker;
use state::{PendingCopy, PendingCraftCard, ShownItem, Tick, UniqueCompsDone, WorkerParts};
use std::path::Path;
use std::rc::Rc;
use surface::fake::{FakeLog, fake_slot};

const LEAGUE: &str = "Standard";
const BOX: PixelBox = PixelBox {
    x: 0,
    y: 0,
    width: 2560,
    height: 1440,
};

const RARE_GLOVES: &str = "\
Item Class: Gloves
Rarity: Rare
Phoenix Clutches
Sirenscale Gloves
--------
Energy Shield: 170 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+81 to maximum Energy Shield
25% increased Energy Shield
+38% to Fire Resistance";

/// Mid rolls on both ranged mods, so no live lookup is due once poe.ninja has a price. A charm,
/// because the worker sends copied Unique gear to the craft advisor instead of the price card.
const LOW_ROLL_UNIQUE: &str = "\
Item Class: Charms
Rarity: Unique
Test Charm
Ruby Charm
--------
Item Level: 82
--------
+60(50-80) to maximum Life
+18(15-25)% to Chaos Resistance";

/// The far ends of the worker's channels.
struct Ends {
    dir: PathBuf,
    snap: Arc<Mutex<CompanionSnapshot>>,
    overlay: Rc<FakeLog>,
    price_tx: mpsc::Sender<PriceBook>,
    leagues_tx: mpsc::Sender<Vec<String>>,
    build_rx: mpsc::Receiver<BuildReq>,
    build_tx: mpsc::Sender<BuildEvt>,
    craft_rx: mpsc::Receiver<CraftLabReq>,
    craft_tx: mpsc::Sender<CraftLabEvt>,
}

impl Ends {
    fn craft_reqs(&self) -> Vec<String> {
        self.craft_rx.try_iter().map(|r| format!("{r:?}")).collect()
    }
    fn snap_visible(&self) -> bool {
        self.snap.lock().unwrap().hud_visible
    }
    fn last_scene(&self) -> HudScene {
        self.overlay
            .scenes
            .borrow()
            .last()
            .cloned()
            .expect("a drawn scene")
    }
    fn draws(&self) -> usize {
        self.overlay.scenes.borrow().len()
    }
}

/// Run `f` on an offline worker with its own temp state directory.
fn with_worker(tag: &str, f: impl FnOnce(&mut HudWorker<'_>, &Ends)) {
    let dir = std::env::temp_dir().join(format!("poe2_hud_worker_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(league_state_dir(&dir, LEAGUE)).unwrap();
    let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let settings = Settings {
        league: Some(LEAGUE.into()),
        ..Default::default()
    };
    let mut engine = OverlayEngine::load(&data_dir, &dir, settings, None).unwrap();
    engine.state.league = LEAGUE.into();
    let snap = Arc::new(Mutex::new(CompanionSnapshot::default()));
    let (price_tx, price_rx) = mpsc::channel();
    let (leagues_tx, leagues_rx) = mpsc::channel();
    let (build_req_tx, build_rx) = mpsc::channel();
    let (build_tx, build_evt_rx) = mpsc::channel();
    let (craft_req_tx, craft_rx) = mpsc::channel();
    let (craft_tx, craft_evt_rx) = mpsc::channel();
    let (hud, overlay) = fake_slot();
    let parts = WorkerParts {
        tasks: offline_tasks(&dir, &data_dir, &snap, price_tx.clone()),
        price_rx,
        leagues_rx,
        build_req_tx,
        build_evt_rx,
        craft_req_tx,
        craft_evt_rx,
        keys: KeyEdgeTracker::default(),
        send_hideout: |_| panic!("this test must not type into the game"),
        hud,
    };
    let ends = Ends {
        dir: dir.clone(),
        snap: Arc::clone(&snap),
        overlay,
        price_tx,
        leagues_tx,
        build_rx,
        build_tx,
        craft_rx,
        craft_tx,
    };
    let config = WorkerConfig {
        data_dir,
        state_dir: dir.clone(),
        league: LEAGUE.into(),
        auto_detect_league: false,
        available_leagues: vec![LEAGUE.into()],
        pob2_exe: None,
        build_xml: None,
    };
    f(
        &mut HudWorker::new(&mut engine, &snap, config, parts),
        &ends,
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A pass with PoE2 focused and unobstructed.
fn front_tick() -> Tick {
    Tick {
        win: Some(GameWindowInfo {
            hwnd: 0,
            pid: 0,
            client_box: BOX,
            exe_dir: None,
            in_front: true,
            visible_unobstructed: true,
        }),
        poe_attached: true,
        poe_in_front: true,
        ..Default::default()
    }
}

fn copied() -> PendingCopy {
    PendingCopy {
        started: Instant::now(),
        seq_before: 0,
        x: 300,
        y: 400,
    }
}

fn card(slot: &str) -> HudUpgradeCard {
    serde_json::from_value(serde_json::json!({
        "anchor_x": 300, "anchor_y": 400, "verdict": poe2_core::models::UpgradeVerdict::PriceCheck,
        "slot": slot, "item_title": "t", "build_name": "b",
        "dps_pct": 0.0, "ehp_pct": 0.0, "elapsed_ms": 1,
    }))
    .unwrap()
}

fn shown(is_unique: bool) -> ShownItem {
    ShownItem {
        raw_text: RARE_GLOVES.into(),
        x: 300,
        y: 400,
        is_unique,
        card: card("Gloves"),
    }
}

fn pending_card(req_id: u64) -> PendingCraftCard {
    PendingCraftCard {
        req_id,
        raw_text: RARE_GLOVES.into(),
        x: 300,
        y: 400,
        started: Instant::now(),
    }
}

fn priced_book(league: &str) -> PriceBook {
    let mut book = PriceBook::new(league);
    book.chaos_per_div = 30.0;
    book.ex_per_div = 200.0;
    book.by_name.insert(
        "Test Charm".into(),
        Price {
            divine: 1.5,
            ..Default::default()
        },
    );
    book
}

fn resync_forced(w: &HudWorker<'_>) -> bool {
    w.last_snap_sync.elapsed() >= Duration::from_secs(5)
}

// ---- league, prices, clearing, snapshot

#[test]
fn price_books_apply_only_for_the_active_league() {
    with_worker("prices", |w, e| {
        w.last_snap_sync = Instant::now();
        e.price_tx.send(priced_book("Hardcore")).unwrap();
        w.apply_price_books();
        assert!(e.craft_reqs().is_empty() && !resync_forced(w));

        e.price_tx.send(priced_book(LEAGUE)).unwrap();
        w.apply_price_books();
        assert_eq!(w.engine.price_book.chaos_per_div, 30.0);
        assert!(e.craft_reqs()[0].starts_with("SetPriceBook("));
        assert!(resync_forced(w));
    });
}

#[test]
fn a_retired_league_switches_to_the_live_one() {
    with_worker("league", |w, e| {
        w.receive_leagues();
        assert_eq!(w.available_leagues, [LEAGUE]);

        let live = vec![
            "Conquerors of Wraeclast".to_string(),
            "Hardcore".to_string(),
        ];
        w.last_snap_sync = Instant::now();
        e.leagues_tx.send(live.clone()).unwrap();
        w.receive_leagues();
        assert_eq!(w.league, live[0]);
        assert_eq!(w.engine.state.league, live[0]);
        assert_eq!(w.available_leagues, live);
        assert_eq!(w.tasks.pending_price_fetch, Some((false, live[0].clone())));
        let reqs = e.craft_reqs();
        assert_eq!(reqs[0], "SetLeague(\"Conquerors of Wraeclast\")");
        assert!(reqs[1].starts_with("SetPriceBook("));
        assert!(e.dir.join("settings.json").is_file());
        assert!(resync_forced(w));
    });
}

#[test]
fn a_queued_price_fetch_waits_for_the_running_one_and_is_dropped_after_a_league_change() {
    with_worker("queued", |w, _| {
        let queued = Some((true, "Hardcore".to_string()));
        w.tasks.pending_price_fetch = queued.clone();
        w.launch_pending_price_fetch();
        assert_eq!(
            w.tasks.pending_price_fetch, queued,
            "a fetch is still running"
        );

        w.tasks
            .price_fetch_in_flight
            .store(false, Ordering::Release);
        w.launch_pending_price_fetch();
        assert!(
            w.tasks.pending_price_fetch.is_none(),
            "taken even though the league differs"
        );
        assert!(
            !w.tasks.price_fetch_in_flight.load(Ordering::Acquire),
            "but not started"
        );
    });
}

#[test]
fn a_clear_reason_resets_the_hud_and_everything_pending() {
    with_worker("clear", |w, e| {
        let mut tick = front_tick();
        w.hud
            .show(BOX, &empty_scene(BOX, &Default::default()), "test");
        w.engine.last_scene = Some(empty_scene(BOX, &Default::default()));
        w.copy.pending_copy = Some(copied());
        w.copy.pending_craft = Some(pending_card(1));
        w.copy.shown = Some(shown(false));
        w.copy.active_unique_req_id = Some(4);
        w.panels.reprice_tab_name = Some("Rings".into());
        w.panels.craft_stash_tab_idx = Some(2);
        w.panels.unveil_exempt_rects.push(BOX);
        e.snap.lock().unwrap().hud_visible = true;

        w.apply_clear(&tick);
        assert!(w.hud.visible, "no reason, no clear");

        tick.clear_reason = Some("test");
        w.apply_clear(&tick);
        assert!(!w.hud.visible && !e.snap_visible() && !w.has_something_to_clear());
        assert!(w.copy.shown.is_none() && w.copy.active_unique_req_id.is_none());
        assert!(w.panels.reprice_tab_name.is_none() && w.panels.craft_stash_tab_idx.is_none());
        assert!(w.panels.unveil_exempt_rects.is_empty());
        assert_eq!((e.overlay.cleared.get(), e.overlay.dropped.get()), (1, 0));
    });
}

#[test]
fn focus_loss_clears_only_a_live_hud_and_only_without_the_keep_setting() {
    with_worker("focus", |w, _| {
        let mut tick = front_tick();
        tick.win.as_mut().unwrap().visible_unobstructed = false;
        w.check_focus_loss(&mut tick);
        assert_eq!(tick.clear_reason, None, "nothing on screen");

        w.copy.pending_copy = Some(copied());
        w.engine.settings.keep_overlay_visible_when_unfocused = true;
        w.check_focus_loss(&mut tick);
        assert_eq!(tick.clear_reason, None);

        w.engine.settings.keep_overlay_visible_when_unfocused = false;
        tick.clear_reason = Some("escape");
        w.check_focus_loss(&mut tick);
        assert_eq!(
            tick.clear_reason,
            Some("unobstructed"),
            "the last reason wins"
        );
    });
}

#[test]
fn the_snapshot_is_published_at_most_every_500ms_and_drops_old_cooldown_notices() {
    with_worker("snapshot", |w, e| {
        {
            let mut s = e.snap.lock().unwrap();
            s.merchant_status = Some("Trade2 cooling down (9s) — showing cached sheet".into());
            s.craft_stash_status = Some("Scanned 3 items".into());
        }
        w.last_snap_sync = Instant::now();
        w.publish_snapshot();
        assert_eq!(e.snap.lock().unwrap().league, "");

        w.last_snap_sync = resync_now();
        w.last_draw_ms = Some(12);
        w.hud.visible = true;
        w.publish_snapshot();
        assert!(!resync_forced(w));
        let s = e.snap.lock().unwrap();
        assert_eq!((s.league.as_str(), s.last_draw_ms), (LEAGUE, Some(12)));
        assert!(s.hud_enabled && s.hud_visible && s.prices_refreshing && !s.poe_attached);
        assert_eq!(s.trade2_cooldown_secs, 0);
        assert_eq!(s.merchant_status, None);
        assert_eq!(s.craft_stash_status.as_deref(), Some("Scanned 3 items"));
    });
}

// ---- hotkeys

#[test]
fn keys_in_one_poll_see_the_effect_of_earlier_keys() {
    with_worker("keys", |w, _| {
        let mut tick = front_tick();
        w.on_hotkey(HotkeyAction::ScanScreen, &mut tick);
        assert!(tick.trigger_scan);

        w.last_snap_sync = Instant::now();
        w.on_hotkey(HotkeyAction::ToggleOverlay, &mut tick);
        assert!(!w.enabled && resync_forced(w));
        assert_eq!(tick.clear_reason, Some("toggle_off"));
        w.on_hotkey(HotkeyAction::UnveilScan, &mut tick);
        assert!(!tick.trigger_unveil, "the overlay was just switched off");
        w.on_hotkey(HotkeyAction::Diagnose, &mut tick);
        assert!(tick.trigger_diag);

        let mut tick = front_tick();
        w.on_hotkey(HotkeyAction::ToggleOverlay, &mut tick);
        assert!(w.enabled);
        assert_eq!(tick.clear_reason, None, "switching on clears nothing");
    });
}

#[test]
fn f5_sends_hideout_once_to_the_game_window_even_with_the_overlay_off() {
    thread_local!(static SENT: std::cell::RefCell<Vec<isize>> = const { std::cell::RefCell::new(Vec::new()) });
    let sent = || SENT.with_borrow(Vec::clone);
    with_worker("hideout", |w, _| {
        w.send_hideout = |hwnd| {
            SENT.with_borrow_mut(|s| s.push(hwnd));
            Ok(())
        };
        let mut tick = front_tick();
        if let Some(win) = &mut tick.win {
            win.hwnd = 42;
        }
        w.enabled = false;
        w.on_hotkey(HotkeyAction::GoToHideout, &mut tick);
        assert_eq!(sent(), [42]);
        assert!(!tick.trigger_scan && tick.clear_reason.is_none());

        w.engine.settings.enable_hideout_key = false;
        w.on_hotkey(HotkeyAction::GoToHideout, &mut tick);
        w.engine.settings.enable_hideout_key = true;
        tick.poe_in_front = false;
        w.on_hotkey(HotkeyAction::GoToHideout, &mut tick);
        assert_eq!(sent(), [42], "switched off, then not focused");
    });
}

#[test]
fn a_click_on_the_overlay_panel_keeps_the_hud() {
    with_worker("click", |w, _| {
        w.hud.visible = true;
        w.panels.craft_stash_panel_rect = Some(PixelBox::new(100, 100, 50, 50));
        let mut tick = front_tick();
        w.on_hotkey(
            HotkeyAction::LeftClickObserved { x: 120, y: 120 },
            &mut tick,
        );
        assert_eq!(tick.clear_reason, None);
        w.on_hotkey(HotkeyAction::LeftClickObserved { x: 10, y: 10 }, &mut tick);
        assert_eq!(tick.clear_reason, Some("click_outside"));
    });
}

#[test]
fn f9_asks_for_live_comps_of_the_shown_craft_item() {
    with_worker("f9", |w, e| {
        let mut tick = front_tick();
        w.hud
            .show(BOX, &empty_scene(BOX, &Default::default()), "test");
        w.on_hotkey(HotkeyAction::FetchLiveComps, &mut tick);
        assert!(e.craft_reqs().is_empty(), "no item on screen");

        w.copy.shown = Some(shown(false));
        w.on_hotkey(HotkeyAction::FetchLiveComps, &mut tick);
        let reqs = e.craft_reqs();
        assert_eq!(reqs.len(), 1);
        assert!(
            reqs[0].starts_with("FetchLiveCompsForHud { req_id: 1,"),
            "{}",
            reqs[0]
        );
        assert_eq!(w.copy.pending_craft.as_ref().map(|p| p.req_id), Some(1));
        let stamp = Some("Fetching Live Trade2 Comps…");
        let drawn = e.last_scene().upgrade_card.unwrap();
        assert_eq!(drawn.price_detail.as_deref(), stamp);
        let kept = w.copy.shown.as_ref().unwrap();
        assert_eq!(kept.card.price_detail.as_deref(), stamp);
    });
}

// ---- F6 / F7 overlays

fn write_reprice_sheet(dir: &Path, actions: &[(&str, &str)]) {
    let items: Vec<_> = actions
        .iter()
        .enumerate()
        .map(|(i, (tab, action))| {
            serde_json::json!({
                "id": format!("i{i}"), "name": "n", "base": "Ring", "tab": tab, "x": i, "y": 0,
                "w": 1, "h": 1, "current_price": "10d", "new_price": "8d", "action": action,
                "age_hours": 1.0, "reason": "",
            })
        })
        .collect();
    std::fs::write(
        poe2_merchant::reprice_sheet_path(dir, LEAGUE),
        serde_json::json!({ "at_utc": "", "items": items, "done_ids": [] }).to_string(),
    )
    .unwrap();
}

#[test]
fn f6_walks_pending_tabs_then_switches_off() {
    with_worker("f6", |w, e| {
        let mut tick = front_tick();
        w.panels.craft_stash_tab_idx = Some(0);
        w.on_hotkey(HotkeyAction::CycleRepriceOverlay, &mut tick);
        assert_eq!(
            (e.draws(), tick.clear_reason),
            (0, None),
            "no sheet: nothing happens"
        );
        assert_eq!(
            w.panels.craft_stash_tab_idx, None,
            "but F7 state is dropped"
        );

        write_reprice_sheet(
            &e.dir,
            &[("Boots", "CUT"), ("Rings", "RAISE"), ("Gems", "HOLD")],
        );
        let mut names = Vec::new();
        for _ in 0..2 {
            w.on_hotkey(HotkeyAction::CycleRepriceOverlay, &mut tick);
            names.push(w.panels.reprice_tab_name.clone().unwrap());
        }
        names.sort();
        assert_eq!(names, ["Boots", "Rings"]);
        assert!(w.panels.reprice_panel_rect.is_some() && w.hud.visible && e.snap_visible());
        w.on_hotkey(HotkeyAction::CycleRepriceOverlay, &mut tick);
        assert_eq!(
            (e.draws(), tick.clear_reason),
            (2, Some("reprice_cycle_off"))
        );
    });
}

#[test]
fn f6_shows_the_nothing_left_banner_once() {
    with_worker("f6_empty", |w, e| {
        write_reprice_sheet(&e.dir, &[("Gems", "HOLD")]);
        let mut tick = front_tick();
        w.on_hotkey(HotkeyAction::CycleRepriceOverlay, &mut tick);
        assert_eq!(
            e.last_scene().summary_lines,
            ["F6 Reprice: Nothing left to reprice"]
        );
        assert!(w.panels.reprice_empty_banner && e.snap_visible());
        w.on_hotkey(HotkeyAction::CycleRepriceOverlay, &mut tick);
        assert_eq!(
            (e.draws(), tick.clear_reason),
            (1, Some("reprice_empty_off"))
        );

        // A failed banner draw also hides the HUD in the companion snapshot.
        w.panels.reprice_empty_banner = false;
        e.overlay.fail_draw.set(true);
        w.on_hotkey(HotkeyAction::CycleRepriceOverlay, &mut tick);
        assert!(!w.hud.visible && !e.snap_visible() && !w.panels.reprice_empty_banner);
    });
}

fn write_craft_stash_sheet(dir: &Path, tabs: &[&str]) {
    let items: Vec<_> = tabs
        .iter()
        .enumerate()
        .map(|(i, tab)| {
            serde_json::json!({
                "id": format!("c{i}"), "tab": tab, "x": 0, "y": 0,
                "verdict": poe2_merchant::CraftVerdict::Sell, "orb_bucket": "sell_as_is",
            })
        })
        .collect();
    std::fs::write(
        poe2_merchant::craft_stash_sheet_path(dir, LEAGUE),
        serde_json::json!({ "items": items }).to_string(),
    )
    .unwrap();
}

#[test]
fn f7_walks_every_tab_then_switches_off() {
    with_worker("f7", |w, e| {
        let mut tick = front_tick();
        w.panels.reprice_tab_name = Some("Boots".into());
        w.on_hotkey(HotkeyAction::CycleCraftStashOverlay, &mut tick);
        assert_eq!(
            (e.draws(), tick.clear_reason),
            (0, None),
            "no sheet: nothing happens"
        );
        assert_eq!(w.panels.reprice_tab_name, None, "but F6 state is dropped");

        write_craft_stash_sheet(&e.dir, &[]);
        w.on_hotkey(HotkeyAction::CycleCraftStashOverlay, &mut tick);
        assert_eq!(tick.clear_reason, Some("craft_stash_empty"));

        write_craft_stash_sheet(&e.dir, &["A", "B"]);
        for idx in 0..2 {
            w.on_hotkey(HotkeyAction::CycleCraftStashOverlay, &mut tick);
            assert_eq!(w.panels.craft_stash_tab_idx, Some(idx));
        }
        assert!(w.panels.craft_stash_panel_rect.is_some() && e.snap_visible());
        w.on_hotkey(HotkeyAction::CycleCraftStashOverlay, &mut tick);
        assert_eq!(
            (e.draws(), tick.clear_reason),
            (2, Some("craft_stash_cycle_off"))
        );

        // A failed draw drops the tab position. The snapshot keeps its old visible flag here,
        // unlike the F6 banner; the next periodic snapshot corrects it.
        e.overlay.fail_draw.set(true);
        w.panels.craft_stash_tab_idx = None;
        w.on_hotkey(HotkeyAction::CycleCraftStashOverlay, &mut tick);
        assert_eq!(w.panels.craft_stash_tab_idx, None);
        assert!(!w.hud.visible && e.snap_visible());
    });
}

#[test]
fn f7_does_nothing_while_the_window_is_covered() {
    with_worker("f7_covered", |w, e| {
        write_craft_stash_sheet(&e.dir, &["A"]);
        let mut tick = front_tick();
        tick.win.as_mut().unwrap().visible_unobstructed = false;
        w.on_hotkey(HotkeyAction::CycleCraftStashOverlay, &mut tick);
        assert_eq!((e.draws(), tick.clear_reason), (0, None));
    });
}

// ---- Ctrl+C

#[test]
fn copying_a_craftable_item_queues_a_solve_and_draws_the_loading_card() {
    with_worker("copy", |w, e| {
        w.on_item_copied(&front_tick(), copied(), RARE_GLOVES);
        let reqs = e.craft_reqs();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].starts_with("SolveText { req_id: 1,"));
        assert!(reqs[0].ends_with("auto_triggered: true }"));
        assert_eq!(w.copy.pending_craft.as_ref().map(|p| p.req_id), Some(1));
        let drawn = e.last_scene().upgrade_card.unwrap();
        assert!(drawn.slot.contains("LOADING"), "{}", drawn.slot);
        assert_eq!((drawn.anchor_x, drawn.anchor_y), (300, 400));
        assert!(!w.copy.shown.as_ref().unwrap().is_unique);
        assert!(w.last_draw_ms.is_some() && e.snap_visible());
    });
}

#[test]
fn copying_while_paused_or_covered_still_solves_but_draws_nothing() {
    with_worker("copy_quiet", |w, e| {
        let mut covered = front_tick();
        covered.win.as_mut().unwrap().visible_unobstructed = false;
        w.on_item_copied(&covered, copied(), RARE_GLOVES);
        assert!(
            w.copy.pending_craft.take().is_some(),
            "the finished card may still be drawn"
        );

        w.enabled = false;
        w.on_item_copied(&front_tick(), copied(), RARE_GLOVES);
        assert!(w.copy.pending_craft.is_none());
        assert_eq!((e.craft_reqs().len(), e.draws()), (2, 0));
        assert_eq!(e.overlay.created.get(), 0);
    });
}

#[test]
fn copying_a_priced_low_roll_unique_shows_its_price_without_a_live_lookup() {
    with_worker("unique", |w, e| {
        assert!(w.engine.apply_price_book(priced_book(LEAGUE)));
        let roll = poe2_merchant::analyze_unique_rolls(LOW_ROLL_UNIQUE).unwrap();
        let floor = ninja_floor_div(&w.engine.price_book, &roll.name);
        assert!(
            !roll.is_high_roll && floor == Some(1.5),
            "a live lookup would start here"
        );

        w.copy.active_unique_req_id = Some(9);
        w.on_item_copied(&front_tick(), copied(), LOW_ROLL_UNIQUE);
        assert_eq!(
            w.copy.active_unique_req_id, None,
            "an older lookup is abandoned"
        );
        assert!(w.copy.shown.as_ref().unwrap().is_unique);
        assert!(w.copy.pending_craft.is_none() && e.craft_reqs().is_empty());
        assert!(e.snap_visible() && e.draws() == 1);

        e.overlay.fail_draw.set(true);
        w.on_item_copied(&front_tick(), copied(), LOW_ROLL_UNIQUE);
        assert!(!w.hud.visible && !e.snap_visible());
    });
}

#[test]
fn copying_unique_equipment_like_siegebreaker_shows_unique_card_not_craft_lab() {
    let siegebreaker = "\
Item Class: Belts
Rarity: Unique
Siegebreaker
Ornate Belt
--------
Item Level: 82
--------
+61(60-100) to maximum Life
+20(20-30) to Strength
Minions have 22(20-30)% increased maximum Life";

    with_worker("unique_belt_siegebreaker", |w, e| {
        let mut book = priced_book(LEAGUE);
        book.by_name.insert(
            "Siegebreaker".into(),
            Price {
                divine: 0.0008,
                exalted: 0.25,
                chaos: 0.013,
                ..Default::default()
            },
        );
        assert!(w.engine.apply_price_book(book));

        w.on_item_copied(&front_tick(), copied(), siegebreaker);
        assert!(
            w.copy.shown.as_ref().is_some_and(|s| s.is_unique),
            "Unique Belt (Siegebreaker) must render the instant Unique price card"
        );
        assert!(
            w.copy.pending_craft.is_none() && e.craft_reqs().is_empty(),
            "Unique equipment must NEVER be routed into CraftLabWorker SolveText"
        );
        assert!(e.snap_visible() && e.draws() == 1);
    });
}

#[test]
fn pob2_mode_compares_the_item_instead_of_drawing_craft_cards() {
    with_worker("pob2", |w, e| {
        w.hud_pob2_upgrade_enabled = true;
        w.engine.settings.enable_ctrl_c_sim = true;
        w.on_item_copied(&front_tick(), copied(), RARE_GLOVES);
        assert_eq!(e.craft_reqs().len(), 1, "Craft Lab still gets the item");
        assert!(w.copy.pending_craft.is_none() && w.copy.shown.is_none());
        let build: Vec<_> = e.build_rx.try_iter().collect();
        assert!(matches!(
            &build[..],
            [BuildReq::CompareClipboard { item_text, cursor_x: 300, cursor_y: 400 }]
                if item_text == RARE_GLOVES
        ));

        w.engine.settings.enable_ctrl_c_sim = false;
        w.on_item_copied(&front_tick(), copied(), RARE_GLOVES);
        assert_eq!(e.build_rx.try_iter().count(), 0);
    });
}

// ---- background results

#[test]
fn unique_comps_update_the_visible_card_and_ignore_stale_answers() {
    with_worker("comps", |w, e| {
        let done = |req_id| UniqueCompsDone {
            req_id,
            roll: poe2_merchant::analyze_unique_rolls(LOW_ROLL_UNIQUE).unwrap(),
            ninja_floor_div: Some(1.5),
            comps: None,
            x: 300,
            y: 400,
            started: Instant::now(),
        };
        let send = |w: &mut HudWorker<'_>, id| {
            w.copy.unique_tx.send(done(id)).unwrap();
            w.drain_unique_comps(&front_tick());
        };
        w.hud
            .show(BOX, &empty_scene(BOX, &Default::default()), "test");
        w.copy.active_unique_req_id = Some(2);
        send(w, 1);
        assert_eq!((e.draws(), w.copy.active_unique_req_id), (1, Some(2)));
        send(w, 2);
        assert_eq!((e.draws(), w.copy.active_unique_req_id), (2, None));

        w.hud.visible = false;
        w.copy.active_unique_req_id = Some(3);
        send(w, 3);
        assert_eq!(
            (e.draws(), w.copy.active_unique_req_id),
            (2, None),
            "HUD was dismissed"
        );
    });
}

fn finished(req_id: u64, solving: bool) -> CraftLabEvt {
    CraftLabEvt::Snapshot(Box::new(CraftLabSnapshot {
        last_req_id: req_id,
        solving,
        last_raw_text: Some(RARE_GLOVES.into()),
        advisor_report: Some(poe2_merchant::craft_advisor::CraftAdvisorReport {
            slot_key: "Gloves (INT)".into(),
            ..Default::default()
        }),
        ..Default::default()
    }))
}

#[test]
fn only_the_finished_matching_solve_draws_the_craft_card() {
    with_worker("solve", |w, e| {
        w.copy.pending_craft = Some(pending_card(5));
        for evt in [
            finished(4, false),
            finished(5, true),
            CraftLabEvt::SolveSkipped { req_id: 4 },
        ] {
            e.craft_tx.send(evt).unwrap();
        }
        w.drain_craft_events(&front_tick());
        assert_eq!(e.draws(), 0);
        assert!(w.copy.pending_craft.is_some());
        assert_eq!(
            e.snap
                .lock()
                .unwrap()
                .craft_lab
                .as_ref()
                .map(|c| c.last_req_id),
            Some(5),
            "every snapshot reaches the companion"
        );

        e.craft_tx.send(finished(5, false)).unwrap();
        w.drain_craft_events(&front_tick());
        assert_eq!(e.draws(), 1);
        assert!(w.copy.pending_craft.is_none() && e.snap_visible());
        assert_eq!(w.copy.shown.as_ref().unwrap().raw_text, RARE_GLOVES);
        let sim = e.snap.lock().unwrap().last_item_sim.clone().unwrap();
        assert_eq!(
            (sim.item_class.as_str(), sim.rarity.as_str()),
            ("Gloves", "Rare")
        );
    });
}

#[test]
fn auto_live_comps_escalation_redraws_hud_in_place_without_second_ctrl_c() {
    with_worker("auto_live_comps", |w, e| {
        w.copy.pending_craft = Some(pending_card(7));
        let mut stage_a = crate::craft_lab_worker::CraftLabSnapshot {
            last_req_id: 7,
            solving: false,
            live_comps_loading: true,
            last_raw_text: Some(RARE_GLOVES.into()),
            advisor_report: Some(poe2_merchant::craft_advisor::CraftAdvisorReport {
                slot_key: "Gloves (INT)".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        e.craft_tx
            .send(CraftLabEvt::Snapshot(Box::new(stage_a.clone())))
            .unwrap();
        w.drain_craft_events(&front_tick());
        assert_eq!(e.draws(), 1, "Stage A must draw immediately");
        assert!(
            w.copy.pending_craft.is_some(),
            "pending_craft must stay alive while auto live_comps_loading is true"
        );
        assert_eq!(
            w.copy
                .shown
                .as_ref()
                .and_then(|s| s.card.price_detail.as_deref()),
            Some("Fetching Live Trade2 Comps…")
        );

        stage_a.live_comps_loading = false;
        e.craft_tx
            .send(CraftLabEvt::Snapshot(Box::new(stage_a)))
            .unwrap();
        w.drain_craft_events(&front_tick());
        assert_eq!(e.draws(), 2, "Stage B live comps must redraw in place");
        assert!(
            w.copy.pending_craft.is_none(),
            "pending_craft must clear once live_comps_loading finishes"
        );
    });
}

#[test]
fn a_solve_finished_in_the_background_reaches_the_companion_but_not_the_screen() {
    with_worker("solve_bg", |w, e| {
        let mut tick = front_tick();
        tick.poe_in_front = false;
        w.copy.pending_craft = Some(pending_card(5));
        e.craft_tx.send(finished(5, false)).unwrap();
        w.drain_craft_events(&tick);
        assert_eq!(e.draws(), 0);
        assert!(w.copy.pending_craft.is_none());
        assert!(e.snap.lock().unwrap().last_item_sim.is_some());
    });
}

#[test]
fn a_preview_draws_and_leaves_the_card_pending_for_the_final_result() {
    with_worker("preview", |w, e| {
        w.copy.pending_craft = Some(pending_card(5));
        for req_id in [4, 5] {
            let preview = CraftLabEvt::QuickPreview {
                req_id,
                report: Default::default(),
                raw_text: RARE_GLOVES.into(),
                cpd: 0.0,
            };
            e.craft_tx.send(preview).unwrap();
        }
        w.drain_craft_events(&front_tick());
        assert_eq!(e.draws(), 1);
        assert_eq!(w.copy.pending_craft.as_ref().map(|p| p.req_id), Some(5));
        assert!(
            e.snap.lock().unwrap().craft_lab.is_none(),
            "a preview is not a snapshot"
        );
    });
}

#[test]
fn a_failed_live_lookup_is_written_on_the_shown_card_without_opening_a_window() {
    with_worker("live_failed", |w, e| {
        w.copy.shown = Some(shown(false));
        w.copy.pending_craft = Some(pending_card(5));
        let failed = CraftLabEvt::LiveCompsFailed {
            req_id: 5,
            reason: "rate limited".into(),
        };
        e.craft_tx.send(failed).unwrap();
        w.drain_craft_events(&front_tick());
        assert!(w.copy.pending_craft.is_none());
        let kept = w.copy.shown.as_ref().unwrap();
        assert_eq!(kept.card.price_detail.as_deref(), Some("rate limited"));
        assert_eq!(e.overlay.created.get(), 0);
    });
}

#[test]
fn build_events_reach_the_companion_and_the_upgrade_card() {
    with_worker("build", |w, e| {
        let sim = poe2_core::pob2_bridge::ItemSimOutcome {
            card: card("Ring 1"),
            raw_item_text: "not an item".into(),
            item_class: "Rings".into(),
            rarity: "Rare".into(),
        };
        e.build_tx.send(BuildEvt::Status("loaded".into())).unwrap();
        e.build_tx
            .send(BuildEvt::ItemSimReady(Box::new(sim.clone())))
            .unwrap();
        w.drain_build_events(&front_tick());
        assert_eq!(w.last_item_sim.as_ref(), Some(&sim));
        assert_eq!(e.last_scene().upgrade_card, Some(sim.card.clone()));
        let s = e.snap.lock().unwrap();
        assert_eq!(s.build_status.as_deref(), Some("loaded"));
        assert_eq!(s.last_item_sim.as_ref(), Some(&sim));
        assert!(s.hud_visible);
    });
}
