//! Passive DirectComposition HUD worker thread (`poe2-crafting-bench-worker`).
//!
//! Runs independently of the GPUI desktop UI thread so resizing or interacting with the Companion
//! window never stalls the in-game overlay. Enforces GGG Developer Policy strictly:
//! - Zero background screen-capture polling (`~`, `F8`, and `Alt+Shift+F` are 100% manual triggers).
//! - Instant zero-capture HUD dismiss on `Esc`, movement (`WASD`/arrows/`Space`), Alt-Tab, or zone change.
//! - Zero in-map screen captures (only tails `Client.txt` while inside a map).

#![cfg(windows)]

use crate::AtomicFlagGuard;
use crate::hud_cards::{
    build_instant_price_card, build_unique_price_hud_card, build_v3_advisor_hud_card,
    build_v3_instant_loading_hud_card, capture_and_build_expedition_card,
    capture_and_build_unveil_card, compute_unveil_exempt_rects, is_poe2_clipboard_item,
    load_craft_prices_cached, load_market_comps_cached, load_poe2db_cached,
    mark_hud_card_fetching_live_comps, mark_hud_card_live_comps_failed, next_pending_reprice_tab,
    select_f8_unveil_item_text,
    should_clear_hud_for_focus_loss,
};
use crate::resolve_live_league;
use crate::web::{CompanionSnapshot, WebCmd};
use anyhow::Result;
use poe2_core::engine::{FrameOutcome, OverlayEngine};
use poe2_core::market::PriceBook;
use poe2_core::rare::{
    CraftPriceBook, CraftPriceRule, MarketCompBook, build_rare_trade_query, evaluate_pob2_upgrade,
    evaluate_rare_price_unified, parse_clipboard_item,
};
use poe2_core::state::league_state_dir;
use poe2_craft_solver::Poe2Db;
use poe2_win::input::{
    HotkeyAction, ScanKey, clipboard_sequence_number, read_clipboard_text,
};
use poe2_win::ocr::WinRtOcr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_hud_worker(
    mut engine: OverlayEngine,
    data_dir: PathBuf,
    state_dir: PathBuf,
    mut league: String,
    mut auto_detect_league: bool,
    mut available_leagues: Vec<String>,
    pob2_exe: Option<PathBuf>,
    build_xml: Option<PathBuf>,
    web_snap: Arc<Mutex<CompanionSnapshot>>,
    web_rx: mpsc::Receiver<WebCmd>,
    tray_handle: Option<crate::desktop::TrayHandle>,
    shutdown_flag: Arc<AtomicBool>,
    worker_done: Arc<AtomicBool>,
) -> Result<()> {
    use poe2_win::capture::win::{GdiCapturer, WindowTracker};
    use poe2_win::input::win::KeyEdgeTracker;
    use poe2_win::overlay::win::{CompositionHud, pump_messages};

    let _done_guard = AtomicFlagGuard {
        flag: worker_done,
        value_on_drop: true,
    };

    let (price_tx, price_rx) = mpsc::channel::<PriceBook>();
    let mut tasks = crate::worker_commands::AsyncSyncTasks::new(
        state_dir.clone(),
        data_dir.clone(),
        Arc::clone(&web_snap),
        price_tx,
    );
    let rare_check_in_flight = Arc::new(AtomicBool::new(false));

    // Pre-seed price_book immediately from on-disk cache (~10ms, zero network) so Frame 1
    // renders real prices immediately even when cached prices are stale and refreshing in background.
    let cached_book = tasks.ninja.load_cached_book(&league);
    if !cached_book.by_name.is_empty() {
        tracing::info!(
            league = %league,
            items = cached_book.by_name.len(),
            "loaded on-disk cached price book for instant startup"
        );
        engine.apply_price_book(cached_book);
    }

    // Resolve live poe.ninja league list asynchronously (never blocks startup!)
    let (leagues_tx, leagues_rx) = mpsc::channel::<Vec<String>>();
    {
        let ninja_bg = Arc::clone(&tasks.ninja);
        let _ = std::thread::Builder::new()
            .name("poe2-ninja-leagues".into())
            .spawn(move || match ninja_bg.list_leagues() {
                Ok(leagues) => {
                    let _ = leagues_tx.send(leagues);
                }
                Err(e) => tracing::warn!(error = %e, "poe.ninja league list fetch failed"),
            });
    }

    tasks.try_spawn_price_fetch(false, league.clone());

    let div_icon_path: Option<PathBuf> = engine
        .catalog
        .items
        .iter()
        .find(|i| i.name_en == "Divine Orb")
        .map(|i| data_dir.join("catalog").join(&i.image));

    let (build_evt_tx, build_evt_rx) = mpsc::channel::<crate::build_worker::BuildEvt>();
    let init_pob2_exe_str = pob2_exe
        .as_ref()
        .map(|p| p.display().to_string())
        .or_else(|| engine.settings.pob2_exe.clone());
    let init_build_xml_str = build_xml
        .as_ref()
        .map(|p| p.display().to_string())
        .or_else(|| engine.settings.pob2_build_xml.clone());
    let build_req_tx = crate::build_worker::spawn_build_worker(
        state_dir.clone(),
        init_pob2_exe_str,
        init_build_xml_str,
        engine.settings.oauth_client_id.clone(),
        engine.settings.oauth_redirect_port,
        engine.settings.oauth_redirect_path.clone(),
        build_evt_tx,
    )?;

    let (craft_evt_tx, craft_evt_rx) = mpsc::channel::<crate::craft_lab_worker::CraftLabEvt>();
    let craft_req_tx = crate::craft_lab_worker::spawn_craft_lab_worker(
        state_dir.clone(),
        data_dir.clone(),
        league.clone(),
        engine.price_book.clone(),
        craft_evt_tx,
    )?;
    let _ = craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SetMinCraftNet(
        engine.settings.min_craft_net_div,
    ));

    let ocr = WinRtOcr::new(engine.settings.language.clone());
    let mut keys = KeyEdgeTracker::new(ScanKey::parse(&engine.settings.scan_key));
    keys.enable_global_hotkeys(false);
    let mut win_tracker = WindowTracker::new();
    let mut capturer = GdiCapturer::new();
    let mut hud: Option<CompositionHud> = None;
    let mut hud_visible = false;
    let mut hud_retry_after: Option<Instant> = None;
    let mut enabled = true;
    let mut last_price_refresh = Instant::now();
    let mut last_ange_refresh = Instant::now();
    let mut last_log_poll = Instant::now() - Duration::from_secs(10);
    let mut last_seen_win = false;
    let mut last_tray_status: Option<(bool, bool)> = None;
    let mut last_draw_ms: Option<u64> = None;
    let mut diag_seq: u64 = 0;
    // Pending Ctrl+C capture: (pressed_at, clipboard_seq_before, cursor_x, cursor_y)
    let mut pending_ctrl_c: Option<(Instant, u32, i32, i32)> = None;
    // Monotonic Craft Lab solve request ID (prevents stale snapshot hijack & 500 Hz spin)
    let mut next_craft_req_id: u64 = 0;
    // Pending Craft HUD card draw: (req_id, raw_item_text, cursor_x, cursor_y, ctrl_c_started)
    let mut pending_craft_hud: Option<(u64, String, i32, i32, Instant)> = None;
    // Currently displayed Ctrl+C HUD item for on-demand F9 Live Trade2 Comps:
    // (raw_item_text, cursor_x, cursor_y, is_unique, last_drawn_card)
    let mut active_ctrl_c_hud: Option<(
        String,
        i32,
        i32,
        bool,
        poe2_core::models::HudUpgradeCard,
    )> = None;
    // Live Trade2 roll-filtered Unique price lookup channel (non-blocking background thread)
    let (unique_comp_tx, unique_comp_rx) = mpsc::channel::<(
        u64,
        poe2_merchant::UniqueRollReport,
        Option<f64>,
        Option<poe2_merchant::LiveCompsResult>,
        i32,
        i32,
        Instant,
    )>();
    let mut next_unique_req_id: u64 = 0;
    let mut active_unique_req_id: Option<u64> = None;
    let mut hud_pob2_upgrade_enabled = false;
    let mut last_item_sim: Option<poe2_core::pob2_bridge::ItemSimOutcome> = None;
    let mut craft_price_cache: Option<(PathBuf, std::time::SystemTime, CraftPriceBook)> = None;
    let mut market_comps_cache: Option<(PathBuf, std::time::SystemTime, MarketCompBook)> = None;
    let mut poe2db_cache: Option<(PathBuf, std::time::SystemTime, Poe2Db)> = None;
    let mut reprice_tab_name: Option<String> = None;
    let mut reprice_empty_banner = false;
    let mut reprice_panel_rect: Option<poe2_core::models::PixelBox> = None;
    let mut craft_stash_tab_idx: Option<usize> = None;
    let mut craft_stash_panel_rect: Option<poe2_core::models::PixelBox> = None;
    let mut active_unveil_exempt_rects: Vec<poe2_core::models::PixelBox> = Vec::new();
    let settings_path = state_dir.join("settings.json");

    // Automatic startup Ange sales sync when a session is stored in Windows Credential Manager
    // OR an isolated saved `login_profile` exists (respects the 5-minute disk cache TTL).
    if poe2_win::credential::read_poe_session().is_some()
        || poe2_win::poe_login::has_saved_login_profile()
    {
        tasks.spawn_ange_refresh(
            league.clone(),
            engine.price_book.ex_per_div,
            engine.price_book.chaos_per_div,
            false,
        );
    }

    tracing::info!(
        %league,
        scan_key = keys.scan_key().as_str(),
        "PoE2 Crafting Bench worker running (manual scan on hotkey, zero background screen captures)"
    );

    let mut last_snap_sync = Instant::now() - Duration::from_secs(5);

    loop {
        if shutdown_flag.load(Ordering::Acquire) {
            tracing::info!("shutting down PoE2 Crafting Bench worker via shutdown flag");
            let _ = build_req_tx.send(crate::build_worker::BuildReq::Shutdown);
            let _ = craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::Shutdown);
            if let Some(h) = &mut hud {
                h.clear();
            }
            drop(hud);
            return Ok(());
        }

        pump_messages();

        // Receive asynchronously discovered poe.ninja league list
        if let Ok(leagues) = leagues_rx.try_recv() {
            available_leagues = leagues;
            if let Some(next_league) =
                resolve_live_league(&league, &available_leagues, auto_detect_league)
            {
                let archived = !available_leagues.iter().any(|l| l == &league);
                tracing::info!(
                    from = %league,
                    to = %next_league,
                    archived,
                    "switched active PoE2 league to live poe.ninja league"
                );
                league = next_league;
                engine.switch_league(league.clone());
                let cached = tasks.ninja.load_cached_book(&league);
                if !cached.by_name.is_empty() {
                    engine.apply_price_book(cached);
                }
                let _ = craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SetLeague(league.clone()));
                let _ = craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SetPriceBook(Box::new(
                    engine.price_book.clone(),
                )));
                let _ = engine.settings.save_atomic(&settings_path);
                tasks.try_spawn_price_fetch(false, league.clone());
                last_price_refresh = Instant::now();
            }
            if !available_leagues.iter().any(|l| l == &league) {
                available_leagues.push(league.clone());
            }
            last_snap_sync = Instant::now() - Duration::from_secs(5);
        }

        // Apply fresh price book with automatic repricing of saved stash + inventory
        while let Ok(book) = price_rx.try_recv() {
            if engine.apply_price_book(book) {
                let _ = craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SetPriceBook(Box::new(
                    engine.price_book.clone(),
                )));
                tracing::info!(
                    league = %engine.price_book.league,
                    items = engine.price_book.by_name.len(),
                    stash_total_div = engine.state.stash_total_div,
                    "applied price book and repriced saved stash"
                );
                last_snap_sync = Instant::now() - Duration::from_secs(5);
            }
        }

        // Launch queued price fetch (e.g. after league switch) once previous fetch completes
        if !tasks.price_fetch_in_flight.load(Ordering::Acquire)
            && let Some((force, target_lg)) = tasks.pending_price_fetch.take()
            && target_lg == league
        {
            tasks.try_spawn_price_fetch(force, target_lg);
        }

        // Handle commands from Companion UI / System Tray
        let mut trigger_scan = false;
        let mut trigger_unveil = false;
        let mut trigger_diag = match crate::worker_commands::drain_web_commands(
            &web_rx,
            crate::worker_commands::WebCmdCtx {
                engine: &mut engine,
                league: &mut league,
                auto_detect_league: &mut auto_detect_league,
                available_leagues: &mut available_leagues,
                pob2_exe: &pob2_exe,
                build_xml: &build_xml,
                settings_path: &settings_path,
                ocr: &ocr,
                keys: &mut keys,
                hud: &mut hud,
                hud_visible: &mut hud_visible,
                enabled: &mut enabled,
                last_price_refresh: &mut last_price_refresh,
                last_snap_sync: &mut last_snap_sync,
                next_craft_req_id: &mut next_craft_req_id,
                hud_pob2_upgrade_enabled: &mut hud_pob2_upgrade_enabled,
                last_item_sim: &last_item_sim,
                build_req_tx: &build_req_tx,
                craft_req_tx: &craft_req_tx,
                tasks: &mut tasks,
            },
        ) {
            crate::worker_commands::DrainOutcome::Continue { trigger_diag } => trigger_diag,
            crate::worker_commands::DrainOutcome::Quit => return Ok(()),
        };

        // Poll cached PoE2 window handle (cheap Win32 check; rescans processes at most every 1.5s)
        let current_win = win_tracker.poll();
        let poe_attached = current_win.is_some();
        let poe_in_front = current_win.as_ref().is_some_and(|w| w.in_front);
        keys.sync_global_hotkeys(poe_in_front && enabled);

        if let Some(ref win) = current_win {
            if !last_seen_win {
                tracing::info!(
                    pid = win.pid,
                    x = win.client_box.x,
                    y = win.client_box.y,
                    w = win.client_box.width,
                    h = win.client_box.height,
                    in_front = win.in_front,
                    "attached to PoE2 window"
                );
                last_seen_win = true;
            }
            // Re-attach Client.txt tailer if PoE2 started or switched install paths (e.g. Steam vs Standalone)
            if let Some(p) = win.client_txt_path()
                && engine.client_log.as_ref().map(|t| t.path()) != Some(p.as_path())
            {
                let tailer = poe2_core::client_log::ClientLogTailer::new(p.clone());
                if let Some(ref area) = tailer.current_area {
                    engine.state.current_zone = Some(area.area_name.clone());
                    tracing::info!(
                        path = ?p,
                        zone = %area.area_name,
                        is_haven = area.is_haven,
                        "attached Client.txt tailer and seeded live zone"
                    );
                } else {
                    tracing::info!(path = ?p, "attached Client.txt tailer");
                }
                engine.client_log = Some(tailer);
            }
        } else if last_seen_win {
            last_seen_win = false;
            if let Some(h) = &mut hud {
                h.clear();
            }
            hud_visible = false;
            engine.last_scene = None;
            pending_craft_hud = None;
            active_ctrl_c_hud = None;
            pending_ctrl_c = None;
            active_unveil_exempt_rects.clear();
        }

        // Focus-gated hotkeys & zero-capture movement/dismiss observers
        let mut clear_reason: Option<&'static str> = None;
        for act in keys.poll() {
            match act {
                HotkeyAction::ScanScreen if poe_in_front && enabled => trigger_scan = true,
                HotkeyAction::UnveilScan if poe_in_front && enabled => trigger_unveil = true,
                HotkeyAction::FetchLiveComps
                    if poe_in_front && enabled && hud_visible =>
                {
                    if let Some((raw_txt, cx, cy, is_unique, mut card)) = active_ctrl_c_hud.clone()
                    {
                        mark_hud_card_fetching_live_comps(&mut card);
                        if let Some(ref win) = current_win
                            && win.visible_unobstructed
                        {
                            let mut scene = engine.last_scene.clone().unwrap_or_else(|| {
                                let view = poe2_core::models::GameView::new(
                                    win.client_box.width,
                                    win.client_box.height,
                                );
                                poe2_core::models::HudScene {
                                    screen: win.client_box,
                                    scale: view.scale,
                                    crop_left: view.crop_left,
                                    labels: Vec::new(),
                                    summary_lines: Vec::new(),
                                    summary_anchor: None,
                                    cutouts: Vec::new(),
                                    filter_badges: Vec::new(),
                                    upgrade_card: None,
                                    unveil_card: None,
                                    expedition_card: None,
                                    theme: engine.settings.theme.clone(),
                                }
                            });
                            scene.upgrade_card = Some(card.clone());
                            if let Some(h) = &mut hud {
                                let _ = h.draw(&scene);
                            }
                        }
                        active_ctrl_c_hud =
                            Some((raw_txt.clone(), cx, cy, is_unique, card));

                        if is_unique {
                            if let Some(roll) = poe2_merchant::analyze_unique_rolls(&raw_txt) {
                                let cpd = if engine.price_book.chaos_per_div > 0.0 {
                                    engine.price_book.chaos_per_div
                                } else {
                                    25.0
                                };
                                let epd = if engine.price_book.ex_per_div > 0.0 {
                                    engine.price_book.ex_per_div
                                } else {
                                    250.0
                                };
                                let ninja_floor_div = engine
                                    .price_book
                                    .by_name
                                    .get(&roll.name)
                                    .or_else(|| {
                                        engine
                                            .price_book
                                            .by_name
                                            .iter()
                                            .find(|(k, _)| k.eq_ignore_ascii_case(&roll.name))
                                            .map(|(_, v)| v)
                                    })
                                    .map(|p| p.divine)
                                    .filter(|v| v.is_finite() && *v > 0.0);
                                next_unique_req_id = next_unique_req_id.wrapping_add(1).max(1);
                                let req_id = next_unique_req_id;
                                active_unique_req_id = Some(req_id);
                                let tx = unique_comp_tx.clone();
                                let raw_bg = raw_txt;
                                let lg_bg = league.clone();
                                let ldir_bg = league_state_dir(&state_dir, &league);
                                let started = Instant::now();
                                let _ = std::thread::Builder::new()
                                    .name("poe2-unique-comps-f9".into())
                                    .spawn(move || {
                                        let sid = poe2_win::credential::read_poe_session();
                                        let res = poe2_merchant::fetch_unique_high_roll_comps(
                                            &raw_bg,
                                            &lg_bg,
                                            &ldir_bg,
                                            cpd,
                                            epd,
                                            false,
                                            sid.as_deref(),
                                        )
                                        .ok();
                                        let _ = tx.send((
                                            req_id,
                                            roll,
                                            ninja_floor_div,
                                            res,
                                            cx,
                                            cy,
                                            started,
                                        ));
                                    });
                                tracing::info!(req_id, "triggered on-demand F9 Unique Live Trade2 Comps");
                            }
                        } else {
                            next_craft_req_id = next_craft_req_id.wrapping_add(1).max(1);
                            let req_id = next_craft_req_id;
                            pending_craft_hud =
                                Some((req_id, raw_txt.clone(), cx, cy, Instant::now()));
                            let _ = craft_req_tx.send(
                                crate::craft_lab_worker::CraftLabReq::FetchLiveCompsForHud {
                                    req_id,
                                    item_text: raw_txt,
                                    no_cache: false,
                                },
                            );
                            tracing::info!(req_id, "triggered on-demand F9 Live Trade2 Comps");
                        }
                    }
                }
                HotkeyAction::Diagnose if poe_in_front => trigger_diag = true,
                HotkeyAction::ToggleOverlay if poe_attached => {
                    enabled = !enabled;
                    tracing::info!(enabled, "overlay toggled via hotkey");
                    if !enabled {
                        clear_reason = Some("toggle_off");
                    }
                    last_snap_sync = Instant::now() - Duration::from_secs(5);
                }
                HotkeyAction::CheckRareClipboard if poe_in_front => {
                    if let Some(txt) = read_clipboard_text()
                        && is_poe2_clipboard_item(&txt)
                    {
                        if poe2_merchant::is_craftable_clipboard_item(&txt) {
                            next_craft_req_id = next_craft_req_id.wrapping_add(1).max(1);
                            let _ = craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SolveText {
                                req_id: next_craft_req_id,
                                item_text: txt.clone(),
                                auto_triggered: true,
                            });
                        }
                        if let Some(item) = parse_clipboard_item(&txt)
                            && engine.settings.enable_rare_check
                            && rare_check_in_flight
                                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                                .is_ok()
                        {
                            let trade_bg = Arc::clone(&tasks.trade);
                            let lg_bg = league.clone();
                            let book_bg = engine.price_book.clone();
                            let in_person = engine.settings.trade_in_person;
                            let eff_pob2_exe = pob2_exe.clone().or_else(|| {
                                engine
                                    .settings
                                    .pob2_exe
                                    .as_deref()
                                    .filter(|s| !s.is_empty())
                                    .map(PathBuf::from)
                            });
                            let eff_build_xml = build_xml.clone().or_else(|| {
                                engine
                                    .settings
                                    .pob2_build_xml
                                    .as_deref()
                                    .filter(|s| !s.is_empty())
                                    .map(PathBuf::from)
                            });
                            let flag_bg = Arc::clone(&rare_check_in_flight);
                            let spawn_res = std::thread::Builder::new()
                                .name("poe2-rare-check".into())
                                .spawn(move || {
                                    let _guard = AtomicFlagGuard {
                                        flag: flag_bg,
                                        value_on_drop: false,
                                    };
                                    tracing::info!(
                                        rarity = %item.rarity,
                                        base = %item.base_type,
                                        "checking rare item in background"
                                    );
                                    let q = build_rare_trade_query(&item, 10, in_person);
                                    match trade_bg.query_price(&lg_bg, &q, &book_bg) {
                                        Ok(Some(quote)) => tracing::info!(
                                            divine = quote.divine,
                                            listings = quote.total_listings,
                                            "trade2 rare estimate"
                                        ),
                                        Ok(None) => tracing::info!("trade2 returned no rare listings"),
                                        Err(e) => {
                                            tracing::warn!(error = %e, "trade2 rare price query failed")
                                        }
                                    }
                                    if let (Some(exe), Some(xml)) = (&eff_pob2_exe, &eff_build_xml) {
                                        match evaluate_pob2_upgrade(exe, xml, &txt) {
                                            Ok(delta) => tracing::info!(
                                                summary = %delta.summary,
                                                "pob2-core upgrade delta"
                                            ),
                                            Err(e) => tracing::warn!(
                                                error = %e,
                                                "pob2-core upgrade evaluation failed"
                                            ),
                                        }
                                    }
                                });
                            if let Err(e) = spawn_res {
                                tracing::warn!(error = %e, "failed to spawn rare check thread");
                                rare_check_in_flight.store(false, Ordering::Release);
                            }
                        }
                    }
                }
                HotkeyAction::CycleRepriceOverlay
                    if poe_in_front && enabled =>
                {
                    craft_stash_tab_idx = None;
                    craft_stash_panel_rect = None;
                    active_unveil_exempt_rects.clear();
                    if let Some(ref win) = current_win
                        && win.visible_unobstructed
                        && let Some(sheet) =
                            poe2_core::reprice::load_reprice_sheet(&state_dir, &league)
                    {
                        let (pending_tabs, next_target) =
                            next_pending_reprice_tab(&sheet, reprice_tab_name.as_deref());
                        if pending_tabs.is_empty() {
                            if reprice_empty_banner {
                                clear_reason = Some("reprice_empty_off");
                            } else {
                                let view = poe2_core::models::GameView::new(
                                    win.client_box.width,
                                    win.client_box.height,
                                );
                                let banner_scene = poe2_core::models::HudScene {
                                    screen: win.client_box,
                                    scale: view.scale,
                                    crop_left: view.crop_left,
                                    labels: Vec::new(),
                                    summary_lines: vec!["F6 Reprice: Nothing left to reprice".to_string()],
                                    summary_anchor: Some(poe2_core::models::PixelBox::new(
                                        28, 88, 320, 40,
                                    )),
                                    cutouts: Vec::new(),
                                    filter_badges: Vec::new(),
                                    upgrade_card: None,
                                    unveil_card: None,
                                    expedition_card: None,
                                    theme: engine.settings.theme.clone(),
                                };
                                if hud.is_none()
                                    && hud_retry_after
                                        .is_none_or(|retry_at| Instant::now() >= retry_at)
                                {
                                    match CompositionHud::create(
                                        win.client_box,
                                        div_icon_path.as_deref(),
                                    ) {
                                        Ok(created) => {
                                            hud = Some(created);
                                            hud_retry_after = None;
                                        }
                                        Err(e) => {
                                            tracing::warn!(error = %e, "HUD create failed for F6 empty banner");
                                            hud_retry_after =
                                                Some(Instant::now() + Duration::from_millis(500));
                                        }
                                    }
                                }
                                if let Some(h) = &mut hud {
                                    if let Err(e) = h.draw(&banner_scene) {
                                        tracing::warn!(error = %e, "HUD draw failed for F6 empty banner");
                                        hud = None;
                                        hud_visible = false;
                                        reprice_tab_name = None;
                                        reprice_empty_banner = false;
                                        reprice_panel_rect = None;
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                        if let Ok(mut snap) = web_snap.lock() {
                                            snap.hud_visible = false;
                                        }
                                    } else {
                                        hud_visible = true;
                                        reprice_tab_name = None;
                                        reprice_empty_banner = true;
                                        reprice_panel_rect = None;
                                        if let Ok(mut snap) = web_snap.lock() {
                                            snap.hud_visible = true;
                                        }
                                        tracing::info!("drew F6 banner: Nothing left to reprice");
                                    }
                                }
                            }
                        } else if let Some((idx, tab_name)) = next_target {
                            reprice_empty_banner = false;
                            let (scene, panel_rect) = poe2_core::reprice::build_reprice_scene(
                                &sheet,
                                &tab_name,
                                idx,
                                pending_tabs.len(),
                                win.client_box,
                                &engine.settings.theme,
                            );
                            if hud.is_none()
                                && hud_retry_after
                                    .is_none_or(|retry_at| Instant::now() >= retry_at)
                            {
                                match CompositionHud::create(
                                    win.client_box,
                                    div_icon_path.as_deref(),
                                ) {
                                    Ok(created) => {
                                        hud = Some(created);
                                        hud_retry_after = None;
                                    }
                                    Err(e) => {
                                        tracing::warn!(error = %e, "HUD create failed for reprice overlay");
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                    }
                                }
                            }
                            if let Some(h) = &mut hud {
                                if let Err(e) = h.draw(&scene) {
                                    tracing::warn!(error = %e, "HUD draw failed for reprice overlay");
                                    hud = None;
                                    hud_visible = false;
                                    reprice_tab_name = None;
                                    reprice_empty_banner = false;
                                    reprice_panel_rect = None;
                                    hud_retry_after =
                                        Some(Instant::now() + Duration::from_millis(500));
                                } else {
                                    hud_visible = true;
                                    reprice_tab_name = Some(tab_name.clone());
                                    reprice_panel_rect = Some(panel_rect);
                                    if let Ok(mut snap) = web_snap.lock() {
                                        snap.hud_visible = true;
                                    }
                                    tracing::info!(
                                        tab = %tab_name,
                                        pending_tabs = pending_tabs.len(),
                                        labels = scene.labels.len(),
                                        "drew Merchant Reprice HUD overlay (F6)"
                                    );
                                }
                            }
                        } else {
                            clear_reason = Some("reprice_cycle_off");
                        }
                    }
                }
                HotkeyAction::CycleCraftStashOverlay
                    if poe_in_front && enabled =>
                {
                    reprice_tab_name = None;
                    reprice_empty_banner = false;
                    reprice_panel_rect = None;
                    active_unveil_exempt_rects.clear();
                    let Some(ref win) = current_win else {
                        tracing::warn!("F7 Craft Stash overlay skipped: PoE2 window unavailable");
                        continue;
                    };
                    if !win.visible_unobstructed {
                        tracing::info!(
                            "F7 Craft Stash overlay skipped: PoE2 window obstructed or minimized"
                        );
                        continue;
                    }
                    let Some(sheet) =
                        poe2_core::craft_stash::load_craft_stash_sheet(&state_dir, &league)
                    else {
                        tracing::warn!(
                            league = %league,
                            path = %poe2_merchant::craft_stash_sheet_path(&state_dir, &league).display(),
                            "F7 Craft Stash overlay skipped: craft_stash_sheet.json missing or unreadable"
                        );
                        continue;
                    };
                    let tabs = sheet.ordered_tabs();
                    if tabs.is_empty() {
                        tracing::info!(
                            league = %league,
                            "F7 Craft Stash overlay skipped: craft_stash_sheet.json has 0 tabs"
                        );
                        clear_reason = Some("craft_stash_empty");
                    } else {
                        let next_idx = match craft_stash_tab_idx {
                            None => Some(0),
                            Some(i) if i + 1 < tabs.len() => Some(i + 1),
                            Some(_) => None,
                        };
                        if let Some(idx) = next_idx {
                            let tab_name = &tabs[idx];
                            let (scene, panel_rect) =
                                poe2_core::craft_stash::build_craft_stash_overlay_frame_with_min_gain(
                                    &sheet,
                                    tab_name,
                                    idx,
                                    tabs.len(),
                                    win.client_box,
                                    &engine.settings.theme,
                                    engine
                                        .settings
                                        .craft_stash_min_gain_div
                                        .max(engine.settings.min_craft_net_div),
                                );
                            if hud.is_none()
                                && hud_retry_after
                                    .is_none_or(|retry_at| Instant::now() >= retry_at)
                            {
                                match CompositionHud::create(
                                    win.client_box,
                                    div_icon_path.as_deref(),
                                ) {
                                    Ok(created) => {
                                        hud = Some(created);
                                        hud_retry_after = None;
                                    }
                                    Err(e) => {
                                        tracing::warn!(error = %e, "HUD create failed for craft stash overlay");
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                    }
                                }
                            }
                            if let Some(h) = &mut hud {
                                if let Err(e) = h.draw(&scene) {
                                    tracing::warn!(error = %e, "HUD draw failed for craft stash overlay");
                                    hud = None;
                                    hud_visible = false;
                                    craft_stash_tab_idx = None;
                                    craft_stash_panel_rect = None;
                                    hud_retry_after =
                                        Some(Instant::now() + Duration::from_millis(500));
                                } else {
                                    hud_visible = true;
                                    craft_stash_tab_idx = Some(idx);
                                    craft_stash_panel_rect = Some(panel_rect);
                                    if let Ok(mut snap) = web_snap.lock() {
                                        snap.hud_visible = true;
                                    }
                                    tracing::info!(
                                        tab = %tab_name,
                                        labels = scene.labels.len(),
                                        "drew Craft Stash HUD overlay (F7)"
                                    );
                                }
                            }
                        } else {
                            tracing::info!("F7 Craft Stash overlay cycled off");
                            clear_reason = Some("craft_stash_cycle_off");
                        }
                    }
                }
                HotkeyAction::CopyItemObserved { x, y } if poe_in_front => {
                    // Snapshot OS clipboard sequence counter (0 lock contention); poll it every 2ms
                    // so we read the clipboard strictly ONCE the instant PoE2 finishes writing (~4–10ms).
                    pending_ctrl_c = Some((Instant::now(), clipboard_sequence_number(), x, y));
                }
                HotkeyAction::EquipClipboardItem { x, y }
                    if poe_in_front && enabled && engine.settings.enable_ctrl_c_sim =>
                {
                    // Strictly 1 clipboard read on manual Ctrl+V: only triggers when clipboard
                    // holds a valid PoE2 gear item (never interferes with pasting whispers/regexes).
                    if let Some(txt) = read_clipboard_text()
                        && let Some(item) = parse_clipboard_item(&txt)
                    {
                        let slots = poe2_core::pob2_bridge::candidate_slots_for_item_class(
                            &item.item_class,
                        );
                        if !slots.is_empty() {
                            let target_slot = last_item_sim
                                .as_ref()
                                .filter(|sim| sim.raw_item_text == txt)
                                .map(|sim| sim.card.slot.clone())
                                .unwrap_or_else(|| slots[0].to_string());
                            let _ = build_req_tx.send(crate::build_worker::BuildReq::EquipItem {
                                slot: target_slot,
                                item_text: txt,
                                cursor: Some((x, y)),
                            });
                        }
                    }
                }
                HotkeyAction::EscapeObserved
                    if poe_in_front
                        && (hud_visible
                            || engine.has_active_scene()
                            || pending_craft_hud.is_some()
                            || pending_ctrl_c.is_some()) =>
                {
                    clear_reason = Some("escape");
                }
                HotkeyAction::MovementObserved
                    if poe_in_front
                        && (hud_visible
                            || engine.has_active_scene()
                            || pending_craft_hud.is_some()
                            || pending_ctrl_c.is_some()) =>
                {
                    clear_reason = Some("movement");
                }
                HotkeyAction::LeftClickObserved { x, y }
                    if poe_in_front
                        && (hud_visible || engine.has_active_scene())
                        && !engine.point_in_active_panels(x, y)
                        && !reprice_panel_rect.is_some_and(|r| r.holds(x, y))
                        && !craft_stash_panel_rect.is_some_and(|r| r.holds(x, y))
                        && !active_unveil_exempt_rects.iter().any(|r| r.holds(x, y)) =>
                {
                    clear_reason = Some("click_outside");
                }
                _ => {}
            }
        }

        // Immediately clear HUD on Alt-Tab / window occluded unless user opted into
        // multi-monitor Alt+Tab persistence (`keep_overlay_visible_when_unfocused`).
        // Note: PoE2 exit/minimize still clears immediately via `current_win == None` above,
        // and Esc / movement / zone change still clear immediately regardless of this setting.
        if let Some(ref win) = current_win
            && should_clear_hud_for_focus_loss(
                win.visible_unobstructed,
                engine.settings.keep_overlay_visible_when_unfocused,
            )
            && (hud_visible
                || engine.has_active_scene()
                || pending_craft_hud.is_some()
                || pending_ctrl_c.is_some())
        {
            clear_reason = Some("unobstructed");
        }

        // Independently tail Client.txt every 500ms (local log file — no screen capture)
        if last_log_poll.elapsed() >= Duration::from_millis(500) {
            last_log_poll = Instant::now();
            let prev_trades_logged = engine.trades_logged_count;
            if engine.poll_client_log(None)
                && (hud_visible
                    || engine.has_active_scene()
                    || pending_craft_hud.is_some()
                    || pending_ctrl_c.is_some())
            {
                clear_reason = Some("zone_change");
            }
            if engine.trades_logged_count != prev_trades_logged
                && let Ok(mut snap) = web_snap.lock()
            {
                snap.trades_seq = snap.trades_seq.wrapping_add(1);
                snap.trades_status = Some("Logged new confirmed trade from Client.txt".into());
            }
        }

        if let Some(reason) = clear_reason {
            if let Some(h) = &mut hud {
                h.clear();
            }
            if hud_visible {
                hud_visible = false;
                tracing::info!(reason, "cleared HUD scene");
                if let Ok(mut snap) = web_snap.lock() {
                    snap.hud_visible = false;
                }
            }
            engine.clear_active_stash();
            pending_craft_hud = None;
            active_ctrl_c_hud = None;
            active_unique_req_id = None;
            pending_ctrl_c = None;
            reprice_tab_name = None;
            reprice_empty_banner = false;
            reprice_panel_rect = None;
            craft_stash_tab_idx = None;
            craft_stash_panel_rect = None;
            active_unveil_exempt_rects.clear();
        }

        // Fire single clipboard read as soon as PoE2 updates the OS clipboard sequence counter
        // (typically 4–10ms, falling back after 48ms; strictly 1 clipboard read per manual Ctrl+C).
        if let Some((started, seq_before, cx, cy)) = pending_ctrl_c {
            let seq_changed = {
                let cur_seq = clipboard_sequence_number();
                cur_seq != 0 && cur_seq != seq_before
            };
            let fallback_due = started.elapsed() >= Duration::from_millis(48);
            if seq_changed || fallback_due {
                pending_ctrl_c = None;
                if poe_in_front
                    && let Some(txt) = read_clipboard_text()
                    && is_poe2_clipboard_item(&txt)
                {
                    let trimmed_txt = txt.trim().to_string();
                    let is_craftable = poe2_merchant::is_craftable_clipboard_item(&trimmed_txt);
                    // 0) Pre-filter non-craftable clipboard items (currency, gems, maps, tablets, omens)
                    //    BEFORE queuing SolveText or pending_craft_hud (prevents 500 Hz spin & ghost cards!).
                    if is_craftable {
                        let is_veiled_item = poe2_craft_solver::has_unrevealed_veil(&trimmed_txt);
                        next_craft_req_id = next_craft_req_id.wrapping_add(1).max(1);
                        let req_id = next_craft_req_id;
                        let _ = craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SolveText {
                            req_id,
                            item_text: trimmed_txt.clone(),
                            auto_triggered: true,
                        });

                        // Auto-detect open Well of Souls / Reforging Bench modal on veiled or
                        // pending Forgemark/Bloodmark items (zero capture on non-veiled items and
                        // strictly zero capture in-map!). Falls back silently to normal Craft HUD
                        // card if the modal is not currently open on screen.
                        let mut auto_unveil_drawn = false;
                        if is_veiled_item
                            && enabled
                            && !engine.is_in_map()
                            && let Some(ref win) = current_win
                            && win.visible_unobstructed
                        {
                            let t0 = Instant::now();
                            if let Some(ucard) = capture_and_build_unveil_card(
                                win.client_box,
                                &trimmed_txt,
                                &mut capturer,
                                &ocr,
                                hud.as_ref(),
                                hud_visible,
                                &state_dir,
                                &data_dir,
                                &league,
                                &engine.price_book,
                                &mut poe2db_cache,
                                t0,
                            ) {
                                let view = poe2_core::models::GameView::new(
                                    win.client_box.width,
                                    win.client_box.height,
                                );
                                let uscene = poe2_core::models::HudScene {
                                    screen: win.client_box,
                                    scale: view.scale,
                                    crop_left: view.crop_left,
                                    labels: Vec::new(),
                                    summary_lines: Vec::new(),
                                    summary_anchor: None,
                                    cutouts: Vec::new(),
                                    filter_badges: Vec::new(),
                                    upgrade_card: None,
                                    unveil_card: Some(ucard.clone()),
                                    expedition_card: None,
                                    theme: engine.settings.theme.clone(),
                                };
                                if hud.is_none()
                                    && hud_retry_after
                                        .is_none_or(|retry_at| Instant::now() >= retry_at)
                                {
                                    match CompositionHud::create(
                                        win.client_box,
                                        div_icon_path.as_deref(),
                                    ) {
                                        Ok(created) => {
                                            hud = Some(created);
                                            hud_retry_after = None;
                                        }
                                        Err(e) => {
                                            tracing::warn!(error = %e, "HUD create failed for auto-unveil card");
                                            hud_retry_after =
                                                Some(Instant::now() + Duration::from_millis(500));
                                        }
                                    }
                                }
                                if let Some(h) = &mut hud {
                                    if let Err(e) = h.draw(&uscene) {
                                        tracing::warn!(error = %e, "HUD draw failed for auto-unveil card");
                                        hud = None;
                                        hud_visible = false;
                                        active_unveil_exempt_rects.clear();
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                        if let Ok(mut snap) = web_snap.lock() {
                                            snap.hud_visible = false;
                                        }
                                    } else {
                                        hud_visible = true;
                                        auto_unveil_drawn = true;
                                        reprice_panel_rect = None;
                                        craft_stash_panel_rect = None;
                                        active_unveil_exempt_rects =
                                            compute_unveil_exempt_rects(win.client_box, &ucard)
                                                .to_vec();
                                        let _ = craft_req_tx.send(
                                            crate::craft_lab_worker::CraftLabReq::SetUnveilCard(
                                                Some(ucard.clone()),
                                            ),
                                        );
                                        if let Ok(mut snap) = web_snap.lock() {
                                            snap.hud_visible = true;
                                            if let Some(ref mut cl) = snap.craft_lab {
                                                cl.last_unveil_card = Some(ucard);
                                            }
                                        }
                                        tracing::info!(
                                            ms = t0.elapsed().as_millis() as u64,
                                            "auto-drew Well of Souls / Reforging unveil advisor HUD on Ctrl+C"
                                        );
                                    }
                                }
                            }
                        }

                        if !auto_unveil_drawn && !hud_pob2_upgrade_enabled && enabled {
                            // Default mode: 3-frame progressive Live Craft Solver Direct2D HUD card:
                            // Frame 0 (<15ms): instant local-parse skeleton card with exact mods/tiers/ES!
                            // Frame 1 (~150ms): Stage A ML Estimate preview in-place!
                            // Frame 2 (~250-350ms): full Craft EV + [F9] Live Comps pill in-place!
                            pending_craft_hud = Some((req_id, trimmed_txt.clone(), cx, cy, started));
                            if let Some(ref win) = current_win
                                && win.visible_unobstructed
                            {
                                let poe2db = load_poe2db_cached(
                                    &state_dir,
                                    &data_dir,
                                    &league,
                                    &mut poe2db_cache,
                                );
                                if let Some(frame0_card) = build_v3_instant_loading_hud_card(
                                    &trimmed_txt,
                                    poe2db,
                                    cx,
                                    cy,
                                    started.elapsed().as_millis() as u64,
                                ) {
                                    let mut scene = engine.last_scene.clone().unwrap_or_else(|| {
                                        let view = poe2_core::models::GameView::new(
                                            win.client_box.width,
                                            win.client_box.height,
                                        );
                                        poe2_core::models::HudScene {
                                            screen: win.client_box,
                                            scale: view.scale,
                                            crop_left: view.crop_left,
                                            labels: Vec::new(),
                                            summary_lines: Vec::new(),
                                            summary_anchor: None,
                                            cutouts: Vec::new(),
                                            filter_badges: Vec::new(),
                                            upgrade_card: None,
                                            unveil_card: None,
                                            expedition_card: None,
                                            theme: engine.settings.theme.clone(),
                                        }
                                    });
                                    scene.upgrade_card = Some(frame0_card.clone());
                                    if hud.is_none()
                                        && hud_retry_after
                                            .is_none_or(|retry_at| Instant::now() >= retry_at)
                                    {
                                        match CompositionHud::create(
                                            win.client_box,
                                            div_icon_path.as_deref(),
                                        ) {
                                            Ok(created) => {
                                                hud = Some(created);
                                                hud_retry_after = None;
                                            }
                                            Err(e) => {
                                                tracing::warn!(
                                                    error = %e,
                                                    "HUD create failed for Frame 0 loading card"
                                                );
                                                hud_retry_after = Some(
                                                    Instant::now() + Duration::from_millis(500),
                                                );
                                            }
                                        }
                                    }
                                    if let Some(h) = &mut hud {
                                        if let Err(e) = h.draw(&scene) {
                                            tracing::warn!(
                                                error = %e,
                                                "HUD draw failed for Frame 0 loading card"
                                            );
                                            hud = None;
                                            hud_visible = false;
                                            hud_retry_after = Some(
                                                Instant::now() + Duration::from_millis(500),
                                            );
                                        } else {
                                            hud_visible = true;
                                            active_unveil_exempt_rects.clear();
                                            let f0_ms = started.elapsed().as_millis() as u64;
                                            last_draw_ms = Some(f0_ms);
                                            active_ctrl_c_hud = Some((
                                                trimmed_txt.clone(),
                                                cx,
                                                cy,
                                                false,
                                                frame0_card,
                                            ));
                                            if let Ok(mut snap) = web_snap.lock() {
                                                snap.hud_visible = true;
                                            }
                                            tracing::info!(
                                                req_id,
                                                frame0_ms = f0_ms,
                                                "drew instant Frame 0 Ctrl+C skeleton HUD card"
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    } else if !hud_pob2_upgrade_enabled
                        && enabled
                        && let Some(roll) = poe2_merchant::analyze_unique_rolls(&trimmed_txt)
                    {
                        // Instant (<5ms) Unique price HUD with roll percentile + cached/live roll-filtered Trade2 comps!
                        let cpd = if engine.price_book.chaos_per_div > 0.0 {
                            engine.price_book.chaos_per_div
                        } else {
                            25.0
                        };
                        let epd = if engine.price_book.ex_per_div > 0.0 {
                            engine.price_book.ex_per_div
                        } else {
                            250.0
                        };
                        let ninja_floor_div = engine
                            .price_book
                            .by_name
                            .get(&roll.name)
                            .or_else(|| {
                                engine
                                    .price_book
                                    .by_name
                                    .iter()
                                    .find(|(k, _)| k.eq_ignore_ascii_case(&roll.name))
                                    .map(|(_, v)| v)
                            })
                            .map(|p| p.divine)
                            .filter(|v| v.is_finite() && *v > 0.0);
                        let league_dir = league_state_dir(&state_dir, &league);
                        let cached_lc = poe2_merchant::lookup_cached_unique_high_roll_comps(
                            &trimmed_txt,
                            &league,
                            &league_dir,
                        );
                        let should_fetch_live = cached_lc.is_none()
                            && (roll.is_high_roll || ninja_floor_div.is_none());
                        let unique_card = build_unique_price_hud_card(
                            &roll,
                            ninja_floor_div,
                            cached_lc.as_ref(),
                            should_fetch_live,
                            cpd,
                            cx,
                            cy,
                            started.elapsed().as_millis() as u64,
                        );
                        if let Some(ref win) = current_win
                            && win.visible_unobstructed
                        {
                            let view = poe2_core::models::GameView::new(
                                win.client_box.width,
                                win.client_box.height,
                            );
                            let mut scene = engine.last_scene.clone().unwrap_or_else(|| {
                                poe2_core::models::HudScene {
                                    screen: win.client_box,
                                    scale: view.scale,
                                    crop_left: view.crop_left,
                                    labels: Vec::new(),
                                    summary_lines: Vec::new(),
                                    summary_anchor: None,
                                    cutouts: Vec::new(),
                                    filter_badges: Vec::new(),
                                    upgrade_card: None,
                                    unveil_card: None,
                                    expedition_card: None,
                                    theme: engine.settings.theme.clone(),
                                }
                            });
                            scene.upgrade_card = Some(unique_card);
                            if hud.is_none()
                                && hud_retry_after
                                    .is_none_or(|retry_at| Instant::now() >= retry_at)
                            {
                                match CompositionHud::create(
                                    win.client_box,
                                    div_icon_path.as_deref(),
                                ) {
                                    Ok(created) => {
                                        hud = Some(created);
                                        hud_retry_after = None;
                                    }
                                    Err(e) => {
                                        tracing::warn!(error = %e, "HUD create failed for Unique price card");
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                    }
                                }
                            }
                            if let Some(h) = &mut hud {
                                if let Err(e) = h.draw(&scene) {
                                    tracing::warn!(error = %e, "HUD draw failed for Unique price card");
                                    hud = None;
                                    hud_visible = false;
                                    hud_retry_after =
                                        Some(Instant::now() + Duration::from_millis(500));
                                    if let Ok(mut snap) = web_snap.lock() {
                                        snap.hud_visible = false;
                                    }
                                } else {
                                    hud_visible = true;
                                    active_unveil_exempt_rects.clear();
                                    if let Some(ref uc) = scene.upgrade_card {
                                        active_ctrl_c_hud = Some((
                                            trimmed_txt.clone(),
                                            cx,
                                            cy,
                                            true,
                                            uc.clone(),
                                        ));
                                    }
                                    if let Ok(mut snap) = web_snap.lock() {
                                        snap.hud_visible = true;
                                    }
                                }
                            }
                        }
                        if should_fetch_live {
                            next_unique_req_id = next_unique_req_id.wrapping_add(1).max(1);
                            let req_id = next_unique_req_id;
                            active_unique_req_id = Some(req_id);
                            let tx = unique_comp_tx.clone();
                            let raw_bg = trimmed_txt.clone();
                            let lg_bg = league.clone();
                            let ldir_bg = league_dir;
                            let _ = std::thread::Builder::new()
                                .name("poe2-unique-comps".into())
                                .spawn(move || {
                                    let sid = poe2_win::credential::read_poe_session();
                                    let res = poe2_merchant::fetch_unique_high_roll_comps(
                                        &raw_bg,
                                        &lg_bg,
                                        &ldir_bg,
                                        cpd,
                                        epd,
                                        false,
                                        sid.as_deref(),
                                    )
                                    .ok();
                                    let _ = tx.send((
                                        req_id,
                                        roll,
                                        ninja_floor_div,
                                        res,
                                        cx,
                                        cy,
                                        started,
                                    ));
                                });
                        } else {
                            active_unique_req_id = None;
                        }
                    }

                    if hud_pob2_upgrade_enabled {
                    // Explicit opt-in PoB2 DPS/EHP HUD mode: instant unified price card + PoB2 comparison
                    if let Some(item) = parse_clipboard_item(&trimmed_txt) {
                        if enabled
                            && (engine.settings.enable_ctrl_c_sim || engine.settings.enable_rare_check)
                        {
                            let craft_book = load_craft_prices_cached(
                                &state_dir,
                                &league,
                                &mut craft_price_cache,
                            );
                            let comp_book = load_market_comps_cached(
                                &state_dir,
                                &data_dir,
                                &league,
                                &mut market_comps_cache,
                            );
                            if let Some(price_card) = build_instant_price_card(
                                &item,
                                craft_book,
                                comp_book,
                                cx,
                                cy,
                            ) && let Some(ref win) = current_win
                                && win.visible_unobstructed
                            {
                                let price_outcome = poe2_core::pob2_bridge::ItemSimOutcome {
                                    card: price_card.clone(),
                                    raw_item_text: trimmed_txt.clone(),
                                    item_class: item.item_class.clone(),
                                    rarity: item.rarity.clone(),
                                };
                                if let Ok(mut snap) = web_snap.lock() {
                                    snap.last_item_sim = Some(price_outcome);
                                }
                                let mut scene = engine.last_scene.clone().unwrap_or_else(|| {
                                    let view = poe2_core::models::GameView::new(
                                        win.client_box.width,
                                        win.client_box.height,
                                    );
                                    poe2_core::models::HudScene {
                                        screen: win.client_box,
                                        scale: view.scale,
                                        crop_left: view.crop_left,
                                        labels: Vec::new(),
                                        summary_lines: Vec::new(),
                                        summary_anchor: None,
                                        cutouts: Vec::new(),
                                        filter_badges: Vec::new(),
                                        upgrade_card: None,
                                        unveil_card: None,
                                        expedition_card: None,
                                        theme: engine.settings.theme.clone(),
                                    }
                                });
                                scene.upgrade_card = Some(price_card.clone());
                                if hud.is_none()
                                    && hud_retry_after
                                        .is_none_or(|retry_at| Instant::now() >= retry_at)
                                {
                                    match CompositionHud::create(
                                        win.client_box,
                                        div_icon_path.as_deref(),
                                    ) {
                                        Ok(created) => {
                                            hud = Some(created);
                                            hud_retry_after = None;
                                        }
                                        Err(e) => {
                                            tracing::warn!(error = %e, "HUD create failed for price card");
                                            hud_retry_after =
                                                Some(Instant::now() + Duration::from_millis(500));
                                        }
                                    }
                                }
                                if let Some(h) = &mut hud {
                                    if let Err(e) = h.draw(&scene) {
                                        tracing::warn!(error = %e, "HUD draw failed for price card");
                                        hud = None;
                                        hud_visible = false;
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                    } else {
                                        hud_visible = true;
                                        active_unveil_exempt_rects.clear();
                                        if let Ok(mut snap) = web_snap.lock() {
                                            snap.hud_visible = true;
                                        }
                                        tracing::info!(
                                            slot = %price_card.slot,
                                            headline = ?price_card.price_headline,
                                            "drew instant Ctrl+C unified price card"
                                        );
                                    }
                                }
                            }
                        }
                        if enabled && engine.settings.enable_ctrl_c_sim {
                            let _ = build_req_tx.send(crate::build_worker::BuildReq::CompareClipboard {
                                item_text: trimmed_txt,
                                cursor_x: cx,
                                cursor_y: cy,
                            });
                        }
                    }
                }
            }
            }
        }

        // Drain build/sim/OAuth events from the warm pob2 worker
        while let Ok(ev) = build_evt_rx.try_recv() {
            match ev {
                crate::build_worker::BuildEvt::Pob2ExeDetected(exe) => {
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.pob2_exe_detected = exe;
                    }
                }
                crate::build_worker::BuildEvt::LocalBuilds(builds) => {
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.local_builds = builds;
                    }
                }
                crate::build_worker::BuildEvt::BuildLoaded(build_snap) => {
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.active_build = Some(*build_snap);
                    }
                }
                crate::build_worker::BuildEvt::Status(msg) => {
                    tracing::info!(status = %msg, "build worker status");
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.build_status = Some(msg);
                    }
                }
                crate::build_worker::BuildEvt::OAuthState {
                    connected,
                    username,
                    characters,
                    busy,
                } => {
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.oauth_connected = connected;
                        snap.oauth_username = username;
                        snap.oauth_characters = characters;
                        snap.oauth_busy = busy;
                    }
                }
                crate::build_worker::BuildEvt::ItemSimReady(mut outcome) => {
                    // Attach unified rare price (explicit rules -> kNN fallback) onto PoB2 upgrade card
                    if let Some(item) = parse_clipboard_item(&outcome.raw_item_text) {
                        let craft_book = load_craft_prices_cached(
                            &state_dir,
                            &league,
                            &mut craft_price_cache,
                        );
                        let rules: &[CraftPriceRule] =
                            craft_book.map(|b| b.rules.as_slice()).unwrap_or(&[]);
                        let comps = load_market_comps_cached(
                            &state_dir,
                            &data_dir,
                            &league,
                            &mut market_comps_cache,
                        );
                        if let Some(m) = evaluate_rare_price_unified(&item, rules, comps) {
                            outcome.card.price_headline = Some(m.headline);
                            outcome.card.price_detail = Some(m.detail);
                        }
                    }
                    last_item_sim = Some((*outcome).clone());
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.last_item_sim = Some((*outcome).clone());
                    }
                    if enabled
                        && poe_in_front
                        && let Some(ref win) = current_win
                        && win.visible_unobstructed
                    {
                        let mut scene = engine.last_scene.clone().unwrap_or_else(|| {
                            let view = poe2_core::models::GameView::new(
                                win.client_box.width,
                                win.client_box.height,
                            );
                            poe2_core::models::HudScene {
                                screen: win.client_box,
                                scale: view.scale,
                                crop_left: view.crop_left,
                                labels: Vec::new(),
                                summary_lines: Vec::new(),
                                summary_anchor: None,
                                cutouts: Vec::new(),
                                filter_badges: Vec::new(),
                                upgrade_card: None,
                                unveil_card: None,
                                expedition_card: None,
                                theme: engine.settings.theme.clone(),
                            }
                        });
                        scene.upgrade_card = Some(outcome.card.clone());
                        if hud.is_none() {
                            let ready_to_create = hud_retry_after
                                .is_none_or(|retry_at| Instant::now() >= retry_at);
                            if ready_to_create {
                                match CompositionHud::create(
                                    win.client_box,
                                    div_icon_path.as_deref(),
                                ) {
                                    Ok(created) => {
                                        hud = Some(created);
                                        hud_retry_after = None;
                                    }
                                    Err(e) => {
                                        tracing::warn!(error = %e, "HUD create failed for upgrade card");
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                    }
                                }
                            }
                        }
                        if let Some(h) = &mut hud {
                            if let Err(e) = h.draw(&scene) {
                                tracing::warn!(error = %e, "HUD draw failed for upgrade card");
                                hud = None;
                                hud_visible = false;
                                hud_retry_after = Some(Instant::now() + Duration::from_millis(500));
                            } else {
                                hud_visible = true;
                                active_unveil_exempt_rects.clear();
                                if let Ok(mut snap) = web_snap.lock() {
                                    snap.hud_visible = true;
                                }
                                tracing::info!(
                                    slot = %outcome.card.slot,
                                    verdict = ?outcome.card.verdict,
                                    dps_pct = outcome.card.dps_pct,
                                    ehp_pct = outcome.card.ehp_pct,
                                    ms = outcome.card.elapsed_ms,
                                    "drew Ctrl+C upgrade card"
                                );
                            }
                        }
                    }
                }
            }
        }

        // Expire stale pending_craft_hud only after 15s so even deep 2-open-affix Ring/Amulet
        // solves never silently drop their Ctrl+C Direct2D HUD popup.
        const PENDING_CRAFT_HUD_TIMEOUT_MS: u64 = 15_000;
        if let Some((_, _, _, _, started)) = pending_craft_hud
            && started.elapsed() >= Duration::from_millis(PENDING_CRAFT_HUD_TIMEOUT_MS)
        {
            pending_craft_hud = None;
        }

        // Drain completed background roll-filtered Unique Trade2 comp lookups and live-update HUD
        while let Ok((req_id, roll, ninja_floor_div, lc_opt, cx, cy, started)) =
            unique_comp_rx.try_recv()
        {
            if active_unique_req_id != Some(req_id) {
                continue;
            }
            active_unique_req_id = None;
            if !enabled || !hud_visible {
                continue;
            }
            if let Some(ref win) = current_win
                && (win.visible_unobstructed || engine.settings.keep_overlay_visible_when_unfocused)
            {
                let cpd = if engine.price_book.chaos_per_div > 0.0 {
                    engine.price_book.chaos_per_div
                } else {
                    25.0
                };
                let card = build_unique_price_hud_card(
                    &roll,
                    ninja_floor_div,
                    lc_opt.as_ref(),
                    false,
                    cpd,
                    cx,
                    cy,
                    started.elapsed().as_millis() as u64,
                );
                let view = poe2_core::models::GameView::new(
                    win.client_box.width,
                    win.client_box.height,
                );
                let mut scene = engine.last_scene.clone().unwrap_or_else(|| {
                    poe2_core::models::HudScene {
                        screen: win.client_box,
                        scale: view.scale,
                        crop_left: view.crop_left,
                        labels: Vec::new(),
                        summary_lines: Vec::new(),
                        summary_anchor: None,
                        cutouts: Vec::new(),
                        filter_badges: Vec::new(),
                        upgrade_card: None,
                        unveil_card: None,
                        expedition_card: None,
                        theme: engine.settings.theme.clone(),
                    }
                });
                scene.upgrade_card = Some(card);
                if let Some(h) = &mut hud {
                    let _ = h.draw(&scene);
                }
            }
        }

        // Drain V3 Craft Advisor progressive previews, snapshots & skip events into companion state
        // + draw 2-frame Ctrl+C Craft HUD card (Frame 1: fast Stage A ML preview; Frame 2: full Live Trade2 + craft EV)
        while let Ok(evt) = craft_evt_rx.try_recv() {
            let craft_snap = match evt {
                crate::craft_lab_worker::CraftLabEvt::QuickPreview {
                    req_id,
                    report,
                    raw_text,
                    cpd,
                } => {
                    // Draw Stage A ML preview immediately WITHOUT .take()ing pending_craft_hud so
                    // the final Snapshot upgrades the same visible HUD card seamlessly in place!
                    if let Some((cx, cy, ctrl_c_started)) = pending_craft_hud
                        .as_ref()
                        .filter(|p| p.0 == req_id)
                        .map(|p| (p.2, p.3, p.4))
                        && enabled
                        && poe_in_front
                        && let Some(ref win) = current_win
                        && win.visible_unobstructed
                    {
                        let eff_cpd = if cpd > 0.0 {
                            cpd
                        } else if engine.price_book.chaos_per_div > 0.0 {
                            engine.price_book.chaos_per_div
                        } else {
                            22.5
                        };
                        let eff_epd = if engine.price_book.ex_per_div > 0.0 {
                            engine.price_book.ex_per_div
                        } else {
                            250.0
                        };
                        let poe2db = load_poe2db_cached(
                            &state_dir,
                            &data_dir,
                            &league,
                            &mut poe2db_cache,
                        );
                        let preview_card = build_v3_advisor_hud_card(
                            &report, &raw_text, poe2db, eff_cpd, eff_epd, cx, cy,
                        );
                        let mut scene = engine.last_scene.clone().unwrap_or_else(|| {
                            let view = poe2_core::models::GameView::new(
                                win.client_box.width,
                                win.client_box.height,
                            );
                            poe2_core::models::HudScene {
                                screen: win.client_box,
                                scale: view.scale,
                                crop_left: view.crop_left,
                                labels: Vec::new(),
                                summary_lines: Vec::new(),
                                summary_anchor: None,
                                cutouts: Vec::new(),
                                filter_badges: Vec::new(),
                                upgrade_card: None,
                                unveil_card: None,
                                expedition_card: None,
                                theme: engine.settings.theme.clone(),
                            }
                        });
                        scene.upgrade_card = Some(preview_card.clone());
                        if hud.is_none()
                            && hud_retry_after.is_none_or(|retry_at| Instant::now() >= retry_at)
                        {
                            match CompositionHud::create(win.client_box, div_icon_path.as_deref()) {
                                Ok(created) => {
                                    hud = Some(created);
                                    hud_retry_after = None;
                                }
                                Err(e) => {
                                    tracing::warn!(
                                        error = %e,
                                        "HUD create failed for V3 preview card"
                                    );
                                    hud_retry_after =
                                        Some(Instant::now() + Duration::from_millis(500));
                                }
                            }
                        }
                        if let Some(h) = &mut hud {
                            if let Err(e) = h.draw(&scene) {
                                tracing::warn!(
                                    error = %e,
                                    "HUD draw failed for V3 preview card"
                                );
                                hud = None;
                                hud_visible = false;
                                hud_retry_after =
                                    Some(Instant::now() + Duration::from_millis(500));
                            } else {
                                hud_visible = true;
                                active_unveil_exempt_rects.clear();
                                let preview_e2e_ms = ctrl_c_started.elapsed().as_millis() as u64;
                                last_draw_ms = Some(preview_e2e_ms);
                                active_ctrl_c_hud = Some((
                                    raw_text.clone(),
                                    cx,
                                    cy,
                                    false,
                                    preview_card.clone(),
                                ));
                                if let Ok(mut snap) = web_snap.lock() {
                                    snap.hud_visible = true;
                                }
                                tracing::info!(
                                    slot = %preview_card.slot,
                                    headline = ?preview_card.price_headline,
                                    stage_a_ms = preview_card.elapsed_ms,
                                    preview_e2e_ms,
                                    "drew progressive Stage A Ctrl+C V3 preview HUD card"
                                );
                            }
                        }
                    }
                    continue;
                }
                crate::craft_lab_worker::CraftLabEvt::LiveCompsFailed { req_id, reason } => {
                    if pending_craft_hud.as_ref().is_some_and(|p| p.0 == req_id) {
                        pending_craft_hud = None;
                    }
                    if let Some((raw_txt, cx, cy, is_unique, mut card)) = active_ctrl_c_hud.clone()
                    {
                        mark_hud_card_live_comps_failed(&mut card, &reason);
                        if let Some(ref win) = current_win
                            && win.visible_unobstructed
                        {
                            let mut scene = engine.last_scene.clone().unwrap_or_else(|| {
                                let view = poe2_core::models::GameView::new(
                                    win.client_box.width,
                                    win.client_box.height,
                                );
                                poe2_core::models::HudScene {
                                    screen: win.client_box,
                                    scale: view.scale,
                                    crop_left: view.crop_left,
                                    labels: Vec::new(),
                                    summary_lines: Vec::new(),
                                    summary_anchor: None,
                                    cutouts: Vec::new(),
                                    filter_badges: Vec::new(),
                                    upgrade_card: None,
                                    unveil_card: None,
                                    expedition_card: None,
                                    theme: engine.settings.theme.clone(),
                                }
                            });
                            scene.upgrade_card = Some(card.clone());
                            if let Some(h) = &mut hud {
                                let _ = h.draw(&scene);
                            }
                        }
                        active_ctrl_c_hud = Some((raw_txt, cx, cy, is_unique, card));
                    }
                    continue;
                }
                crate::craft_lab_worker::CraftLabEvt::SolveSkipped { req_id } => {
                    if pending_craft_hud.as_ref().is_some_and(|p| p.0 == req_id) {
                        pending_craft_hud = None;
                    }
                    continue;
                }
                crate::craft_lab_worker::CraftLabEvt::Snapshot(s) => s,
            };
            let matches_pending = !craft_snap.solving
                && pending_craft_hud
                    .as_ref()
                    .is_some_and(|p| p.0 == craft_snap.last_req_id);
            let craft_card_to_draw = if matches_pending
                && let Some((_req_id, raw_txt, cx, cy, ctrl_c_started)) = pending_craft_hud.take()
            {
                let cpd = if craft_snap.chaos_per_div > 0.0 {
                    craft_snap.chaos_per_div
                } else if engine.price_book.chaos_per_div > 0.0 {
                    engine.price_book.chaos_per_div
                } else {
                    22.5
                };
                let epd = if craft_snap.ex_per_div > 0.0 {
                    craft_snap.ex_per_div
                } else if engine.price_book.ex_per_div > 0.0 {
                    engine.price_book.ex_per_div
                } else {
                    250.0
                };
                let poe2db = load_poe2db_cached(&state_dir, &data_dir, &league, &mut poe2db_cache);
                if craft_snap.last_raw_text.as_deref() == Some(raw_txt.as_str())
                    && let Some(ref report) = craft_snap.advisor_report
                {
                    let card =
                        build_v3_advisor_hud_card(report, &raw_txt, poe2db, cpd, epd, cx, cy);
                    let parsed = parse_clipboard_item(&raw_txt);
                    let outcome = poe2_core::pob2_bridge::ItemSimOutcome {
                        card: card.clone(),
                        raw_item_text: raw_txt,
                        item_class: parsed
                            .as_ref()
                            .map(|p| p.item_class.clone())
                            .unwrap_or_else(|| report.slot_key.clone()),
                        rarity: parsed
                            .as_ref()
                            .map(|p| p.rarity.clone())
                            .unwrap_or_else(|| {
                                if report.rarity.is_empty() {
                                    "Rare".to_string()
                                } else {
                                    report.rarity.clone()
                                }
                            }),
                    };
                    Some((card, outcome, ctrl_c_started))
                } else if let Some(item) = parse_clipboard_item(&raw_txt) {
                    let craft_book =
                        load_craft_prices_cached(&state_dir, &league, &mut craft_price_cache);
                    let comp_book = load_market_comps_cached(
                        &state_dir,
                        &data_dir,
                        &league,
                        &mut market_comps_cache,
                    );
                    build_instant_price_card(&item, craft_book, comp_book, cx, cy)
                    .map(|card| {
                        let outcome = poe2_core::pob2_bridge::ItemSimOutcome {
                            card: card.clone(),
                            raw_item_text: raw_txt,
                            item_class: item.item_class.clone(),
                            rarity: item.rarity.clone(),
                        };
                        (card, outcome, ctrl_c_started)
                    })
                } else {
                    None
                }
            } else {
                None
            };

            if let Ok(mut snap) = web_snap.lock() {
                snap.craft_lab = Some(*craft_snap);
                if let Some((_, ref outcome, _)) = craft_card_to_draw {
                    snap.last_item_sim = Some(outcome.clone());
                }
            }

            if let Some((craft_card, _outcome, ctrl_c_started)) = craft_card_to_draw
                && enabled
                && poe_in_front
                && let Some(ref win) = current_win
                && win.visible_unobstructed
            {
                let mut scene = engine.last_scene.clone().unwrap_or_else(|| {
                    let view = poe2_core::models::GameView::new(
                        win.client_box.width,
                        win.client_box.height,
                    );
                    poe2_core::models::HudScene {
                        screen: win.client_box,
                        scale: view.scale,
                        crop_left: view.crop_left,
                        labels: Vec::new(),
                        summary_lines: Vec::new(),
                        summary_anchor: None,
                        cutouts: Vec::new(),
                        filter_badges: Vec::new(),
                        upgrade_card: None,
                        unveil_card: None,
                        expedition_card: None,
                        theme: engine.settings.theme.clone(),
                    }
                });
                scene.upgrade_card = Some(craft_card.clone());
                if hud.is_none()
                    && hud_retry_after.is_none_or(|retry_at| Instant::now() >= retry_at)
                {
                    match CompositionHud::create(win.client_box, div_icon_path.as_deref()) {
                        Ok(created) => {
                            hud = Some(created);
                            hud_retry_after = None;
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "HUD create failed for V3 craft advisor card");
                            hud_retry_after =
                                Some(Instant::now() + Duration::from_millis(500));
                        }
                    }
                }
                if let Some(h) = &mut hud {
                    if let Err(e) = h.draw(&scene) {
                        tracing::warn!(error = %e, "HUD draw failed for V3 craft advisor card");
                        hud = None;
                        hud_visible = false;
                        hud_retry_after = Some(Instant::now() + Duration::from_millis(500));
                    } else {
                        hud_visible = true;
                        active_unveil_exempt_rects.clear();
                        let e2e_ms = ctrl_c_started.elapsed().as_millis() as u64;
                        last_draw_ms = Some(e2e_ms);
                        active_ctrl_c_hud = Some((
                            _outcome.raw_item_text.clone(),
                            craft_card.anchor_x,
                            craft_card.anchor_y,
                            false,
                            craft_card.clone(),
                        ));
                        if let Ok(mut snap) = web_snap.lock() {
                            snap.hud_visible = true;
                        }
                        tracing::info!(
                            slot = %craft_card.slot,
                            headline = ?craft_card.price_headline,
                            solve_ms = craft_card.elapsed_ms,
                            e2e_ms,
                            "drew live Ctrl+C V3 Craft Advisor HUD card"
                        );
                    }
                }
            }
        }

        // Sync System Tray tooltip & toggle menu label whenever status changes
        if last_tray_status != Some((enabled, last_seen_win)) {
            last_tray_status = Some((enabled, last_seen_win));
            if let Some(ref tray) = tray_handle {
                tray.update_status(enabled, last_seen_win);
            }
        }

        // Single-capture diagnostic snapshot (Alt+Shift+F or explicit "Capture Now" click)
        if trigger_diag
            && let Some(ref win) = current_win
        {
            let diag_dir = state_dir.join("diag");
            let _ = std::fs::create_dir_all(&diag_dir);
            let png_path = diag_dir.join("latest.png");
            let json_path = diag_dir.join("latest.json");

            if hud_visible
                && let Some(ref h) = hud
            {
                h.set_capture_visible(false);
                std::thread::sleep(Duration::from_millis(25));
            }
            let diag_res = capturer.capture(win.client_box).map(|frame| {
                let _ = poe2_cv::imwrite_bgr_png(&png_path, frame);
                engine.diagnose_frame(frame, &ocr)
            });
            if hud_visible
                && let Some(ref h) = hud
            {
                h.set_capture_visible(true);
            }

            match diag_res {
                Ok(report) => {
                    let payload = serde_json::json!({
                        "window": {
                            "pid": win.pid,
                            "x": win.client_box.x,
                            "y": win.client_box.y,
                            "width": win.client_box.width,
                            "height": win.client_box.height,
                            "in_front": win.in_front,
                            "client_txt": win.client_txt_path(),
                        },
                        "report": report,
                    });
                    if let Ok(s) = serde_json::to_string_pretty(&payload) {
                        let _ = std::fs::write(&json_path, s);
                    }
                    diag_seq += 1;
                    last_snap_sync = Instant::now() - Duration::from_secs(5);
                    tracing::info!(
                        png = ?png_path,
                        stash = ?report.stash_detected.as_ref().map(|w| &w.kind),
                        "saved single-capture diagnostic snapshot"
                    );
                }
                Err(e) => tracing::warn!(error = %e, "diagnose capture failed"),
            }
        }

        // Non-blocking periodic poe.ninja refresh honoring user setting (1..=60 minutes)
        let refresh_mins = u64::from(engine.settings.price_refresh_minutes.clamp(1, 60));
        if last_price_refresh.elapsed() >= Duration::from_secs(refresh_mins * 60) {
            tasks.try_spawn_price_fetch(false, league.clone());
            last_price_refresh = Instant::now();
        }

        // Gentle 15-minute cached background Ange sales refresh while PoE2 is running & signed in
        // (<= 12 calls per 3h, safely below GGG's 15/10800s trade-history 1h-penalty rule).
        if poe_attached
            && last_ange_refresh.elapsed() >= Duration::from_secs(900)
            && !tasks.ange_refresh_in_flight.load(Ordering::Acquire)
        {
            last_ange_refresh = Instant::now();
            if poe2_win::credential::read_poe_session().is_some()
                || (!tasks.ange_manually_signed_out.load(Ordering::Acquire)
                    && poe2_win::poe_login::has_saved_login_profile())
            {
                tasks.spawn_ange_refresh(
                    league.clone(),
                    engine.price_book.ex_per_div,
                    engine.price_book.chaos_per_div,
                    false,
                );
            }
        }

        // Manual `F8` (`HotkeyAction::UnveilScan`):
        // 1. In hideout/town with a veiled PoE2 item in clipboard, scan Well of Souls / Reforging
        //    Bench unveil choices first.
        // 2. Otherwise (no veiled item in clipboard, Unveil modal not open, or inside an Expedition
        //    Logbook/map), fall back cleanly to passive Expedition "Runeshape Combinations" OCR!
        // Strictly manual hotkey — zero background polling.
        if trigger_unveil
            && enabled
            && let Some(ref win) = current_win
            && win.visible_unobstructed
        {
            let t0 = Instant::now();
            let mut f8_unveil_drawn = false;
            if !engine.is_in_map() {
                let clip_raw = read_clipboard_text();
                let last_craft_raw = web_snap
                    .lock()
                    .ok()
                    .and_then(|s| s.craft_lab.as_ref().and_then(|cl| cl.last_raw_text.clone()));
                let item_text_opt =
                    select_f8_unveil_item_text(clip_raw.as_deref(), last_craft_raw.as_deref());
                if let Some(item_text) = item_text_opt
                    && let Some(ucard) = capture_and_build_unveil_card(
                        win.client_box,
                        &item_text,
                        &mut capturer,
                        &ocr,
                        hud.as_ref(),
                        hud_visible,
                        &state_dir,
                        &data_dir,
                        &league,
                        &engine.price_book,
                        &mut poe2db_cache,
                        t0,
                    )
                {
                    let view = poe2_core::models::GameView::new(
                        win.client_box.width,
                        win.client_box.height,
                    );
                    let uscene = poe2_core::models::HudScene {
                        screen: win.client_box,
                        scale: view.scale,
                        crop_left: view.crop_left,
                        labels: Vec::new(),
                        summary_lines: Vec::new(),
                        summary_anchor: None,
                        cutouts: Vec::new(),
                        filter_badges: Vec::new(),
                        upgrade_card: None,
                        unveil_card: Some(ucard.clone()),
                        expedition_card: None,
                        theme: engine.settings.theme.clone(),
                    };
                    if hud.is_none()
                        && hud_retry_after
                            .is_none_or(|retry_at| Instant::now() >= retry_at)
                    {
                        match CompositionHud::create(
                            win.client_box,
                            div_icon_path.as_deref(),
                        ) {
                            Ok(created) => {
                                hud = Some(created);
                                hud_retry_after = None;
                            }
                            Err(e) => {
                                tracing::warn!(error = %e, "HUD create failed for F8 unveil card");
                                hud_retry_after =
                                    Some(Instant::now() + Duration::from_millis(500));
                            }
                        }
                    }
                    if let Some(h) = &mut hud {
                        if let Err(e) = h.draw(&uscene) {
                            tracing::warn!(error = %e, "HUD draw failed for F8 unveil card");
                            hud = None;
                            hud_visible = false;
                            active_unveil_exempt_rects.clear();
                            hud_retry_after = Some(Instant::now() + Duration::from_millis(500));
                            if let Ok(mut snap) = web_snap.lock() {
                                snap.hud_visible = false;
                            }
                        } else {
                            hud_visible = true;
                            f8_unveil_drawn = true;
                            reprice_panel_rect = None;
                            craft_stash_panel_rect = None;
                            active_unveil_exempt_rects =
                                compute_unveil_exempt_rects(win.client_box, &ucard).to_vec();
                            let _ = craft_req_tx.send(
                                crate::craft_lab_worker::CraftLabReq::SetUnveilCard(Some(
                                    ucard.clone(),
                                )),
                            );
                            if let Ok(mut snap) = web_snap.lock() {
                                snap.hud_visible = true;
                                if let Some(ref mut cl) = snap.craft_lab {
                                    cl.last_unveil_card = Some(ucard);
                                }
                            }
                            tracing::info!(
                                ms = t0.elapsed().as_millis() as u64,
                                "drew Well of Souls / Reforging unveil advisor HUD via F8"
                            );
                        }
                    }
                }
            }

            if !f8_unveil_drawn
                && let Some(ecard) = capture_and_build_expedition_card(
                    win.client_box,
                    &mut capturer,
                    &ocr,
                    hud.as_ref(),
                    hud_visible,
                    &engine.price_book,
                    t0,
                )
            {
                let view = poe2_core::models::GameView::new(
                    win.client_box.width,
                    win.client_box.height,
                );
                let escene = poe2_core::models::HudScene {
                    screen: win.client_box,
                    scale: view.scale,
                    crop_left: view.crop_left,
                    labels: Vec::new(),
                    summary_lines: Vec::new(),
                    summary_anchor: None,
                    cutouts: Vec::new(),
                    filter_badges: Vec::new(),
                    upgrade_card: None,
                    unveil_card: None,
                    expedition_card: Some(ecard.clone()),
                    theme: engine.settings.theme.clone(),
                };
                if hud.is_none()
                    && hud_retry_after
                        .is_none_or(|retry_at| Instant::now() >= retry_at)
                {
                    match CompositionHud::create(win.client_box, div_icon_path.as_deref()) {
                        Ok(created) => {
                            hud = Some(created);
                            hud_retry_after = None;
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "HUD create failed for F8 expedition card");
                            hud_retry_after = Some(Instant::now() + Duration::from_millis(500));
                        }
                    }
                }
                if let Some(h) = &mut hud {
                    if let Err(e) = h.draw(&escene) {
                        tracing::warn!(error = %e, "HUD draw failed for F8 expedition card");
                        hud = None;
                        hud_visible = false;
                        active_unveil_exempt_rects.clear();
                        hud_retry_after = Some(Instant::now() + Duration::from_millis(500));
                        if let Ok(mut snap) = web_snap.lock() {
                            snap.hud_visible = false;
                        }
                    } else {
                        hud_visible = true;
                        reprice_panel_rect = None;
                        craft_stash_panel_rect = None;
                        let panel_screen = poe2_core::models::PixelBox::new(
                            win.client_box.x + ecard.panel_box.x,
                            win.client_box.y + ecard.panel_box.y,
                            ecard.panel_box.width,
                            ecard.panel_box.height,
                        )
                        .inflate(40);
                        active_unveil_exempt_rects = vec![panel_screen];
                        if let Ok(mut snap) = web_snap.lock() {
                            snap.hud_visible = true;
                        }
                        tracing::info!(
                            title = %ecard.title,
                            rows = ecard.rows.len(),
                            best_value_div = ecard.best_value_div,
                            ms = t0.elapsed().as_millis() as u64,
                            "drew Expedition Runeshape prices HUD via F8"
                        );
                    }
                }
            }
        }

        // Strictly manual screen scan: runs ONLY once per physical rising-edge press of the
        // configured scan hotkey (default `~`), in full compliance with GGG Developer Policy.
        if trigger_scan
            && enabled
            && let Some(ref win) = current_win
            && win.visible_unobstructed
        {
            let t0 = Instant::now();
            if hud_visible
                && let Some(ref h) = hud
            {
                h.set_capture_visible(false);
                std::thread::sleep(Duration::from_millis(25));
            }
            let captured = capturer.capture(win.client_box);
            if hud_visible
                && let Some(ref h) = hud
            {
                h.set_capture_visible(true);
            }
            match captured {
                Ok(frame) => {
                    if trigger_scan {
                    let scan_outcome = engine.process_manual_scan_at(
                        frame,
                        win.client_box,
                        &ocr,
                        poe2_win::capture::win::cursor_position(),
                    );
                    // Persist rolling per-tab PNG + per-slot JSON under diag/stash_scans/ on a
                    // background thread (zero HUD latency, overwrites per tab -> max 13 files)
                    // so missed slots or new league layouts can always be audited from exact pixels.
                    if let Some(diag) = engine.last_manual_stash_diag.clone() {
                        let scan_dir = state_dir.join("diag").join("stash_scans");
                        let slug: String = diag
                            .kind
                            .chars()
                            .map(|c| {
                                if c.is_ascii_alphanumeric() {
                                    c.to_ascii_lowercase()
                                } else {
                                    '_'
                                }
                            })
                            .collect();
                        let frame_clone = frame.clone();
                        let _ = std::thread::Builder::new()
                            .name("poe2-stash-diag-save".into())
                            .spawn(move || {
                                if std::fs::create_dir_all(&scan_dir).is_ok() {
                                    let _ = poe2_cv::imwrite_bgr_png(
                                        scan_dir.join(format!("{slug}.png")),
                                        &frame_clone,
                                    );
                                    if let Ok(js) = serde_json::to_string_pretty(&diag) {
                                        let _ = std::fs::write(
                                            scan_dir.join(format!("{slug}.json")),
                                            js,
                                        );
                                    }
                                }
                            });
                    }
                    match scan_outcome {
                    FrameOutcome::Draw(scene) => {
                        if hud.is_none() {
                            let ready_to_create = hud_retry_after
                                .is_none_or(|retry_at| Instant::now() >= retry_at);
                            if ready_to_create {
                                match CompositionHud::create(
                                    win.client_box,
                                    div_icon_path.as_deref(),
                                ) {
                                    Ok(created) => {
                                        hud = Some(created);
                                        hud_retry_after = None;
                                    }
                                    Err(e) => {
                                        tracing::warn!(
                                            error = %e,
                                            "HUD create failed; retrying after 500ms backoff"
                                        );
                                        engine.last_scene = None;
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                    }
                                }
                            } else {
                                engine.last_scene = None;
                            }
                        }
                        if let Some(h) = &mut hud {
                            match h.draw(&scene) {
                                Ok(()) => {
                                    let elapsed = t0.elapsed().as_millis() as u64;
                                    last_draw_ms = Some(elapsed);
                                    hud_visible = true;
                                    active_unveil_exempt_rects.clear();
                                    if let Ok(mut snap) = web_snap.lock() {
                                        snap.hud_visible = true;
                                    }
                                    last_snap_sync = Instant::now() - Duration::from_secs(5);
                                    tracing::info!(
                                        ms = elapsed,
                                        labels = scene.labels.len(),
                                        cutouts = scene.cutouts.len(),
                                        summary = ?scene.summary_lines,
                                        "drew HUD scene (manual scan)"
                                    );
                                    if scene.labels.is_empty() && !engine.is_in_map() {
                                        let view = poe2_core::models::GameView::new(
                                            frame.width as i32,
                                            frame.height as i32,
                                        );
                                        let norm = view.normalize(frame);
                                        let top = engine.stash_reader.diagnose_top_scores(&norm, 3);
                                        let top_fmt: Vec<String> = top
                                            .into_iter()
                                            .map(|(k, m, dx, dy, s, b)| {
                                                format!(
                                                    "{k}({m:?},{dx},{dy})={s:.3}/blank={b:.3}"
                                                )
                                            })
                                            .collect();
                                        tracing::info!(
                                            frame_w = frame.width,
                                            frame_h = frame.height,
                                            top_scores = ?top_fmt,
                                            "manual scan detected 0 stash labels"
                                        );
                                    }
                                }
                                Err(e) => {
                                    tracing::warn!(
                                        error = %e,
                                        "HUD draw error; resetting D3D11 overlay with 500ms backoff"
                                    );
                                    hud = None;
                                    hud_visible = false;
                                    engine.clear_active_stash();
                                    hud_retry_after =
                                        Some(Instant::now() + Duration::from_millis(500));
                                }
                            }
                        }
                    }
                    FrameOutcome::Clear => {
                        if let Some(h) = &mut hud {
                            h.clear();
                        }
                        if hud_visible {
                            hud_visible = false;
                            tracing::info!(reason = "manual_scan_empty", "cleared HUD scene");
                            if let Ok(mut snap) = web_snap.lock() {
                                snap.hud_visible = false;
                            }
                        }
                        engine.clear_active_stash();
                        last_snap_sync = Instant::now() - Duration::from_secs(5);
                    }
                    FrameOutcome::Unchanged => {
                        last_snap_sync = Instant::now() - Duration::from_secs(5);
                    }
                    }
                    }
                }
                Err(e) => tracing::warn!(error = %e, "screen capture failed"),
            }
        }

        // Sync companion snapshot ~every 500ms
        if last_snap_sync.elapsed() >= Duration::from_millis(500) {
            last_snap_sync = Instant::now();
            let is_refreshing =
                tasks.price_fetch_in_flight.load(Ordering::Acquire) || tasks.pending_price_fetch.is_some();
            let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
                &state_dir, &league,
            ));
            let cd_secs = poe2_merchant::remaining_cooldown_secs(&rl_path);
            if let Ok(mut snap) = web_snap.lock() {
                snap.league = league.clone();
                snap.ex_per_div = engine.price_book.ex_per_div;
                snap.chaos_per_div = engine.price_book.chaos_per_div;
                snap.price_items = engine.price_book.by_name.len();
                snap.prices_updated_at = engine.price_book.fetched_at;
                snap.prices_refreshing = is_refreshing;
                snap.available_leagues = available_leagues.clone();
                snap.hud_enabled = enabled;
                snap.hud_visible = hud_visible;
                snap.hud_pob2_upgrade_enabled = hud_pob2_upgrade_enabled;
                snap.poe_attached = last_seen_win;
                snap.current_zone = engine.state.current_zone.clone();
                snap.last_draw_ms = last_draw_ms;
                snap.floor_div = engine.settings.floor_value;
                snap.theme = engine.settings.theme.clone();
                snap.settings = engine.settings.clone();
                snap.item_filters = engine.filter_config.clone();
                snap.diag_seq = diag_seq;
                snap.session_div_per_hr = engine.run_tracker.session_div_per_hr();
                snap.state = engine.state.clone();
                snap.history = engine.stash_history.clone();
                snap.trade2_cooldown_secs = cd_secs;
                if cd_secs == 0 {
                    if snap
                        .merchant_status
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains("cooling down"))
                    {
                        snap.merchant_status = None;
                    }
                    if snap
                        .craft_stash_status
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains("cooling down"))
                    {
                        snap.craft_stash_status = None;
                    }
                }
                snap.recent_runs = engine
                    .run_tracker
                    .session_runs
                    .iter()
                    .rev()
                    .take(50)
                    .cloned()
                    .collect();
            }
        }

        let pending_fast = pending_ctrl_c.is_some()
            || pending_craft_hud
                .as_ref()
                .is_some_and(|(_, _, _, _, s)| s.elapsed() < Duration::from_millis(500));
        let sleep_ms = if pending_fast {
            2
        } else if poe_in_front || pending_craft_hud.is_some() {
            8
        } else {
            50
        };
        std::thread::sleep(Duration::from_millis(sleep_ms));
    }
}
