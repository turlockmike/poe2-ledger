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
    capture_and_build_expedition_card, capture_and_build_unveil_card, compute_unveil_exempt_rects,
    select_f8_unveil_item_text,
};
use crate::web::{CompanionSnapshot, WebCmd};
use anyhow::Result;
use poe2_core::engine::{FrameOutcome, OverlayEngine};
use poe2_win::input::read_clipboard_text;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

mod decide;
mod hotkeys;
mod item_copy;
mod overlays;
mod state;
mod sync;
mod worker_events;
pub(crate) mod surface;

use decide::{empty_scene, stash_diag_slug, tick_sleep};
use state::{HudWorker, WorkerConfig};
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

        w.receive_leagues();
        w.apply_price_books();
        w.launch_pending_price_fetch();

        let trigger_diag = match w.drain_commands(&web_rx) {
            crate::worker_commands::DrainOutcome::Continue { trigger_diag } => trigger_diag,
            crate::worker_commands::DrainOutcome::Quit => return Ok(()),
        };

        let mut tick = w.track_window(trigger_diag);

        // Focus-gated hotkeys & zero-capture movement/dismiss observers
        for act in w.keys.poll() {
            w.on_hotkey(act, &mut tick);
        }

        w.check_focus_loss(&mut tick);
        w.poll_client_log(&mut tick);
        w.apply_clear(&tick);

        w.read_copied_item(&tick);

        w.drain_build_events(&tick);

        // Expire stale pending_craft_hud only after 15s so even deep 2-open-affix Ring/Amulet
        // solves never silently drop their Ctrl+C Direct2D HUD popup.
        const PENDING_CRAFT_HUD_TIMEOUT_MS: u64 = 15_000;
        if let Some(ref pending) = w.copy.pending_craft
            && pending.started.elapsed() >= Duration::from_millis(PENDING_CRAFT_HUD_TIMEOUT_MS)
        {
            w.copy.pending_craft = None;
        }

        w.drain_unique_comps(&tick);

        w.drain_craft_events(&tick);

        w.sync_tray(tray_handle.as_ref());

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

        w.refresh_prices_if_due();
        w.refresh_ange_if_due(&tick);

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

        w.publish_snapshot();
        std::thread::sleep(tick_sleep(
            tick.poe_in_front,
            w.copy.pending_copy.is_some(),
            w.copy.pending_craft.as_ref().map(|p| p.started.elapsed()),
        ));
    }
}
