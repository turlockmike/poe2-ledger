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
use poe2_core::rare::{
    CraftPriceRule, build_rare_trade_query, evaluate_pob2_upgrade,
    evaluate_rare_price_unified, parse_clipboard_item,
};
use poe2_core::state::league_state_dir;
use poe2_win::input::{clipboard_sequence_number, read_clipboard_text};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

mod decide;
mod state;
pub(crate) mod surface;

use decide::{
    HotkeyStep, base_scene, clipboard_ready, empty_scene, is_cooldown_notice,
    next_overlay_tab, next_req_id, ninja_floor_div, positive_or, route_hotkey, stash_diag_slug,
    tick_sleep,
};
use state::{
    HudWorker, PendingCopy, PendingCraftCard, ShownItem, Tick, UniqueCompsDone, WorkerConfig,
};
use surface::{Ensured, Shown};

/// `last_snap_sync` value that makes the current tick publish a fresh companion snapshot.
fn resync_now() -> Instant {
    Instant::now() - Duration::from_secs(5)
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_hud_worker(
    mut engine: OverlayEngine,
    data_dir: PathBuf,
    state_dir: PathBuf,
    league: String,
    auto_detect_league: bool,
    available_leagues: Vec<String>,
    pob2_exe: Option<PathBuf>,
    build_xml: Option<PathBuf>,
    web_snap: Arc<Mutex<CompanionSnapshot>>,
    web_rx: mpsc::Receiver<WebCmd>,
    tray_handle: Option<crate::desktop::TrayHandle>,
    shutdown_flag: Arc<AtomicBool>,
    worker_done: Arc<AtomicBool>,
) -> Result<()> {
    use poe2_win::overlay::win::pump_messages;

    let _done_guard = AtomicFlagGuard {
        flag: worker_done,
        value_on_drop: true,
    };

    let mut w = HudWorker::start(
        &mut engine,
        &web_snap,
        WorkerConfig {
            data_dir,
            state_dir,
            league,
            auto_detect_league,
            available_leagues,
            pob2_exe,
            build_xml,
        },
    )?;

    loop {
        if shutdown_flag.load(Ordering::Acquire) {
            tracing::info!("shutting down PoE2 Crafting Bench worker via shutdown flag");
            let _ = w.build_req_tx.send(crate::build_worker::BuildReq::Shutdown);
            let _ = w.craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::Shutdown);
            w.hud.clear();
            w.hud.release();
            return Ok(());
        }

        pump_messages();

        // Receive asynchronously discovered poe.ninja league list
        if let Ok(leagues) = w.leagues_rx.try_recv() {
            w.available_leagues = leagues;
            if let Some(next_league) =
                resolve_live_league(&w.league, &w.available_leagues, w.auto_detect_league)
            {
                let archived = !w.available_leagues.iter().any(|l| l == &w.league);
                tracing::info!(
                    from = %w.league,
                    to = %next_league,
                    archived,
                    "switched active PoE2 league to live poe.ninja league"
                );
                w.league = next_league;
                w.engine.switch_league(w.league.clone());
                let cached = w.tasks.ninja.load_cached_book(&w.league);
                if !cached.by_name.is_empty() {
                    w.engine.apply_price_book(cached);
                }
                let _ = w.craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SetLeague(w.league.clone()));
                let _ = w.craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SetPriceBook(Box::new(
                    w.engine.price_book.clone(),
                )));
                let _ = w.engine.settings.save_atomic(&w.settings_path);
                w.tasks.try_spawn_price_fetch(false, w.league.clone());
                w.last_price_refresh = Instant::now();
            }
            if !w.available_leagues.iter().any(|l| l == &w.league) {
                w.available_leagues.push(w.league.clone());
            }
            w.last_snap_sync = resync_now();
        }

        // Apply fresh price book with automatic repricing of saved stash + inventory
        while let Ok(book) = w.price_rx.try_recv() {
            if w.engine.apply_price_book(book) {
                let _ = w.craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SetPriceBook(Box::new(
                    w.engine.price_book.clone(),
                )));
                tracing::info!(
                    league = %w.engine.price_book.league,
                    items = w.engine.price_book.by_name.len(),
                    stash_total_div = w.engine.state.stash_total_div,
                    "applied price book and repriced saved stash"
                );
                w.last_snap_sync = resync_now();
            }
        }

        // Launch queued price fetch (e.g. after league switch) once previous fetch completes
        if !w.tasks.price_fetch_in_flight.load(Ordering::Acquire)
            && let Some((force, target_lg)) = w.tasks.pending_price_fetch.take()
            && target_lg == w.league
        {
            w.tasks.try_spawn_price_fetch(force, target_lg);
        }

        // Handle commands from Companion UI / System Tray
        let trigger_diag = match crate::worker_commands::drain_web_commands(
            &web_rx,
            crate::worker_commands::WebCmdCtx {
                engine: w.engine,
                league: &mut w.league,
                auto_detect_league: &mut w.auto_detect_league,
                available_leagues: &mut w.available_leagues,
                pob2_exe: &w.pob2_exe,
                build_xml: &w.build_xml,
                settings_path: &w.settings_path,
                ocr: &w.ocr,
                keys: &mut w.keys,
                hud: &mut w.hud,
                enabled: &mut w.enabled,
                last_price_refresh: &mut w.last_price_refresh,
                last_snap_sync: &mut w.last_snap_sync,
                next_craft_req_id: &mut w.copy.next_craft_req_id,
                hud_pob2_upgrade_enabled: &mut w.hud_pob2_upgrade_enabled,
                last_item_sim: &w.last_item_sim,
                build_req_tx: &w.build_req_tx,
                craft_req_tx: &w.craft_req_tx,
                tasks: &mut w.tasks,
            },
        ) {
            crate::worker_commands::DrainOutcome::Continue { trigger_diag } => trigger_diag,
            crate::worker_commands::DrainOutcome::Quit => return Ok(()),
        };

        // Poll cached PoE2 window handle (cheap Win32 check; rescans processes at most every 1.5s)
        let win = w.win_tracker.poll();
        let mut tick = Tick {
            poe_attached: win.is_some(),
            poe_in_front: win.as_ref().is_some_and(|w| w.in_front),
            trigger_diag,
            win,
            ..Default::default()
        };
        w.keys.sync_global_hotkeys(tick.poe_in_front && w.enabled);

        if let Some(ref win) = tick.win {
            if !w.last_seen_win {
                tracing::info!(
                    pid = win.pid,
                    x = win.client_box.x,
                    y = win.client_box.y,
                    w = win.client_box.width,
                    h = win.client_box.height,
                    in_front = win.in_front,
                    "attached to PoE2 window"
                );
                w.last_seen_win = true;
            }
            // Re-attach Client.txt tailer if PoE2 started or switched install paths (e.g. Steam vs Standalone)
            if let Some(p) = win.client_txt_path()
                && w.engine.client_log.as_ref().map(|t| t.path()) != Some(p.as_path())
            {
                let tailer = poe2_core::client_log::ClientLogTailer::new(p.clone());
                if let Some(ref area) = tailer.current_area {
                    w.engine.state.current_zone = Some(area.area_name.clone());
                    tracing::info!(
                        path = ?p,
                        zone = %area.area_name,
                        is_haven = area.is_haven,
                        "attached Client.txt tailer and seeded live zone"
                    );
                } else {
                    tracing::info!(path = ?p, "attached Client.txt tailer");
                }
                w.engine.client_log = Some(tailer);
            }
        } else if w.last_seen_win {
            w.last_seen_win = false;
            w.hud.clear();
            w.hud.visible = false;
            w.engine.last_scene = None;
            w.copy.pending_craft = None;
            w.copy.shown = None;
            w.copy.pending_copy = None;
            w.panels.unveil_exempt_rects.clear();
        }

        // Focus-gated hotkeys & zero-capture movement/dismiss observers
        for act in w.keys.poll() {
            // Read per key: an earlier key in the same poll can change `enabled` or the HUD.
            let step = route_hotkey(act, w.hotkey_gate(&tick), |x, y| w.click_keeps_hud(x, y));
            match step {
                HotkeyStep::ScanScreen => tick.trigger_scan = true,
                HotkeyStep::UnveilScan => tick.trigger_unveil = true,
                HotkeyStep::FetchLiveComps => {
                    if let Some(ShownItem { raw_text: raw_txt, x: cx, y: cy, is_unique, mut card }) = w.copy.shown.clone()
                    {
                        mark_hud_card_fetching_live_comps(&mut card);
                        if let Some(ref win) = tick.win
                            && win.visible_unobstructed
                        {
                            let mut scene = base_scene(w.engine.last_scene.as_ref(), win.client_box, &w.engine.settings.theme);
                            scene.upgrade_card = Some(card.clone());
                            w.hud.redraw(&scene);
                        }
                        w.copy.shown = Some(ShownItem { raw_text: raw_txt.clone(), x: cx, y: cy, is_unique, card });

                        if is_unique {
                            if let Some(roll) = poe2_merchant::analyze_unique_rolls(&raw_txt) {
                                let cpd = positive_or(w.engine.price_book.chaos_per_div, 25.0);
                                let epd = positive_or(w.engine.price_book.ex_per_div, 250.0);
                                let ninja_floor_div = ninja_floor_div(&w.engine.price_book, &roll.name);
                                w.copy.next_unique_req_id = next_req_id(w.copy.next_unique_req_id);
                                let req_id = w.copy.next_unique_req_id;
                                w.copy.active_unique_req_id = Some(req_id);
                                let tx = w.copy.unique_tx.clone();
                                let raw_bg = raw_txt;
                                let lg_bg = w.league.clone();
                                let ldir_bg = league_state_dir(&w.state_dir, &w.league);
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
                                        let _ = tx.send(UniqueCompsDone { req_id, roll, ninja_floor_div, comps: res, x: cx, y: cy, started });
                                    });
                                tracing::info!(req_id, "triggered on-demand F9 Unique Live Trade2 Comps");
                            }
                        } else {
                            w.copy.next_craft_req_id = next_req_id(w.copy.next_craft_req_id);
                            let req_id = w.copy.next_craft_req_id;
                            w.copy.pending_craft =
                                Some(PendingCraftCard {
                                    req_id,
                                    raw_text: raw_txt.clone(),
                                    x: cx,
                                    y: cy,
                                    started: Instant::now(),
                                });
                            let _ = w.craft_req_tx.send(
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
                HotkeyStep::Diagnose => tick.trigger_diag = true,
                HotkeyStep::ToggleOverlay => {
                    w.enabled = !w.enabled;
                    tracing::info!(enabled = w.enabled, "overlay toggled via hotkey");
                    if !w.enabled {
                        tick.clear_reason = Some("toggle_off");
                    }
                    w.last_snap_sync = resync_now();
                }
                HotkeyStep::CheckRareClipboard => {
                    if let Some(txt) = read_clipboard_text()
                        && is_poe2_clipboard_item(&txt)
                    {
                        if poe2_merchant::is_craftable_clipboard_item(&txt) {
                            w.copy.next_craft_req_id = next_req_id(w.copy.next_craft_req_id);
                            let _ = w.craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SolveText {
                                req_id: w.copy.next_craft_req_id,
                                item_text: txt.clone(),
                                auto_triggered: true,
                            });
                        }
                        if let Some(item) = parse_clipboard_item(&txt)
                            && w.engine.settings.enable_rare_check
                            && w.rare_check_in_flight
                                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                                .is_ok()
                        {
                            let trade_bg = Arc::clone(&w.tasks.trade);
                            let lg_bg = w.league.clone();
                            let book_bg = w.engine.price_book.clone();
                            let in_person = w.engine.settings.trade_in_person;
                            let eff_pob2_exe = w.pob2_exe.clone().or_else(|| {
                                w.engine
                                    .settings
                                    .pob2_exe
                                    .as_deref()
                                    .filter(|s| !s.is_empty())
                                    .map(PathBuf::from)
                            });
                            let eff_build_xml = w.build_xml.clone().or_else(|| {
                                w.engine
                                    .settings
                                    .pob2_build_xml
                                    .as_deref()
                                    .filter(|s| !s.is_empty())
                                    .map(PathBuf::from)
                            });
                            let flag_bg = Arc::clone(&w.rare_check_in_flight);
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
                                w.rare_check_in_flight.store(false, Ordering::Release);
                            }
                        }
                    }
                }
                HotkeyStep::CycleRepriceOverlay => {
                    w.panels.craft_stash_tab_idx = None;
                    w.panels.craft_stash_panel_rect = None;
                    w.panels.unveil_exempt_rects.clear();
                    if let Some(ref win) = tick.win
                        && win.visible_unobstructed
                        && let Some(sheet) =
                            poe2_core::reprice::load_reprice_sheet(&w.state_dir, &w.league)
                    {
                        let (pending_tabs, next_target) =
                            next_pending_reprice_tab(&sheet, w.panels.reprice_tab_name.as_deref());
                        if pending_tabs.is_empty() {
                            if w.panels.reprice_empty_banner {
                                tick.clear_reason = Some("reprice_empty_off");
                            } else {
                                let banner_scene = poe2_core::models::HudScene {
                                    summary_lines: vec!["F6 Reprice: Nothing left to reprice".to_string()],
                                    summary_anchor: Some(poe2_core::models::PixelBox::new(28, 88, 320, 40)),
                                    ..empty_scene(win.client_box, &w.engine.settings.theme)
                                };
                                match w.hud.show(win.client_box, &banner_scene, "F6 empty banner") {
                                    Shown::Drawn => {
                                        w.panels.reprice_tab_name = None;
                                        w.panels.reprice_empty_banner = true;
                                        w.panels.reprice_panel_rect = None;
                                        if let Ok(mut snap) = w.web_snap.lock() {
                                            snap.hud_visible = true;
                                        }
                                        tracing::info!("drew F6 banner: Nothing left to reprice");
                                    }
                                    Shown::DrawFailed => {
                                        w.panels.reprice_tab_name = None;
                                        w.panels.reprice_empty_banner = false;
                                        w.panels.reprice_panel_rect = None;
                                        if let Ok(mut snap) = w.web_snap.lock() {
                                            snap.hud_visible = false;
                                        }
                                    }
                                    Shown::NoSurface => {}
                                }
                            }
                        } else if let Some((idx, tab_name)) = next_target {
                            w.panels.reprice_empty_banner = false;
                            let (scene, panel_rect) = poe2_core::reprice::build_reprice_scene(
                                &sheet,
                                &tab_name,
                                idx,
                                pending_tabs.len(),
                                win.client_box,
                                &w.engine.settings.theme,
                            );
                            match w.hud.show(win.client_box, &scene, "reprice overlay") {
                                Shown::Drawn => {
                                    w.panels.reprice_tab_name = Some(tab_name.clone());
                                    w.panels.reprice_panel_rect = Some(panel_rect);
                                    if let Ok(mut snap) = w.web_snap.lock() {
                                        snap.hud_visible = true;
                                    }
                                    tracing::info!(
                                        tab = %tab_name,
                                        pending_tabs = pending_tabs.len(),
                                        labels = scene.labels.len(),
                                        "drew Merchant Reprice HUD overlay (F6)"
                                    );
                                }
                                Shown::DrawFailed => {
                                    w.panels.reprice_tab_name = None;
                                    w.panels.reprice_empty_banner = false;
                                    w.panels.reprice_panel_rect = None;
                                }
                                Shown::NoSurface => {}
                            }
                        } else {
                            tick.clear_reason = Some("reprice_cycle_off");
                        }
                    }
                }
                HotkeyStep::CycleCraftStashOverlay => {
                    w.panels.reprice_tab_name = None;
                    w.panels.reprice_empty_banner = false;
                    w.panels.reprice_panel_rect = None;
                    w.panels.unveil_exempt_rects.clear();
                    let Some(ref win) = tick.win else {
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
                        poe2_core::craft_stash::load_craft_stash_sheet(&w.state_dir, &w.league)
                    else {
                        tracing::warn!(
                            league = %w.league,
                            path = %poe2_merchant::craft_stash_sheet_path(&w.state_dir, &w.league).display(),
                            "F7 Craft Stash overlay skipped: craft_stash_sheet.json missing or unreadable"
                        );
                        continue;
                    };
                    let tabs = sheet.ordered_tabs();
                    if tabs.is_empty() {
                        tracing::info!(
                            league = %w.league,
                            "F7 Craft Stash overlay skipped: craft_stash_sheet.json has 0 tabs"
                        );
                        tick.clear_reason = Some("craft_stash_empty");
                    } else {
                        let next_idx = next_overlay_tab(w.panels.craft_stash_tab_idx, tabs.len());
                        if let Some(idx) = next_idx {
                            let tab_name = &tabs[idx];
                            let (scene, panel_rect) =
                                poe2_core::craft_stash::build_craft_stash_overlay_frame_with_min_gain(
                                    &sheet,
                                    tab_name,
                                    idx,
                                    tabs.len(),
                                    win.client_box,
                                    &w.engine.settings.theme,
                                    w.engine
                                        .settings
                                        .craft_stash_min_gain_div
                                        .max(w.engine.settings.min_craft_net_div),
                                );
                            match w.hud.show(win.client_box, &scene, "craft stash overlay") {
                                Shown::Drawn => {
                                    w.panels.craft_stash_tab_idx = Some(idx);
                                    w.panels.craft_stash_panel_rect = Some(panel_rect);
                                    if let Ok(mut snap) = w.web_snap.lock() {
                                        snap.hud_visible = true;
                                    }
                                    tracing::info!(
                                        tab = %tab_name,
                                        labels = scene.labels.len(),
                                        "drew Craft Stash HUD overlay (F7)"
                                    );
                                }
                                Shown::DrawFailed => {
                                    w.panels.craft_stash_tab_idx = None;
                                    w.panels.craft_stash_panel_rect = None;
                                }
                                Shown::NoSurface => {}
                            }
                        } else {
                            tracing::info!("F7 Craft Stash overlay cycled off");
                            tick.clear_reason = Some("craft_stash_cycle_off");
                        }
                    }
                }
                HotkeyStep::CopyItem { x, y } => {
                    // Snapshot OS clipboard sequence counter (0 lock contention); poll it every 2ms
                    // so we read the clipboard strictly ONCE the instant PoE2 finishes writing (~4–10ms).
                    w.copy.pending_copy = Some(PendingCopy {
                        started: Instant::now(),
                        seq_before: clipboard_sequence_number(),
                        x,
                        y,
                    });
                }
                HotkeyStep::EquipClipboardItem { x, y } => {
                    // Strictly 1 clipboard read on manual Ctrl+V: only triggers when clipboard
                    // holds a valid PoE2 gear item (never interferes with pasting whispers/regexes).
                    if let Some(txt) = read_clipboard_text()
                        && let Some(item) = parse_clipboard_item(&txt)
                    {
                        let slots = poe2_core::pob2_bridge::candidate_slots_for_item_class(
                            &item.item_class,
                        );
                        if !slots.is_empty() {
                            let target_slot = w.last_item_sim
                                .as_ref()
                                .filter(|sim| sim.raw_item_text == txt)
                                .map(|sim| sim.card.slot.clone())
                                .unwrap_or_else(|| slots[0].to_string());
                            let _ = w.build_req_tx.send(crate::build_worker::BuildReq::EquipItem {
                                slot: target_slot,
                                item_text: txt,
                                cursor: Some((x, y)),
                            });
                        }
                    }
                }
                HotkeyStep::Clear(reason) => tick.clear_reason = Some(reason),
                HotkeyStep::Ignore => {}
            }
        }

        // Immediately clear HUD on Alt-Tab / window occluded unless user opted into
        // multi-monitor Alt+Tab persistence (`keep_overlay_visible_when_unfocused`).
        // Note: PoE2 exit/minimize still clears immediately via `current_win == None` above,
        // and Esc / movement / zone change still clear immediately regardless of this setting.
        if let Some(ref win) = tick.win
            && should_clear_hud_for_focus_loss(
                win.visible_unobstructed,
                w.engine.settings.keep_overlay_visible_when_unfocused,
            )
            && w.has_something_to_clear()
        {
            tick.clear_reason = Some("unobstructed");
        }

        // Independently tail Client.txt every 500ms (local log file — no screen capture)
        if w.last_log_poll.elapsed() >= Duration::from_millis(500) {
            w.last_log_poll = Instant::now();
            let prev_trades_logged = w.engine.trades_logged_count;
            if w.engine.poll_client_log(None)
                && w.has_something_to_clear()
            {
                tick.clear_reason = Some("zone_change");
            }
            if w.engine.trades_logged_count != prev_trades_logged
                && let Ok(mut snap) = w.web_snap.lock()
            {
                snap.trades_seq = snap.trades_seq.wrapping_add(1);
                snap.trades_status = Some("Logged new confirmed trade from Client.txt".into());
            }
        }

        if let Some(reason) = tick.clear_reason {
            w.hud.clear();
            if w.hud.visible {
                w.hud.visible = false;
                tracing::info!(reason, "cleared HUD scene");
                if let Ok(mut snap) = w.web_snap.lock() {
                    snap.hud_visible = false;
                }
            }
            w.engine.clear_active_stash();
            w.copy.pending_craft = None;
            w.copy.shown = None;
            w.copy.active_unique_req_id = None;
            w.copy.pending_copy = None;
            w.panels.reprice_tab_name = None;
            w.panels.reprice_empty_banner = false;
            w.panels.reprice_panel_rect = None;
            w.panels.craft_stash_tab_idx = None;
            w.panels.craft_stash_panel_rect = None;
            w.panels.unveil_exempt_rects.clear();
        }

        // Fire single clipboard read as soon as PoE2 updates the OS clipboard sequence counter
        // (typically 4–10ms, falling back after 48ms; strictly 1 clipboard read per manual Ctrl+C).
        if let Some(PendingCopy { started, seq_before, x: cx, y: cy }) = w.copy.pending_copy {
            let cur_seq = clipboard_sequence_number();
            if clipboard_ready(seq_before, cur_seq, started.elapsed()) {
                w.copy.pending_copy = None;
                if tick.poe_in_front
                    && let Some(txt) = read_clipboard_text()
                    && is_poe2_clipboard_item(&txt)
                {
                    let trimmed_txt = txt.trim().to_string();
                    let is_craftable = poe2_merchant::is_craftable_clipboard_item(&trimmed_txt);
                    // 0) Pre-filter non-craftable clipboard items (currency, gems, maps, tablets, omens)
                    //    BEFORE queuing SolveText or pending_craft_hud (prevents 500 Hz spin & ghost cards!).
                    if is_craftable {
                        let is_veiled_item = poe2_craft_solver::has_unrevealed_veil(&trimmed_txt);
                        w.copy.next_craft_req_id = next_req_id(w.copy.next_craft_req_id);
                        let req_id = w.copy.next_craft_req_id;
                        let _ = w.craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SolveText {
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
                            && w.enabled
                            && !w.engine.is_in_map()
                            && let Some(ref win) = tick.win
                            && win.visible_unobstructed
                        {
                            let t0 = Instant::now();
                            if let Some(ucard) = capture_and_build_unveil_card(
                                win.client_box,
                                &trimmed_txt,
                                &mut w.capturer,
                                &w.ocr,
                                w.hud.on_screen(),
                                &w.state_dir,
                                &w.data_dir,
                                &w.league,
                                &w.engine.price_book,
                                &mut w.caches.poe2db,
                                t0,
                            ) {
                                let uscene = poe2_core::models::HudScene {
                                    unveil_card: Some(ucard.clone()),
                                    ..empty_scene(win.client_box, &w.engine.settings.theme)
                                };
                                match w.hud.show(win.client_box, &uscene, "auto-unveil card") {
                                    Shown::Drawn => {
                                        auto_unveil_drawn = true;
                                        w.panels.reprice_panel_rect = None;
                                        w.panels.craft_stash_panel_rect = None;
                                        w.panels.unveil_exempt_rects =
                                            compute_unveil_exempt_rects(win.client_box, &ucard)
                                                .to_vec();
                                        let _ = w.craft_req_tx.send(
                                            crate::craft_lab_worker::CraftLabReq::SetUnveilCard(
                                                Some(ucard.clone()),
                                            ),
                                        );
                                        if let Ok(mut snap) = w.web_snap.lock() {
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
                                    Shown::DrawFailed => {
                                        w.panels.unveil_exempt_rects.clear();
                                        if let Ok(mut snap) = w.web_snap.lock() {
                                            snap.hud_visible = false;
                                        }
                                    }
                                    Shown::NoSurface => {}
                                }
                            }
                        }

                        if !auto_unveil_drawn && !w.hud_pob2_upgrade_enabled && w.enabled {
                            // Default mode: 3-frame progressive Live Craft Solver Direct2D HUD card:
                            // Frame 0 (<15ms): instant local-parse skeleton card with exact mods/tiers/ES!
                            // Frame 1 (~150ms): Stage A ML Estimate preview in-place!
                            // Frame 2 (~250-350ms): full Craft EV + [F9] Live Comps pill in-place!
                            w.copy.pending_craft = Some(PendingCraftCard {
                                req_id,
                                raw_text: trimmed_txt.clone(),
                                x: cx,
                                y: cy,
                                started,
                            });
                            if let Some(ref win) = tick.win
                                && win.visible_unobstructed
                            {
                                let poe2db = load_poe2db_cached(
                                    &w.state_dir,
                                    &w.data_dir,
                                    &w.league,
                                    &mut w.caches.poe2db,
                                );
                                if let Some(frame0_card) = build_v3_instant_loading_hud_card(
                                    &trimmed_txt,
                                    poe2db,
                                    cx,
                                    cy,
                                    started.elapsed().as_millis() as u64,
                                ) {
                                    let mut scene = base_scene(w.engine.last_scene.as_ref(), win.client_box, &w.engine.settings.theme);
                                    scene.upgrade_card = Some(frame0_card.clone());
                                    if w.hud.show(win.client_box, &scene, "Frame 0 loading card") == Shown::Drawn {
                                        w.panels.unveil_exempt_rects.clear();
                                        let f0_ms = started.elapsed().as_millis() as u64;
                                        w.last_draw_ms = Some(f0_ms);
                                        w.copy.shown = Some(ShownItem { raw_text: trimmed_txt.clone(), x: cx, y: cy, is_unique: false, card: frame0_card });
                                        if let Ok(mut snap) = w.web_snap.lock() {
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
                    } else if !w.hud_pob2_upgrade_enabled
                        && w.enabled
                        && let Some(roll) = poe2_merchant::analyze_unique_rolls(&trimmed_txt)
                    {
                        // Instant (<5ms) Unique price HUD with roll percentile + cached/live roll-filtered Trade2 comps!
                        let cpd = positive_or(w.engine.price_book.chaos_per_div, 25.0);
                        let epd = positive_or(w.engine.price_book.ex_per_div, 250.0);
                        let ninja_floor_div = ninja_floor_div(&w.engine.price_book, &roll.name);
                        let league_dir = league_state_dir(&w.state_dir, &w.league);
                        let cached_lc = poe2_merchant::lookup_cached_unique_high_roll_comps(
                            &trimmed_txt,
                            &w.league,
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
                        if let Some(ref win) = tick.win
                            && win.visible_unobstructed
                        {
                            let mut scene = base_scene(w.engine.last_scene.as_ref(), win.client_box, &w.engine.settings.theme);
                            scene.upgrade_card = Some(unique_card);
                            match w.hud.show(win.client_box, &scene, "Unique price card") {
                                Shown::Drawn => {
                                    w.panels.unveil_exempt_rects.clear();
                                    if let Some(ref uc) = scene.upgrade_card {
                                        w.copy.shown = Some(ShownItem { raw_text: trimmed_txt.clone(), x: cx, y: cy, is_unique: true, card: uc.clone() });
                                    }
                                    if let Ok(mut snap) = w.web_snap.lock() {
                                        snap.hud_visible = true;
                                    }
                                }
                                Shown::DrawFailed => {
                                    if let Ok(mut snap) = w.web_snap.lock() {
                                        snap.hud_visible = false;
                                    }
                                }
                                Shown::NoSurface => {}
                            }
                        }
                        if should_fetch_live {
                            w.copy.next_unique_req_id = next_req_id(w.copy.next_unique_req_id);
                            let req_id = w.copy.next_unique_req_id;
                            w.copy.active_unique_req_id = Some(req_id);
                            let tx = w.copy.unique_tx.clone();
                            let raw_bg = trimmed_txt.clone();
                            let lg_bg = w.league.clone();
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
                                    let _ = tx.send(UniqueCompsDone { req_id, roll, ninja_floor_div, comps: res, x: cx, y: cy, started });
                                });
                        } else {
                            w.copy.active_unique_req_id = None;
                        }
                    }

                    if w.hud_pob2_upgrade_enabled {
                    // Explicit opt-in PoB2 DPS/EHP HUD mode: instant unified price card + PoB2 comparison
                    if let Some(item) = parse_clipboard_item(&trimmed_txt) {
                        if w.enabled
                            && (w.engine.settings.enable_ctrl_c_sim || w.engine.settings.enable_rare_check)
                        {
                            let craft_book = load_craft_prices_cached(
                                &w.state_dir,
                                &w.league,
                                &mut w.caches.craft_prices,
                            );
                            let comp_book = load_market_comps_cached(
                                &w.state_dir,
                                &w.data_dir,
                                &w.league,
                                &mut w.caches.market_comps,
                            );
                            if let Some(price_card) = build_instant_price_card(
                                &item,
                                craft_book,
                                comp_book,
                                cx,
                                cy,
                            ) && let Some(ref win) = tick.win
                                && win.visible_unobstructed
                            {
                                let price_outcome = poe2_core::pob2_bridge::ItemSimOutcome {
                                    card: price_card.clone(),
                                    raw_item_text: trimmed_txt.clone(),
                                    item_class: item.item_class.clone(),
                                    rarity: item.rarity.clone(),
                                };
                                if let Ok(mut snap) = w.web_snap.lock() {
                                    snap.last_item_sim = Some(price_outcome);
                                }
                                let mut scene = base_scene(w.engine.last_scene.as_ref(), win.client_box, &w.engine.settings.theme);
                                scene.upgrade_card = Some(price_card.clone());
                                if w.hud.show(win.client_box, &scene, "price card") == Shown::Drawn {
                                    w.panels.unveil_exempt_rects.clear();
                                    if let Ok(mut snap) = w.web_snap.lock() {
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
                        if w.enabled && w.engine.settings.enable_ctrl_c_sim {
                            let _ = w.build_req_tx.send(crate::build_worker::BuildReq::CompareClipboard {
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
        while let Ok(ev) = w.build_evt_rx.try_recv() {
            match ev {
                crate::build_worker::BuildEvt::Pob2ExeDetected(exe) => {
                    if let Ok(mut snap) = w.web_snap.lock() {
                        snap.pob2_exe_detected = exe;
                    }
                }
                crate::build_worker::BuildEvt::LocalBuilds(builds) => {
                    if let Ok(mut snap) = w.web_snap.lock() {
                        snap.local_builds = builds;
                    }
                }
                crate::build_worker::BuildEvt::BuildLoaded(build_snap) => {
                    if let Ok(mut snap) = w.web_snap.lock() {
                        snap.active_build = Some(*build_snap);
                    }
                }
                crate::build_worker::BuildEvt::Status(msg) => {
                    tracing::info!(status = %msg, "build worker status");
                    if let Ok(mut snap) = w.web_snap.lock() {
                        snap.build_status = Some(msg);
                    }
                }
                crate::build_worker::BuildEvt::OAuthState {
                    connected,
                    username,
                    characters,
                    busy,
                } => {
                    if let Ok(mut snap) = w.web_snap.lock() {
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
                            &w.state_dir,
                            &w.league,
                            &mut w.caches.craft_prices,
                        );
                        let rules: &[CraftPriceRule] =
                            craft_book.map(|b| b.rules.as_slice()).unwrap_or(&[]);
                        let comps = load_market_comps_cached(
                            &w.state_dir,
                            &w.data_dir,
                            &w.league,
                            &mut w.caches.market_comps,
                        );
                        if let Some(m) = evaluate_rare_price_unified(&item, rules, comps) {
                            outcome.card.price_headline = Some(m.headline);
                            outcome.card.price_detail = Some(m.detail);
                        }
                    }
                    w.last_item_sim = Some((*outcome).clone());
                    if let Ok(mut snap) = w.web_snap.lock() {
                        snap.last_item_sim = Some((*outcome).clone());
                    }
                    if w.enabled
                        && tick.poe_in_front
                        && let Some(ref win) = tick.win
                        && win.visible_unobstructed
                    {
                        let mut scene = base_scene(w.engine.last_scene.as_ref(), win.client_box, &w.engine.settings.theme);
                        scene.upgrade_card = Some(outcome.card.clone());
                        if w.hud.show(win.client_box, &scene, "upgrade card") == Shown::Drawn {
                            w.panels.unveil_exempt_rects.clear();
                            if let Ok(mut snap) = w.web_snap.lock() {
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

        // Expire stale pending_craft_hud only after 15s so even deep 2-open-affix Ring/Amulet
        // solves never silently drop their Ctrl+C Direct2D HUD popup.
        const PENDING_CRAFT_HUD_TIMEOUT_MS: u64 = 15_000;
        if let Some(ref pending) = w.copy.pending_craft
            && pending.started.elapsed() >= Duration::from_millis(PENDING_CRAFT_HUD_TIMEOUT_MS)
        {
            w.copy.pending_craft = None;
        }

        // Drain completed background roll-filtered Unique Trade2 comp lookups and live-update HUD
        while let Ok(UniqueCompsDone { req_id, roll, ninja_floor_div, comps: lc_opt, x: cx, y: cy, started }) =
            w.copy.unique_rx.try_recv()
        {
            if w.copy.active_unique_req_id != Some(req_id) {
                continue;
            }
            w.copy.active_unique_req_id = None;
            if !w.enabled || !w.hud.visible {
                continue;
            }
            if let Some(ref win) = tick.win
                && (win.visible_unobstructed || w.engine.settings.keep_overlay_visible_when_unfocused)
            {
                let cpd = positive_or(w.engine.price_book.chaos_per_div, 25.0);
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
                let mut scene = base_scene(w.engine.last_scene.as_ref(), win.client_box, &w.engine.settings.theme);
                scene.upgrade_card = Some(card);
                w.hud.redraw(&scene);
            }
        }

        // Drain V3 Craft Advisor progressive previews, snapshots & skip events into companion state
        // + draw 2-frame Ctrl+C Craft HUD card (Frame 1: fast Stage A ML preview; Frame 2: full Live Trade2 + craft EV)
        while let Ok(evt) = w.craft_evt_rx.try_recv() {
            let craft_snap = match evt {
                crate::craft_lab_worker::CraftLabEvt::QuickPreview {
                    req_id,
                    report,
                    raw_text,
                    cpd,
                } => {
                    // Draw Stage A ML preview immediately WITHOUT .take()ing pending_craft_hud so
                    // the final Snapshot upgrades the same visible HUD card seamlessly in place!
                    if let Some((cx, cy, ctrl_c_started)) = w.copy.pending_craft
                        .as_ref()
                        .filter(|p| p.req_id == req_id)
                        .map(|p| (p.x, p.y, p.started))
                        && w.enabled
                        && tick.poe_in_front
                        && let Some(ref win) = tick.win
                        && win.visible_unobstructed
                    {
                        let eff_cpd = positive_or(cpd, positive_or(w.engine.price_book.chaos_per_div, 22.5));
                        let eff_epd = positive_or(w.engine.price_book.ex_per_div, 250.0);
                        let poe2db = load_poe2db_cached(
                            &w.state_dir,
                            &w.data_dir,
                            &w.league,
                            &mut w.caches.poe2db,
                        );
                        let preview_card = build_v3_advisor_hud_card(
                            &report, &raw_text, poe2db, eff_cpd, eff_epd, cx, cy,
                        );
                        let mut scene = base_scene(w.engine.last_scene.as_ref(), win.client_box, &w.engine.settings.theme);
                        scene.upgrade_card = Some(preview_card.clone());
                        if w.hud.show(win.client_box, &scene, "V3 preview card") == Shown::Drawn {
                            w.panels.unveil_exempt_rects.clear();
                            let preview_e2e_ms = ctrl_c_started.elapsed().as_millis() as u64;
                            w.last_draw_ms = Some(preview_e2e_ms);
                            w.copy.shown = Some(ShownItem { raw_text: raw_text.clone(), x: cx, y: cy, is_unique: false, card: preview_card.clone() });
                            if let Ok(mut snap) = w.web_snap.lock() {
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
                    continue;
                }
                crate::craft_lab_worker::CraftLabEvt::LiveCompsFailed { req_id, reason } => {
                    if w.copy.pending_craft.as_ref().is_some_and(|p| p.req_id == req_id) {
                        w.copy.pending_craft = None;
                    }
                    if let Some(ShownItem { raw_text: raw_txt, x: cx, y: cy, is_unique, mut card }) = w.copy.shown.clone()
                    {
                        mark_hud_card_live_comps_failed(&mut card, &reason);
                        if let Some(ref win) = tick.win
                            && win.visible_unobstructed
                        {
                            let mut scene = base_scene(w.engine.last_scene.as_ref(), win.client_box, &w.engine.settings.theme);
                            scene.upgrade_card = Some(card.clone());
                            w.hud.redraw(&scene);
                        }
                        w.copy.shown = Some(ShownItem { raw_text: raw_txt, x: cx, y: cy, is_unique, card });
                    }
                    continue;
                }
                crate::craft_lab_worker::CraftLabEvt::SolveSkipped { req_id } => {
                    if w.copy.pending_craft.as_ref().is_some_and(|p| p.req_id == req_id) {
                        w.copy.pending_craft = None;
                    }
                    continue;
                }
                crate::craft_lab_worker::CraftLabEvt::Snapshot(s) => s,
            };
            let matches_pending = !craft_snap.solving
                && w.copy.pending_craft
                    .as_ref()
                    .is_some_and(|p| p.req_id == craft_snap.last_req_id);
            let craft_card_to_draw = if matches_pending
                && let Some(PendingCraftCard {
                    raw_text: raw_txt,
                    x: cx,
                    y: cy,
                    started: ctrl_c_started,
                    ..
                }) = w.copy.pending_craft.take()
            {
                let cpd = positive_or(craft_snap.chaos_per_div, positive_or(w.engine.price_book.chaos_per_div, 22.5));
                let epd = positive_or(craft_snap.ex_per_div, positive_or(w.engine.price_book.ex_per_div, 250.0));
                let poe2db = load_poe2db_cached(&w.state_dir, &w.data_dir, &w.league, &mut w.caches.poe2db);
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
                        load_craft_prices_cached(&w.state_dir, &w.league, &mut w.caches.craft_prices);
                    let comp_book = load_market_comps_cached(
                        &w.state_dir,
                        &w.data_dir,
                        &w.league,
                        &mut w.caches.market_comps,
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

            if let Ok(mut snap) = w.web_snap.lock() {
                snap.craft_lab = Some(*craft_snap);
                if let Some((_, ref outcome, _)) = craft_card_to_draw {
                    snap.last_item_sim = Some(outcome.clone());
                }
            }

            if let Some((craft_card, _outcome, ctrl_c_started)) = craft_card_to_draw
                && w.enabled
                && tick.poe_in_front
                && let Some(ref win) = tick.win
                && win.visible_unobstructed
            {
                let mut scene = base_scene(w.engine.last_scene.as_ref(), win.client_box, &w.engine.settings.theme);
                scene.upgrade_card = Some(craft_card.clone());
                if w.hud.show(win.client_box, &scene, "V3 craft advisor card") == Shown::Drawn {
                    w.panels.unveil_exempt_rects.clear();
                    let e2e_ms = ctrl_c_started.elapsed().as_millis() as u64;
                    w.last_draw_ms = Some(e2e_ms);
                    w.copy.shown = Some(ShownItem { raw_text: _outcome.raw_item_text.clone(), x: craft_card.anchor_x, y: craft_card.anchor_y, is_unique: false, card: craft_card.clone() });
                    if let Ok(mut snap) = w.web_snap.lock() {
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

        // Sync System Tray tooltip & toggle menu label whenever status changes
        if w.last_tray_status != Some((w.enabled, w.last_seen_win)) {
            w.last_tray_status = Some((w.enabled, w.last_seen_win));
            if let Some(ref tray) = tray_handle {
                tray.update_status(w.enabled, w.last_seen_win);
            }
        }

        // Single-capture diagnostic snapshot (Alt+Shift+F or explicit "Capture Now" click)
        if tick.trigger_diag
            && let Some(ref win) = tick.win
        {
            let diag_dir = w.state_dir.join("diag");
            let _ = std::fs::create_dir_all(&diag_dir);
            let png_path = diag_dir.join("latest.png");
            let json_path = diag_dir.join("latest.json");

            if let Some(h) = w.hud.on_screen() {
                h.set_capture_visible(false);
                std::thread::sleep(Duration::from_millis(25));
            }
            let diag_res = w.capturer.capture(win.client_box).map(|frame| {
                let _ = poe2_cv::imwrite_bgr_png(&png_path, frame);
                w.engine.diagnose_frame(frame, &w.ocr)
            });
            if let Some(h) = w.hud.on_screen() {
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
                    w.diag_seq += 1;
                    w.last_snap_sync = resync_now();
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
        let refresh_mins = u64::from(w.engine.settings.price_refresh_minutes.clamp(1, 60));
        if w.last_price_refresh.elapsed() >= Duration::from_secs(refresh_mins * 60) {
            w.tasks.try_spawn_price_fetch(false, w.league.clone());
            w.last_price_refresh = Instant::now();
        }

        // Gentle 15-minute cached background Ange sales refresh while PoE2 is running & signed in
        // (<= 12 calls per 3h, safely below GGG's 15/10800s trade-history 1h-penalty rule).
        if tick.poe_attached
            && w.last_ange_refresh.elapsed() >= Duration::from_secs(900)
            && !w.tasks.ange_refresh_in_flight.load(Ordering::Acquire)
        {
            w.last_ange_refresh = Instant::now();
            if poe2_win::credential::read_poe_session().is_some()
                || (!w.tasks.ange_manually_signed_out.load(Ordering::Acquire)
                    && poe2_win::poe_login::has_saved_login_profile())
            {
                w.tasks.spawn_ange_refresh(
                    w.league.clone(),
                    w.engine.price_book.ex_per_div,
                    w.engine.price_book.chaos_per_div,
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
        if tick.trigger_unveil
            && w.enabled
            && let Some(ref win) = tick.win
            && win.visible_unobstructed
        {
            let t0 = Instant::now();
            let mut f8_unveil_drawn = false;
            if !w.engine.is_in_map() {
                let clip_raw = read_clipboard_text();
                let last_craft_raw = w.web_snap
                    .lock()
                    .ok()
                    .and_then(|s| s.craft_lab.as_ref().and_then(|cl| cl.last_raw_text.clone()));
                let item_text_opt =
                    select_f8_unveil_item_text(clip_raw.as_deref(), last_craft_raw.as_deref());
                if let Some(item_text) = item_text_opt
                    && let Some(ucard) = capture_and_build_unveil_card(
                        win.client_box,
                        &item_text,
                        &mut w.capturer,
                        &w.ocr,
                        w.hud.on_screen(),
                        &w.state_dir,
                        &w.data_dir,
                        &w.league,
                        &w.engine.price_book,
                        &mut w.caches.poe2db,
                        t0,
                    )
                {
                    let uscene = poe2_core::models::HudScene {
                        unveil_card: Some(ucard.clone()),
                        ..empty_scene(win.client_box, &w.engine.settings.theme)
                    };
                    match w.hud.show(win.client_box, &uscene, "F8 unveil card") {
                        Shown::Drawn => {
                            f8_unveil_drawn = true;
                            w.panels.reprice_panel_rect = None;
                            w.panels.craft_stash_panel_rect = None;
                            w.panels.unveil_exempt_rects =
                                compute_unveil_exempt_rects(win.client_box, &ucard).to_vec();
                            let _ = w.craft_req_tx.send(
                                crate::craft_lab_worker::CraftLabReq::SetUnveilCard(Some(
                                    ucard.clone(),
                                )),
                            );
                            if let Ok(mut snap) = w.web_snap.lock() {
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
                        Shown::DrawFailed => {
                            w.panels.unveil_exempt_rects.clear();
                            if let Ok(mut snap) = w.web_snap.lock() {
                                snap.hud_visible = false;
                            }
                        }
                        Shown::NoSurface => {}
                    }
                }
            }

            if !f8_unveil_drawn
                && let Some(ecard) = capture_and_build_expedition_card(
                    win.client_box,
                    &mut w.capturer,
                    &w.ocr,
                    w.hud.on_screen(),
                    &w.engine.price_book,
                    t0,
                )
            {
                let escene = poe2_core::models::HudScene {
                    expedition_card: Some(ecard.clone()),
                    ..empty_scene(win.client_box, &w.engine.settings.theme)
                };
                match w.hud.show(win.client_box, &escene, "F8 expedition card") {
                    Shown::Drawn => {
                        w.panels.reprice_panel_rect = None;
                        w.panels.craft_stash_panel_rect = None;
                        let panel_screen = poe2_core::models::PixelBox::new(
                            win.client_box.x + ecard.panel_box.x,
                            win.client_box.y + ecard.panel_box.y,
                            ecard.panel_box.width,
                            ecard.panel_box.height,
                        )
                        .inflate(40);
                        w.panels.unveil_exempt_rects = vec![panel_screen];
                        if let Ok(mut snap) = w.web_snap.lock() {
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
                    Shown::DrawFailed => {
                        w.panels.unveil_exempt_rects.clear();
                        if let Ok(mut snap) = w.web_snap.lock() {
                            snap.hud_visible = false;
                        }
                    }
                    Shown::NoSurface => {}
                }
            }
        }

        // Strictly manual screen scan: runs ONLY once per physical rising-edge press of the
        // configured scan hotkey (default `~`), in full compliance with GGG Developer Policy.
        if tick.trigger_scan
            && w.enabled
            && let Some(ref win) = tick.win
            && win.visible_unobstructed
        {
            let t0 = Instant::now();
            if let Some(h) = w.hud.on_screen() {
                h.set_capture_visible(false);
                std::thread::sleep(Duration::from_millis(25));
            }
            let captured = w.capturer.capture(win.client_box);
            if let Some(h) = w.hud.on_screen() {
                h.set_capture_visible(true);
            }
            match captured {
                Ok(frame) => {
                    if tick.trigger_scan {
                    let scan_outcome = w.engine.process_manual_scan_at(
                        frame,
                        win.client_box,
                        &w.ocr,
                        poe2_win::capture::win::cursor_position(),
                    );
                    // Persist rolling per-tab PNG + per-slot JSON under diag/stash_scans/ on a
                    // background thread (zero HUD latency, overwrites per tab -> max 13 files)
                    // so missed slots or new league layouts can always be audited from exact pixels.
                    if let Some(diag) = w.engine.last_manual_stash_diag.clone() {
                        let scan_dir = w.state_dir.join("diag").join("stash_scans");
                        let slug = stash_diag_slug(&diag.kind);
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
                        match w.hud.ensure(win.client_box) {
                            Ensured::Ready => {}
                            Ensured::Failed(e) => {
                                tracing::warn!(
                                    error = %e,
                                    "HUD create failed; retrying after 500ms backoff"
                                );
                                w.engine.last_scene = None;
                            }
                            Ensured::Backoff => w.engine.last_scene = None,
                        }
                        if let Some(drawn) = w.hud.draw(&scene) {
                            match drawn {
                                Ok(()) => {
                                    let elapsed = t0.elapsed().as_millis() as u64;
                                    w.last_draw_ms = Some(elapsed);
                                    w.panels.unveil_exempt_rects.clear();
                                    if let Ok(mut snap) = w.web_snap.lock() {
                                        snap.hud_visible = true;
                                    }
                                    w.last_snap_sync = resync_now();
                                    tracing::info!(
                                        ms = elapsed,
                                        labels = scene.labels.len(),
                                        cutouts = scene.cutouts.len(),
                                        summary = ?scene.summary_lines,
                                        "drew HUD scene (manual scan)"
                                    );
                                    if scene.labels.is_empty() && !w.engine.is_in_map() {
                                        let view = poe2_core::models::GameView::new(
                                            frame.width as i32,
                                            frame.height as i32,
                                        );
                                        let norm = view.normalize(frame);
                                        let top = w.engine.stash_reader.diagnose_top_scores(&norm, 3);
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
                                    w.engine.clear_active_stash();
                                }
                            }
                        }
                    }
                    FrameOutcome::Clear => {
                        w.hud.clear();
                        if w.hud.visible {
                            w.hud.visible = false;
                            tracing::info!(reason = "manual_scan_empty", "cleared HUD scene");
                            if let Ok(mut snap) = w.web_snap.lock() {
                                snap.hud_visible = false;
                            }
                        }
                        w.engine.clear_active_stash();
                        w.last_snap_sync = resync_now();
                    }
                    FrameOutcome::Unchanged => {
                        w.last_snap_sync = resync_now();
                    }
                    }
                    }
                }
                Err(e) => tracing::warn!(error = %e, "screen capture failed"),
            }
        }

        // Sync companion snapshot ~every 500ms
        if w.last_snap_sync.elapsed() >= Duration::from_millis(500) {
            w.last_snap_sync = Instant::now();
            let is_refreshing =
                w.tasks.price_fetch_in_flight.load(Ordering::Acquire) || w.tasks.pending_price_fetch.is_some();
            let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
                &w.state_dir, &w.league,
            ));
            let cd_secs = poe2_merchant::remaining_cooldown_secs(&rl_path);
            if let Ok(mut snap) = w.web_snap.lock() {
                snap.league = w.league.clone();
                snap.ex_per_div = w.engine.price_book.ex_per_div;
                snap.chaos_per_div = w.engine.price_book.chaos_per_div;
                snap.price_items = w.engine.price_book.by_name.len();
                snap.prices_updated_at = w.engine.price_book.fetched_at;
                snap.prices_refreshing = is_refreshing;
                snap.available_leagues = w.available_leagues.clone();
                snap.hud_enabled = w.enabled;
                snap.hud_visible = w.hud.visible;
                snap.hud_pob2_upgrade_enabled = w.hud_pob2_upgrade_enabled;
                snap.poe_attached = w.last_seen_win;
                snap.current_zone = w.engine.state.current_zone.clone();
                snap.last_draw_ms = w.last_draw_ms;
                snap.floor_div = w.engine.settings.floor_value;
                snap.theme = w.engine.settings.theme.clone();
                snap.settings = w.engine.settings.clone();
                snap.item_filters = w.engine.filter_config.clone();
                snap.diag_seq = w.diag_seq;
                snap.session_div_per_hr = w.engine.run_tracker.session_div_per_hr();
                snap.state = w.engine.state.clone();
                snap.history = w.engine.stash_history.clone();
                snap.trade2_cooldown_secs = cd_secs;
                if cd_secs == 0 {
                    if is_cooldown_notice(snap.merchant_status.as_deref())
                    {
                        snap.merchant_status = None;
                    }
                    if is_cooldown_notice(snap.craft_stash_status.as_deref())
                    {
                        snap.craft_stash_status = None;
                    }
                }
                snap.recent_runs = w.engine
                    .run_tracker
                    .session_runs
                    .iter()
                    .rev()
                    .take(50)
                    .cloned()
                    .collect();
            }
        }

        std::thread::sleep(tick_sleep(
            tick.poe_in_front,
            w.copy.pending_copy.is_some(),
            w.copy.pending_craft.as_ref().map(|p| p.started.elapsed()),
        ));
    }
}
