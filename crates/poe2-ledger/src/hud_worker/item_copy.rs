//! `Ctrl+C` on an item in PoE2: one clipboard read, then the matching card.

use super::decide::{
    base_scene, clipboard_ready, empty_scene, next_req_id, ninja_floor_div, positive_or,
};
use super::state::{HudWorker, PendingCopy, PendingCraftCard, ShownItem, Tick, UniqueCompsDone};
use super::surface::Shown;
use crate::hud_cards::{
    build_instant_price_card, build_unique_price_hud_card, build_v3_instant_loading_hud_card,
    capture_and_build_unveil_card, compute_unveil_exempt_rects, is_poe2_clipboard_item,
    load_craft_prices_cached, load_market_comps_cached, load_poe2db_cached,
};
use poe2_core::rare::parse_clipboard_item;
use poe2_core::state::league_state_dir;
use poe2_win::input::{clipboard_sequence_number, read_clipboard_text};
use std::time::Instant;

impl HudWorker<'_> {
    pub(super) fn read_copied_item(&mut self, tick: &Tick) {
        // Fire single clipboard read as soon as PoE2 updates the OS clipboard sequence counter
        // (typically 4–10ms, falling back after 48ms; strictly 1 clipboard read per manual Ctrl+C).
        if let Some(copy) = self.copy.pending_copy {
            let cur_seq = clipboard_sequence_number();
            if clipboard_ready(copy.seq_before, cur_seq, copy.started.elapsed()) {
                self.copy.pending_copy = None;
                if tick.poe_in_front
                    && let Some(txt) = read_clipboard_text()
                    && is_poe2_clipboard_item(&txt)
                {
                    self.on_item_copied(tick, copy, txt.trim());
                }
            }
        }
    }

    /// Route one copied PoE2 item to the unveil advisor, craft card, Unique price card or PoB2 comparison.
    pub(super) fn on_item_copied(&mut self, tick: &Tick, copy: PendingCopy, trimmed_txt: &str) {
        let is_craftable = poe2_merchant::is_craftable_clipboard_item(trimmed_txt);
        // 0) Pre-filter non-craftable clipboard items (currency, gems, maps, tablets, omens)
        //    BEFORE queuing SolveText or pending_craft_hud (prevents 500 Hz spin & ghost cards!).
        if is_craftable {
            let is_veiled_item = poe2_craft_solver::has_unrevealed_veil(trimmed_txt);
            self.copy.next_craft_req_id = next_req_id(self.copy.next_craft_req_id);
            let req_id = self.copy.next_craft_req_id;
            let _ = self
                .craft_req_tx
                .send(crate::craft_lab_worker::CraftLabReq::SolveText {
                    req_id,
                    item_text: trimmed_txt.to_string(),
                    auto_triggered: true,
                });

            let auto_unveil_drawn = is_veiled_item && self.try_auto_unveil(tick, trimmed_txt);

            if !auto_unveil_drawn && !self.hud_pob2_upgrade_enabled && self.enabled {
                self.show_loading_card(tick, copy, trimmed_txt, req_id);
            }
        } else if !self.hud_pob2_upgrade_enabled
            && self.enabled
            && let Some(roll) = poe2_merchant::analyze_unique_rolls(trimmed_txt)
        {
            self.show_unique_price(tick, copy, trimmed_txt, roll);
        }

        if self.hud_pob2_upgrade_enabled {
            self.compare_copied_item(tick, copy, trimmed_txt);
        }
    }

    fn try_auto_unveil(&mut self, tick: &Tick, trimmed_txt: &str) -> bool {
        // Auto-detect open Well of Souls / Reforging Bench modal on veiled or
        // pending Forgemark/Bloodmark items (zero capture on non-veiled items and
        // strictly zero capture in-map!). Falls back silently to normal Craft HUD
        // card if the modal is not currently open on screen.
        let mut auto_unveil_drawn = false;
        if self.enabled
            && !self.engine.is_in_map()
            && let Some(ref win) = tick.win
            && win.visible_unobstructed
        {
            let t0 = Instant::now();
            if let Some(ucard) = capture_and_build_unveil_card(
                win.client_box,
                trimmed_txt,
                &mut self.capturer,
                &self.ocr,
                self.hud.on_screen(),
                &self.state_dir,
                &self.data_dir,
                &self.league,
                &self.engine.price_book,
                &mut self.caches.poe2db,
                t0,
            ) {
                let uscene = poe2_core::models::HudScene {
                    unveil_card: Some(ucard.clone()),
                    ..empty_scene(win.client_box, &self.engine.settings.theme)
                };
                match self.hud.show(win.client_box, &uscene, "auto-unveil card") {
                    Shown::Drawn => {
                        auto_unveil_drawn = true;
                        self.panels.reprice_panel_rect = None;
                        self.panels.craft_stash_panel_rect = None;
                        self.panels.unveil_exempt_rects =
                            compute_unveil_exempt_rects(win.client_box, &ucard).to_vec();
                        let _ = self.craft_req_tx.send(
                            crate::craft_lab_worker::CraftLabReq::SetUnveilCard(Some(
                                ucard.clone(),
                            )),
                        );
                        if let Ok(mut snap) = self.web_snap.lock() {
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
                        self.panels.unveil_exempt_rects.clear();
                        if let Ok(mut snap) = self.web_snap.lock() {
                            snap.hud_visible = false;
                        }
                    }
                    Shown::NoSurface => {}
                }
            }
        }
        auto_unveil_drawn
    }

    fn show_loading_card(
        &mut self,
        tick: &Tick,
        copy: PendingCopy,
        trimmed_txt: &str,
        req_id: u64,
    ) {
        let PendingCopy {
            started,
            x: cx,
            y: cy,
            ..
        } = copy;
        // Default mode: 3-frame progressive Live Craft Solver Direct2D HUD card:
        // Frame 0 (<15ms): instant local-parse skeleton card with exact mods/tiers/ES!
        // Frame 1 (~150ms): Stage A ML Estimate preview in-place!
        // Frame 2 (~250-350ms): full Craft EV + [F9] Live Comps pill in-place!
        self.copy.pending_craft = Some(PendingCraftCard {
            req_id,
            raw_text: trimmed_txt.to_string(),
            x: cx,
            y: cy,
            started,
        });
        if let Some(ref win) = tick.win
            && win.visible_unobstructed
        {
            let poe2db = load_poe2db_cached(
                &self.state_dir,
                &self.data_dir,
                &self.league,
                &mut self.caches.poe2db,
            );
            if let Some(frame0_card) = build_v3_instant_loading_hud_card(
                trimmed_txt,
                poe2db,
                cx,
                cy,
                started.elapsed().as_millis() as u64,
            ) {
                let mut scene = base_scene(
                    self.engine.last_scene.as_ref(),
                    win.client_box,
                    &self.engine.settings.theme,
                );
                scene.upgrade_card = Some(frame0_card.clone());
                if self
                    .hud
                    .show(win.client_box, &scene, "Frame 0 loading card")
                    == Shown::Drawn
                {
                    self.panels.unveil_exempt_rects.clear();
                    let f0_ms = started.elapsed().as_millis() as u64;
                    self.last_draw_ms = Some(f0_ms);
                    self.copy.shown = Some(ShownItem {
                        raw_text: trimmed_txt.to_string(),
                        x: cx,
                        y: cy,
                        is_unique: false,
                        card: frame0_card,
                    });
                    if let Ok(mut snap) = self.web_snap.lock() {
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

    fn show_unique_price(
        &mut self,
        tick: &Tick,
        copy: PendingCopy,
        trimmed_txt: &str,
        roll: poe2_merchant::UniqueRollReport,
    ) {
        let PendingCopy {
            started,
            x: cx,
            y: cy,
            ..
        } = copy;
        // Instant (<5ms) Unique price HUD with roll percentile + cached/live roll-filtered Trade2 comps!
        let cpd = positive_or(self.engine.price_book.chaos_per_div, 25.0);
        let epd = positive_or(self.engine.price_book.ex_per_div, 250.0);
        let ninja_floor_div = ninja_floor_div(&self.engine.price_book, &roll.name);
        let league_dir = league_state_dir(&self.state_dir, &self.league);
        let cached_lc = poe2_merchant::lookup_cached_unique_high_roll_comps(
            trimmed_txt,
            &self.league,
            &league_dir,
        );
        let should_fetch_live =
            cached_lc.is_none() && (roll.is_high_roll || ninja_floor_div.is_none());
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
            let mut scene = base_scene(
                self.engine.last_scene.as_ref(),
                win.client_box,
                &self.engine.settings.theme,
            );
            scene.upgrade_card = Some(unique_card);
            match self.hud.show(win.client_box, &scene, "Unique price card") {
                Shown::Drawn => {
                    self.panels.unveil_exempt_rects.clear();
                    if let Some(ref uc) = scene.upgrade_card {
                        self.copy.shown = Some(ShownItem {
                            raw_text: trimmed_txt.to_string(),
                            x: cx,
                            y: cy,
                            is_unique: true,
                            card: uc.clone(),
                        });
                    }
                    if let Ok(mut snap) = self.web_snap.lock() {
                        snap.hud_visible = true;
                    }
                }
                Shown::DrawFailed => {
                    if let Ok(mut snap) = self.web_snap.lock() {
                        snap.hud_visible = false;
                    }
                }
                Shown::NoSurface => {}
            }
        }
        if should_fetch_live {
            self.copy.next_unique_req_id = next_req_id(self.copy.next_unique_req_id);
            let req_id = self.copy.next_unique_req_id;
            self.copy.active_unique_req_id = Some(req_id);
            let tx = self.copy.unique_tx.clone();
            let raw_bg = trimmed_txt.to_string();
            let lg_bg = self.league.clone();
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
                    let _ = tx.send(UniqueCompsDone {
                        req_id,
                        roll,
                        ninja_floor_div,
                        comps: res,
                        x: cx,
                        y: cy,
                        started,
                    });
                });
        } else {
            self.copy.active_unique_req_id = None;
        }
    }

    fn compare_copied_item(&mut self, tick: &Tick, copy: PendingCopy, trimmed_txt: &str) {
        let PendingCopy { x: cx, y: cy, .. } = copy;
        // Explicit opt-in PoB2 DPS/EHP HUD mode: instant unified price card + PoB2 comparison
        if let Some(item) = parse_clipboard_item(trimmed_txt) {
            if self.enabled
                && (self.engine.settings.enable_ctrl_c_sim
                    || self.engine.settings.enable_rare_check)
            {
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
                if let Some(price_card) =
                    build_instant_price_card(&item, craft_book, comp_book, cx, cy)
                    && let Some(ref win) = tick.win
                    && win.visible_unobstructed
                {
                    let price_outcome = poe2_core::pob2_bridge::ItemSimOutcome {
                        card: price_card.clone(),
                        raw_item_text: trimmed_txt.to_string(),
                        item_class: item.item_class.clone(),
                        rarity: item.rarity.clone(),
                    };
                    if let Ok(mut snap) = self.web_snap.lock() {
                        snap.last_item_sim = Some(price_outcome);
                    }
                    let mut scene = base_scene(
                        self.engine.last_scene.as_ref(),
                        win.client_box,
                        &self.engine.settings.theme,
                    );
                    scene.upgrade_card = Some(price_card.clone());
                    if self.hud.show(win.client_box, &scene, "price card") == Shown::Drawn {
                        self.panels.unveil_exempt_rects.clear();
                        if let Ok(mut snap) = self.web_snap.lock() {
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
            if self.enabled && self.engine.settings.enable_ctrl_c_sim {
                let _ = self
                    .build_req_tx
                    .send(crate::build_worker::BuildReq::CompareClipboard {
                        item_text: trimmed_txt.to_string(),
                        cursor_x: cx,
                        cursor_y: cy,
                    });
            }
        }
    }
}
