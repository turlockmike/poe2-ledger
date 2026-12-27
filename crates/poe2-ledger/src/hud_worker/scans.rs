//! The manual screen reads: `~` scan, `F8` unveil / Expedition scan, and diagnostics capture.

use super::decide::{empty_scene, stash_diag_slug};
use super::resync_now;
use super::state::{HudWorker, Tick};
use super::surface::{Ensured, Shown};
use crate::hud_cards::{
    capture_and_build_expedition_card, capture_and_build_unveil_card, compute_unveil_exempt_rects,
    select_f8_unveil_item_text,
};
use poe2_core::engine::{FrameOutcome, OverlayEngine, StashScanDiag};
use poe2_cv::ImageBgr;
use poe2_win::capture::GameWindowInfo;
use poe2_win::input::read_clipboard_text;
use std::path::Path;
use std::time::{Duration, Instant};

impl HudWorker<'_> {
    pub(super) fn capture_diagnostics(&mut self, tick: &Tick) {
        // Single-capture diagnostic snapshot (Alt+Shift+F or explicit "Capture Now" click)
        if tick.trigger_diag
            && let Some(ref win) = tick.win
        {
            let diag_dir = self.state_dir.join("diag");
            let _ = std::fs::create_dir_all(&diag_dir);
            let png_path = diag_dir.join("latest.png");
            let json_path = diag_dir.join("latest.json");

            if let Some(h) = self.hud.on_screen() {
                h.set_capture_visible(false);
                std::thread::sleep(Duration::from_millis(25));
            }
            let diag_res = self.capturer.capture(win.client_box).map(|frame| {
                let _ = poe2_cv::imwrite_bgr_png(&png_path, frame);
                self.engine.diagnose_frame(frame, &self.ocr)
            });
            if let Some(h) = self.hud.on_screen() {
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
                    self.diag_seq += 1;
                    self.last_snap_sync = resync_now();
                    tracing::info!(
                        png = ?png_path,
                        stash = ?report.stash_detected.as_ref().map(|w| &w.kind),
                        "saved single-capture diagnostic snapshot"
                    );
                }
                Err(e) => tracing::warn!(error = %e, "diagnose capture failed"),
            }
        }
    }

    pub(super) fn run_unveil_scan(&mut self, tick: &Tick) {
        // Manual `F8` (`HotkeyAction::UnveilScan`):
        // 1. In hideout/town with a veiled PoE2 item in clipboard, scan Well of Souls / Reforging
        //    Bench unveil choices first.
        // 2. Otherwise (no veiled item in clipboard, Unveil modal not open, or inside an Expedition
        //    Logbook/map), fall back cleanly to passive Expedition "Runeshape Combinations" OCR!
        // Strictly manual hotkey — zero background polling.
        if tick.trigger_unveil
            && self.enabled
            && let Some(ref win) = tick.win
            && win.visible_unobstructed
        {
            let t0 = Instant::now();
            let f8_unveil_drawn = !self.engine.is_in_map() && self.try_f8_unveil(win, t0);
            if !f8_unveil_drawn {
                self.show_expedition_prices(win, t0);
            }
        }
    }

    fn try_f8_unveil(&mut self, win: &GameWindowInfo, t0: Instant) -> bool {
        let mut f8_unveil_drawn = false;
        let clip_raw = read_clipboard_text();
        let last_craft_raw = self
            .web_snap
            .lock()
            .ok()
            .and_then(|s| s.craft_lab.as_ref().and_then(|cl| cl.last_raw_text.clone()));
        let item_text_opt =
            select_f8_unveil_item_text(clip_raw.as_deref(), last_craft_raw.as_deref());
        if let Some(item_text) = item_text_opt
            && let Some(ucard) = capture_and_build_unveil_card(
                win.client_box,
                &item_text,
                &mut self.capturer,
                &self.ocr,
                self.hud.on_screen(),
                &self.state_dir,
                &self.data_dir,
                &self.league,
                &self.engine.price_book,
                &mut self.caches.poe2db,
                t0,
            )
        {
            let uscene = poe2_core::models::HudScene {
                unveil_card: Some(ucard.clone()),
                ..empty_scene(win.client_box, &self.engine.settings.theme)
            };
            match self.hud.show(win.client_box, &uscene, "F8 unveil card") {
                Shown::Drawn => {
                    f8_unveil_drawn = true;
                    self.panels.reprice_panel_rect = None;
                    self.panels.craft_stash_panel_rect = None;
                    self.panels.unveil_exempt_rects =
                        compute_unveil_exempt_rects(win.client_box, &ucard).to_vec();
                    let _ = self.craft_req_tx.send(
                        crate::craft_lab_worker::CraftLabReq::SetUnveilCard(Some(ucard.clone())),
                    );
                    if let Ok(mut snap) = self.web_snap.lock() {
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
                    self.panels.unveil_exempt_rects.clear();
                    if let Ok(mut snap) = self.web_snap.lock() {
                        snap.hud_visible = false;
                    }
                }
                Shown::NoSurface => {}
            }
        }
        f8_unveil_drawn
    }

    fn show_expedition_prices(&mut self, win: &GameWindowInfo, t0: Instant) {
        if let Some(ecard) = capture_and_build_expedition_card(
            win.client_box,
            &mut self.capturer,
            &self.ocr,
            self.hud.on_screen(),
            &self.engine.price_book,
            t0,
        ) {
            let escene = poe2_core::models::HudScene {
                expedition_card: Some(ecard.clone()),
                ..empty_scene(win.client_box, &self.engine.settings.theme)
            };
            match self.hud.show(win.client_box, &escene, "F8 expedition card") {
                Shown::Drawn => {
                    self.panels.reprice_panel_rect = None;
                    self.panels.craft_stash_panel_rect = None;
                    let panel_screen = poe2_core::models::PixelBox::new(
                        win.client_box.x + ecard.panel_box.x,
                        win.client_box.y + ecard.panel_box.y,
                        ecard.panel_box.width,
                        ecard.panel_box.height,
                    )
                    .inflate(40);
                    self.panels.unveil_exempt_rects = vec![panel_screen];
                    if let Ok(mut snap) = self.web_snap.lock() {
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
                    self.panels.unveil_exempt_rects.clear();
                    if let Ok(mut snap) = self.web_snap.lock() {
                        snap.hud_visible = false;
                    }
                }
                Shown::NoSurface => {}
            }
        }
    }

    pub(super) fn run_manual_scan(&mut self, tick: &Tick) {
        // Strictly manual screen scan: runs ONLY once per physical rising-edge press of the
        // configured scan hotkey (default `~`), in full compliance with GGG Developer Policy.
        if tick.trigger_scan
            && self.enabled
            && let Some(ref win) = tick.win
            && win.visible_unobstructed
        {
            let t0 = Instant::now();
            if let Some(h) = self.hud.on_screen() {
                h.set_capture_visible(false);
                std::thread::sleep(Duration::from_millis(25));
            }
            let captured = self.capturer.capture(win.client_box);
            if let Some(h) = self.hud.on_screen() {
                h.set_capture_visible(true);
            }
            match captured {
                Ok(frame) => {
                    if tick.trigger_scan {
                        let scan_outcome = self.engine.process_manual_scan_at(
                            frame,
                            win.client_box,
                            &self.ocr,
                            poe2_win::capture::win::cursor_position(),
                        );
                        if let Some(diag) = self.engine.last_manual_stash_diag.clone() {
                            save_stash_scan(&self.state_dir, diag, frame.clone());
                        }
                        match scan_outcome {
                            FrameOutcome::Draw(scene) => {
                                match self.hud.ensure(win.client_box) {
                                    Ensured::Ready => {}
                                    Ensured::Failed(e) => {
                                        tracing::warn!(
                                            error = %e,
                                            "HUD create failed; retrying after 500ms backoff"
                                        );
                                        self.engine.last_scene = None;
                                    }
                                    Ensured::Backoff => self.engine.last_scene = None,
                                }
                                if let Some(drawn) = self.hud.draw(&scene) {
                                    match drawn {
                                        Ok(()) => {
                                            let elapsed = t0.elapsed().as_millis() as u64;
                                            self.last_draw_ms = Some(elapsed);
                                            self.panels.unveil_exempt_rects.clear();
                                            if let Ok(mut snap) = self.web_snap.lock() {
                                                snap.hud_visible = true;
                                            }
                                            self.last_snap_sync = resync_now();
                                            tracing::info!(
                                                ms = elapsed,
                                                labels = scene.labels.len(),
                                                cutouts = scene.cutouts.len(),
                                                summary = ?scene.summary_lines,
                                                "drew HUD scene (manual scan)"
                                            );
                                            if scene.labels.is_empty() && !self.engine.is_in_map() {
                                                log_empty_stash_scan(self.engine, frame);
                                            }
                                        }
                                        Err(e) => {
                                            tracing::warn!(
                                                error = %e,
                                                "HUD draw error; resetting D3D11 overlay with 500ms backoff"
                                            );
                                            self.engine.clear_active_stash();
                                        }
                                    }
                                }
                            }
                            FrameOutcome::Clear => {
                                self.hud.clear();
                                if self.hud.visible {
                                    self.hud.visible = false;
                                    tracing::info!(
                                        reason = "manual_scan_empty",
                                        "cleared HUD scene"
                                    );
                                    if let Ok(mut snap) = self.web_snap.lock() {
                                        snap.hud_visible = false;
                                    }
                                }
                                self.engine.clear_active_stash();
                                self.last_snap_sync = resync_now();
                            }
                            FrameOutcome::Unchanged => {
                                self.last_snap_sync = resync_now();
                            }
                        }
                    }
                }
                Err(e) => tracing::warn!(error = %e, "screen capture failed"),
            }
        }
    }
}

/// Persist rolling per-tab PNG + per-slot JSON under diag/stash_scans/ on a
/// background thread (zero HUD latency, overwrites per tab -> max 13 files)
/// so missed slots or new league layouts can always be audited from exact pixels.
fn save_stash_scan(state_dir: &Path, diag: StashScanDiag, frame: ImageBgr) {
    let scan_dir = state_dir.join("diag").join("stash_scans");
    let slug = stash_diag_slug(&diag.kind);
    let _ = std::thread::Builder::new()
        .name("poe2-stash-diag-save".into())
        .spawn(move || {
            if std::fs::create_dir_all(&scan_dir).is_ok() {
                let _ = poe2_cv::imwrite_bgr_png(scan_dir.join(format!("{slug}.png")), &frame);
                if let Ok(js) = serde_json::to_string_pretty(&diag) {
                    let _ = std::fs::write(scan_dir.join(format!("{slug}.json")), js);
                }
            }
        });
}

/// Log the best stash-tab candidates when a scan outside a map found no stash labels.
fn log_empty_stash_scan(engine: &OverlayEngine, frame: &ImageBgr) {
    let view = poe2_core::models::GameView::new(frame.width as i32, frame.height as i32);
    let norm = view.normalize(frame);
    let top = engine.stash_reader.diagnose_top_scores(&norm, 3);
    let top_fmt: Vec<String> = top
        .into_iter()
        .map(|(k, m, dx, dy, s, b)| format!("{k}({m:?},{dx},{dy})={s:.3}/blank={b:.3}"))
        .collect();
    tracing::info!(
        frame_w = frame.width,
        frame_h = frame.height,
        top_scores = ?top_fmt,
        "manual scan detected 0 stash labels"
    );
}
