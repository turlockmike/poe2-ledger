//! Results coming back from the build, Trade2 and Craft Lab background workers.

use super::decide::{base_scene, positive_or};
use super::state::{HudWorker, PendingCraftCard, ShownItem, Tick, UniqueCompsDone};
use super::surface::Shown;
use crate::build_worker::BuildEvt;
use crate::craft_lab_worker::{CraftLabEvt, CraftLabSnapshot};
use crate::hud_cards::{
    build_instant_price_card, build_unique_price_hud_card, build_v3_advisor_hud_card,
    load_craft_prices_cached, load_market_comps_cached, load_poe2db_cached,
    mark_hud_card_live_comps_failed,
};
use poe2_core::models::HudUpgradeCard;
use poe2_core::pob2_bridge::ItemSimOutcome;
use poe2_core::rare::{CraftPriceRule, evaluate_rare_price_unified, parse_clipboard_item};
use poe2_merchant::craft_advisor::CraftAdvisorReport;
use std::time::Instant;

impl HudWorker<'_> {
    pub(super) fn drain_build_events(&mut self, tick: &Tick) {
        // Drain build/sim/OAuth events from the warm pob2 worker
        while let Ok(ev) = self.build_evt_rx.try_recv() {
            self.on_build_event(ev, tick);
        }
    }

    fn on_build_event(&mut self, ev: BuildEvt, tick: &Tick) {
        match ev {
            BuildEvt::Pob2ExeDetected(exe) => {
                if let Ok(mut snap) = self.web_snap.lock() {
                    snap.pob2_exe_detected = exe;
                }
            }
            BuildEvt::LocalBuilds(builds) => {
                if let Ok(mut snap) = self.web_snap.lock() {
                    snap.local_builds = builds;
                }
            }
            BuildEvt::BuildLoaded(build_snap) => {
                if let Ok(mut snap) = self.web_snap.lock() {
                    snap.active_build = Some(*build_snap);
                }
            }
            BuildEvt::Status(msg) => {
                tracing::info!(status = %msg, "build worker status");
                if let Ok(mut snap) = self.web_snap.lock() {
                    snap.build_status = Some(msg);
                }
            }
            BuildEvt::OAuthState {
                connected,
                username,
                characters,
                busy,
            } => {
                if let Ok(mut snap) = self.web_snap.lock() {
                    snap.oauth_connected = connected;
                    snap.oauth_username = username;
                    snap.oauth_characters = characters;
                    snap.oauth_busy = busy;
                }
            }
            BuildEvt::ItemSimReady(outcome) => {
                self.on_item_sim_ready(outcome, tick);
            }
        }
    }

    fn on_item_sim_ready(&mut self, mut outcome: Box<ItemSimOutcome>, tick: &Tick) {
        // Attach unified rare price (explicit rules -> kNN fallback) onto PoB2 upgrade card
        if let Some(item) = parse_clipboard_item(&outcome.raw_item_text) {
            let craft_book = load_craft_prices_cached(
                &self.state_dir,
                &self.league,
                &mut self.caches.craft_prices,
            );
            let rules: &[CraftPriceRule] = craft_book.map(|b| b.rules.as_slice()).unwrap_or(&[]);
            let comps = load_market_comps_cached(
                &self.state_dir,
                &self.data_dir,
                &self.league,
                &mut self.caches.market_comps,
            );
            if let Some(m) = evaluate_rare_price_unified(&item, rules, comps) {
                outcome.card.price_headline = Some(m.headline);
                outcome.card.price_detail = Some(m.detail);
            }
        }
        self.last_item_sim = Some((*outcome).clone());
        if let Ok(mut snap) = self.web_snap.lock() {
            snap.last_item_sim = Some((*outcome).clone());
        }
        if self.enabled
            && tick.poe_in_front
            && let Some(ref win) = tick.win
            && win.visible_unobstructed
        {
            let mut scene = base_scene(
                self.engine.last_scene.as_ref(),
                win.client_box,
                &self.engine.settings.theme,
            );
            scene.upgrade_card = Some(outcome.card.clone());
            if self.hud.show(win.client_box, &scene, "upgrade card") == Shown::Drawn {
                self.panels.unveil_exempt_rects.clear();
                if let Ok(mut snap) = self.web_snap.lock() {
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

    pub(super) fn drain_unique_comps(&mut self, tick: &Tick) {
        // Drain completed background roll-filtered Unique Trade2 comp lookups and live-update HUD
        while let Ok(done) = self.copy.unique_rx.try_recv() {
            self.on_unique_comps(done, tick);
        }
    }

    fn on_unique_comps(&mut self, done: UniqueCompsDone, tick: &Tick) {
        let UniqueCompsDone {
            req_id,
            roll,
            ninja_floor_div,
            comps: lc_opt,
            x: cx,
            y: cy,
            started,
        } = done;
        if self.copy.active_unique_req_id != Some(req_id) {
            return;
        }
        self.copy.active_unique_req_id = None;
        if !self.enabled || !self.hud.visible {
            return;
        }
        if let Some(ref win) = tick.win
            && (win.visible_unobstructed
                || self.engine.settings.keep_overlay_visible_when_unfocused)
        {
            let cpd = positive_or(self.engine.price_book.chaos_per_div, 25.0);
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
            let mut scene = base_scene(
                self.engine.last_scene.as_ref(),
                win.client_box,
                &self.engine.settings.theme,
            );
            scene.upgrade_card = Some(card);
            self.hud.redraw(&scene);
        }
    }

    pub(super) fn drain_craft_events(&mut self, tick: &Tick) {
        // Drain V3 Craft Advisor progressive previews, snapshots & skip events into companion state
        // + draw 2-frame Ctrl+C Craft HUD card (Frame 1: fast Stage A ML preview; Frame 2: full Live Trade2 + craft EV)
        while let Ok(evt) = self.craft_evt_rx.try_recv() {
            self.on_craft_event(evt, tick);
        }
    }

    fn on_craft_event(&mut self, evt: CraftLabEvt, tick: &Tick) {
        let craft_snap = match evt {
            CraftLabEvt::QuickPreview {
                req_id,
                report,
                raw_text,
                cpd,
            } => {
                self.show_craft_preview(tick, req_id, &report, raw_text, cpd);
                return;
            }
            CraftLabEvt::LiveCompsFailed { req_id, reason } => {
                self.on_live_comps_failed(tick, req_id, &reason);
                return;
            }
            CraftLabEvt::SolveSkipped { req_id } => {
                if self
                    .copy
                    .pending_craft
                    .as_ref()
                    .is_some_and(|p| p.req_id == req_id)
                {
                    self.copy.pending_craft = None;
                }
                return;
            }
            CraftLabEvt::Snapshot(s) => s,
        };
        let craft_card_to_draw = self.take_finished_craft_card(&craft_snap);

        if let Ok(mut snap) = self.web_snap.lock() {
            snap.craft_lab = Some(*craft_snap);
            if let Some((_, ref outcome, _)) = craft_card_to_draw {
                snap.last_item_sim = Some(outcome.clone());
            }
        }

        if let Some((craft_card, _outcome, ctrl_c_started)) = craft_card_to_draw
            && self.enabled
            && tick.poe_in_front
            && let Some(ref win) = tick.win
            && win.visible_unobstructed
        {
            let mut scene = base_scene(
                self.engine.last_scene.as_ref(),
                win.client_box,
                &self.engine.settings.theme,
            );
            scene.upgrade_card = Some(craft_card.clone());
            if self
                .hud
                .show(win.client_box, &scene, "V3 craft advisor card")
                == Shown::Drawn
            {
                self.panels.unveil_exempt_rects.clear();
                let e2e_ms = ctrl_c_started.elapsed().as_millis() as u64;
                self.last_draw_ms = Some(e2e_ms);
                self.copy.shown = Some(ShownItem {
                    raw_text: _outcome.raw_item_text.clone(),
                    x: craft_card.anchor_x,
                    y: craft_card.anchor_y,
                    is_unique: false,
                    card: craft_card.clone(),
                });
                if let Ok(mut snap) = self.web_snap.lock() {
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

    fn show_craft_preview(
        &mut self,
        tick: &Tick,
        req_id: u64,
        report: &CraftAdvisorReport,
        raw_text: String,
        cpd: f64,
    ) {
        // Draw Stage A ML preview immediately WITHOUT .take()ing pending_craft_hud so
        // the final Snapshot upgrades the same visible HUD card seamlessly in place!
        if let Some((cx, cy, ctrl_c_started)) = self
            .copy
            .pending_craft
            .as_ref()
            .filter(|p| p.req_id == req_id)
            .map(|p| (p.x, p.y, p.started))
            && self.enabled
            && tick.poe_in_front
            && let Some(ref win) = tick.win
            && win.visible_unobstructed
        {
            let eff_cpd = positive_or(cpd, positive_or(self.engine.price_book.chaos_per_div, 22.5));
            let eff_epd = positive_or(self.engine.price_book.ex_per_div, 250.0);
            let poe2db = load_poe2db_cached(
                &self.state_dir,
                &self.data_dir,
                &self.league,
                &mut self.caches.poe2db,
            );
            let preview_card =
                build_v3_advisor_hud_card(report, &raw_text, poe2db, eff_cpd, eff_epd, cx, cy);
            let mut scene = base_scene(
                self.engine.last_scene.as_ref(),
                win.client_box,
                &self.engine.settings.theme,
            );
            scene.upgrade_card = Some(preview_card.clone());
            if self.hud.show(win.client_box, &scene, "V3 preview card") == Shown::Drawn {
                self.panels.unveil_exempt_rects.clear();
                let preview_e2e_ms = ctrl_c_started.elapsed().as_millis() as u64;
                self.last_draw_ms = Some(preview_e2e_ms);
                self.copy.shown = Some(ShownItem {
                    raw_text: raw_text.clone(),
                    x: cx,
                    y: cy,
                    is_unique: false,
                    card: preview_card.clone(),
                });
                if let Ok(mut snap) = self.web_snap.lock() {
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

    fn on_live_comps_failed(&mut self, tick: &Tick, req_id: u64, reason: &str) {
        if self
            .copy
            .pending_craft
            .as_ref()
            .is_some_and(|p| p.req_id == req_id)
        {
            self.copy.pending_craft = None;
        }
        if let Some(ShownItem {
            raw_text: raw_txt,
            x: cx,
            y: cy,
            is_unique,
            mut card,
        }) = self.copy.shown.clone()
        {
            mark_hud_card_live_comps_failed(&mut card, reason);
            if let Some(ref win) = tick.win
                && win.visible_unobstructed
            {
                let mut scene = base_scene(
                    self.engine.last_scene.as_ref(),
                    win.client_box,
                    &self.engine.settings.theme,
                );
                scene.upgrade_card = Some(card.clone());
                self.hud.redraw(&scene);
            }
            self.copy.shown = Some(ShownItem {
                raw_text: raw_txt,
                x: cx,
                y: cy,
                is_unique,
                card,
            });
        }
    }

    /// Card, companion outcome and `Ctrl+C` time for the solve this snapshot finishes, if the HUD waits for it.
    fn take_finished_craft_card(
        &mut self,
        craft_snap: &CraftLabSnapshot,
    ) -> Option<(HudUpgradeCard, ItemSimOutcome, Instant)> {
        let matches_pending = !craft_snap.solving
            && self
                .copy
                .pending_craft
                .as_ref()
                .is_some_and(|p| p.req_id == craft_snap.last_req_id);
        if matches_pending
            && let Some(PendingCraftCard {
                raw_text: raw_txt,
                x: cx,
                y: cy,
                started: ctrl_c_started,
                ..
            }) = self.copy.pending_craft.take()
        {
            let cpd = positive_or(
                craft_snap.chaos_per_div,
                positive_or(self.engine.price_book.chaos_per_div, 22.5),
            );
            let epd = positive_or(
                craft_snap.ex_per_div,
                positive_or(self.engine.price_book.ex_per_div, 250.0),
            );
            let poe2db = load_poe2db_cached(
                &self.state_dir,
                &self.data_dir,
                &self.league,
                &mut self.caches.poe2db,
            );
            if craft_snap.last_raw_text.as_deref() == Some(raw_txt.as_str())
                && let Some(ref report) = craft_snap.advisor_report
            {
                let card = build_v3_advisor_hud_card(report, &raw_txt, poe2db, cpd, epd, cx, cy);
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
                let craft_book = load_craft_prices_cached(
                    &self.state_dir,
                    &self.league,
                    &mut self.caches.craft_prices,
                );
                let comp_book = load_market_comps_cached(
                    &self.state_dir,
                    &self.data_dir,
                    &self.league,
                    &mut self.caches.market_comps,
                );
                build_instant_price_card(&item, craft_book, comp_book, cx, cy).map(|card| {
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
        }
    }
}
