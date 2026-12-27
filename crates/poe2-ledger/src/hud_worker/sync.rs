//! Slow-changing state: league, prices, PoE2 window, `Client.txt`, tray and companion snapshot.

use super::decide::is_cooldown_notice;
use super::resync_now;
use super::state::{HudWorker, Tick};
use crate::desktop::TrayHandle;
use crate::hud_cards::should_clear_hud_for_focus_loss;
use crate::resolve_live_league;
use crate::web::WebCmd;
use crate::worker_commands::{DrainOutcome, WebCmdCtx, drain_web_commands};
use poe2_core::state::league_state_dir;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

impl HudWorker<'_> {
    pub(super) fn receive_leagues(&mut self) {
        // Receive asynchronously discovered poe.ninja league list
        if let Ok(leagues) = self.leagues_rx.try_recv() {
            self.available_leagues = leagues;
            if let Some(next_league) = resolve_live_league(
                &self.league,
                &self.available_leagues,
                self.auto_detect_league,
            ) {
                let archived = !self.available_leagues.iter().any(|l| l == &self.league);
                tracing::info!(
                    from = %self.league,
                    to = %next_league,
                    archived,
                    "switched active PoE2 league to live poe.ninja league"
                );
                self.league = next_league;
                self.engine.switch_league(self.league.clone());
                let cached = self.tasks.ninja.load_cached_book(&self.league);
                if !cached.by_name.is_empty() {
                    self.engine.apply_price_book(cached);
                }
                let _ = self
                    .craft_req_tx
                    .send(crate::craft_lab_worker::CraftLabReq::SetLeague(
                        self.league.clone(),
                    ));
                let _ = self
                    .craft_req_tx
                    .send(crate::craft_lab_worker::CraftLabReq::SetPriceBook(
                        Box::new(self.engine.price_book.clone()),
                    ));
                let _ = self.engine.settings.save_atomic(&self.settings_path);
                self.tasks.try_spawn_price_fetch(false, self.league.clone());
                self.last_price_refresh = Instant::now();
            }
            if !self.available_leagues.iter().any(|l| l == &self.league) {
                self.available_leagues.push(self.league.clone());
            }
            self.last_snap_sync = resync_now();
        }
    }

    pub(super) fn apply_price_books(&mut self) {
        // Apply fresh price book with automatic repricing of saved stash + inventory
        while let Ok(book) = self.price_rx.try_recv() {
            if self.engine.apply_price_book(book) {
                let _ = self
                    .craft_req_tx
                    .send(crate::craft_lab_worker::CraftLabReq::SetPriceBook(
                        Box::new(self.engine.price_book.clone()),
                    ));
                tracing::info!(
                    league = %self.engine.price_book.league,
                    items = self.engine.price_book.by_name.len(),
                    stash_total_div = self.engine.state.stash_total_div,
                    "applied price book and repriced saved stash"
                );
                self.last_snap_sync = resync_now();
            }
        }
    }

    pub(super) fn launch_pending_price_fetch(&mut self) {
        // Launch queued price fetch (e.g. after league switch) once previous fetch completes
        if !self.tasks.price_fetch_in_flight.load(Ordering::Acquire)
            && let Some((force, target_lg)) = self.tasks.pending_price_fetch.take()
            && target_lg == self.league
        {
            self.tasks.try_spawn_price_fetch(force, target_lg);
        }
    }

    /// Handle commands from Companion UI / System Tray.
    pub(super) fn drain_commands(&mut self, web_rx: &mpsc::Receiver<WebCmd>) -> DrainOutcome {
        drain_web_commands(
            web_rx,
            WebCmdCtx {
                engine: self.engine,
                league: &mut self.league,
                auto_detect_league: &mut self.auto_detect_league,
                available_leagues: &mut self.available_leagues,
                pob2_exe: &self.pob2_exe,
                build_xml: &self.build_xml,
                settings_path: &self.settings_path,
                ocr: &self.ocr,
                keys: &mut self.keys,
                hud: &mut self.hud,
                enabled: &mut self.enabled,
                last_price_refresh: &mut self.last_price_refresh,
                last_snap_sync: &mut self.last_snap_sync,
                next_craft_req_id: &mut self.copy.next_craft_req_id,
                hud_pob2_upgrade_enabled: &mut self.hud_pob2_upgrade_enabled,
                last_item_sim: &self.last_item_sim,
                build_req_tx: &self.build_req_tx,
                craft_req_tx: &self.craft_req_tx,
                tasks: &mut self.tasks,
            },
        )
    }

    /// Find the PoE2 window, and react to it appearing or disappearing.
    pub(super) fn track_window(&mut self, trigger_diag: bool) -> Tick {
        // Poll cached PoE2 window handle (cheap Win32 check; rescans processes at most every 1.5s)
        let win = self.win_tracker.poll();
        let tick = Tick {
            poe_attached: win.is_some(),
            poe_in_front: win.as_ref().is_some_and(|w| w.in_front),
            trigger_diag,
            win,
            ..Default::default()
        };
        self.keys
            .sync_global_hotkeys(tick.poe_in_front && self.enabled);

        if let Some(ref win) = tick.win {
            if !self.last_seen_win {
                tracing::info!(
                    pid = win.pid,
                    x = win.client_box.x,
                    y = win.client_box.y,
                    w = win.client_box.width,
                    h = win.client_box.height,
                    in_front = win.in_front,
                    "attached to PoE2 window"
                );
                self.last_seen_win = true;
            }
            // Re-attach Client.txt tailer if PoE2 started or switched install paths (e.g. Steam vs Standalone)
            if let Some(p) = win.client_txt_path()
                && self.engine.client_log.as_ref().map(|t| t.path()) != Some(p.as_path())
            {
                let tailer = poe2_core::client_log::ClientLogTailer::new(p.clone());
                if let Some(ref area) = tailer.current_area {
                    self.engine.state.current_zone = Some(area.area_name.clone());
                    tracing::info!(
                        path = ?p,
                        zone = %area.area_name,
                        is_haven = area.is_haven,
                        "attached Client.txt tailer and seeded live zone"
                    );
                } else {
                    tracing::info!(path = ?p, "attached Client.txt tailer");
                }
                self.engine.client_log = Some(tailer);
            }
        } else if self.last_seen_win {
            self.last_seen_win = false;
            self.hud.clear();
            self.hud.visible = false;
            self.engine.last_scene = None;
            self.copy.pending_craft = None;
            self.copy.shown = None;
            self.copy.pending_copy = None;
            self.panels.unveil_exempt_rects.clear();
        }
        tick
    }

    pub(super) fn check_focus_loss(&self, tick: &mut Tick) {
        // Immediately clear HUD on Alt-Tab / window occluded unless user opted into
        // multi-monitor Alt+Tab persistence (`keep_overlay_visible_when_unfocused`).
        // Note: PoE2 exit/minimize still clears immediately via `current_win == None` above,
        // and Esc / movement / zone change still clear immediately regardless of this setting.
        if let Some(ref win) = tick.win
            && should_clear_hud_for_focus_loss(
                win.visible_unobstructed,
                self.engine.settings.keep_overlay_visible_when_unfocused,
            )
            && self.has_something_to_clear()
        {
            tick.clear_reason = Some("unobstructed");
        }
    }

    pub(super) fn poll_client_log(&mut self, tick: &mut Tick) {
        // Independently tail Client.txt every 500ms (local log file — no screen capture)
        if self.last_log_poll.elapsed() >= Duration::from_millis(500) {
            self.last_log_poll = Instant::now();
            let prev_trades_logged = self.engine.trades_logged_count;
            if self.engine.poll_client_log(None) && self.has_something_to_clear() {
                tick.clear_reason = Some("zone_change");
            }
            if self.engine.trades_logged_count != prev_trades_logged
                && let Ok(mut snap) = self.web_snap.lock()
            {
                snap.trades_seq = snap.trades_seq.wrapping_add(1);
                snap.trades_status = Some("Logged new confirmed trade from Client.txt".into());
            }
        }
    }

    /// Clear the HUD and everything pending when this pass found a reason to.
    pub(super) fn apply_clear(&mut self, tick: &Tick) {
        if let Some(reason) = tick.clear_reason {
            self.hud.clear();
            if self.hud.visible {
                self.hud.visible = false;
                tracing::info!(reason, "cleared HUD scene");
                if let Ok(mut snap) = self.web_snap.lock() {
                    snap.hud_visible = false;
                }
            }
            self.engine.clear_active_stash();
            self.copy.pending_craft = None;
            self.copy.shown = None;
            self.copy.active_unique_req_id = None;
            self.copy.pending_copy = None;
            self.panels.reprice_tab_name = None;
            self.panels.reprice_empty_banner = false;
            self.panels.reprice_panel_rect = None;
            self.panels.craft_stash_tab_idx = None;
            self.panels.craft_stash_panel_rect = None;
            self.panels.unveil_exempt_rects.clear();
        }
    }

    pub(super) fn sync_tray(&mut self, tray_handle: Option<&TrayHandle>) {
        // Sync System Tray tooltip & toggle menu label whenever status changes
        if self.last_tray_status != Some((self.enabled, self.last_seen_win)) {
            self.last_tray_status = Some((self.enabled, self.last_seen_win));
            if let Some(tray) = tray_handle {
                tray.update_status(self.enabled, self.last_seen_win);
            }
        }
    }

    pub(super) fn refresh_prices_if_due(&mut self) {
        // Non-blocking periodic poe.ninja refresh honoring user setting (1..=60 minutes)
        let refresh_mins = u64::from(self.engine.settings.price_refresh_minutes.clamp(1, 60));
        if self.last_price_refresh.elapsed() >= Duration::from_secs(refresh_mins * 60) {
            self.tasks.try_spawn_price_fetch(false, self.league.clone());
            self.last_price_refresh = Instant::now();
        }
    }

    pub(super) fn refresh_ange_if_due(&mut self, tick: &Tick) {
        // Gentle 15-minute cached background Ange sales refresh while PoE2 is running & signed in
        // (<= 12 calls per 3h, safely below GGG's 15/10800s trade-history 1h-penalty rule).
        if tick.poe_attached
            && self.last_ange_refresh.elapsed() >= Duration::from_secs(900)
            && !self.tasks.ange_refresh_in_flight.load(Ordering::Acquire)
        {
            self.last_ange_refresh = Instant::now();
            if poe2_win::credential::read_poe_session().is_some()
                || (!self.tasks.ange_manually_signed_out.load(Ordering::Acquire)
                    && poe2_win::poe_login::has_saved_login_profile())
            {
                self.tasks.spawn_ange_refresh(
                    self.league.clone(),
                    self.engine.price_book.ex_per_div,
                    self.engine.price_book.chaos_per_div,
                    false,
                );
            }
        }
    }

    pub(super) fn publish_snapshot(&mut self) {
        // Sync companion snapshot ~every 500ms
        if self.last_snap_sync.elapsed() >= Duration::from_millis(500) {
            self.last_snap_sync = Instant::now();
            let is_refreshing = self.tasks.price_fetch_in_flight.load(Ordering::Acquire)
                || self.tasks.pending_price_fetch.is_some();
            let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
                &self.state_dir,
                &self.league,
            ));
            let cd_secs = poe2_merchant::remaining_cooldown_secs(&rl_path);
            if let Ok(mut snap) = self.web_snap.lock() {
                snap.league = self.league.clone();
                snap.ex_per_div = self.engine.price_book.ex_per_div;
                snap.chaos_per_div = self.engine.price_book.chaos_per_div;
                snap.price_items = self.engine.price_book.by_name.len();
                snap.prices_updated_at = self.engine.price_book.fetched_at;
                snap.prices_refreshing = is_refreshing;
                snap.available_leagues = self.available_leagues.clone();
                snap.hud_enabled = self.enabled;
                snap.hud_visible = self.hud.visible;
                snap.hud_pob2_upgrade_enabled = self.hud_pob2_upgrade_enabled;
                snap.poe_attached = self.last_seen_win;
                snap.current_zone = self.engine.state.current_zone.clone();
                snap.last_draw_ms = self.last_draw_ms;
                snap.floor_div = self.engine.settings.floor_value;
                snap.theme = self.engine.settings.theme.clone();
                snap.settings = self.engine.settings.clone();
                snap.item_filters = self.engine.filter_config.clone();
                snap.diag_seq = self.diag_seq;
                snap.session_div_per_hr = self.engine.run_tracker.session_div_per_hr();
                snap.state = self.engine.state.clone();
                snap.history = self.engine.stash_history.clone();
                snap.trade2_cooldown_secs = cd_secs;
                if cd_secs == 0 {
                    if is_cooldown_notice(snap.merchant_status.as_deref()) {
                        snap.merchant_status = None;
                    }
                    if is_cooldown_notice(snap.craft_stash_status.as_deref()) {
                        snap.craft_stash_status = None;
                    }
                }
                snap.recent_runs = self
                    .engine
                    .run_tracker
                    .session_runs
                    .iter()
                    .rev()
                    .take(50)
                    .cloned()
                    .collect();
            }
        }
    }
}
