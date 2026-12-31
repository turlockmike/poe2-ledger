//! `Ctrl+C` on an item in PoE2: one clipboard read, then the matching card.

use super::decide::{clipboard_ready, next_req_id, ninja_floor_div, positive_or};
use super::state::{HudWorker, PendingCopy, PendingCraftCard, ShownItem, Tick, UniqueCompsDone};
use super::surface::Shown;
use crate::hud_cards::{
    build_instant_price_card, build_unique_price_hud_card, build_v3_instant_loading_hud_card,
    capture_and_build_unveil_card, is_poe2_clipboard_item, load_craft_prices_cached,
    load_market_comps_cached, load_poe2db_cached,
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
        // 0) Route ALL `Rarity: Unique` items (Belts, Rings, Amulets, Armours, Weapons, Jewels,
        //    Charms, Flasks) directly to the instant `<5ms` poe.ninja + roll-percentile Unique
        //    price HUD card BEFORE `is_craftable_clipboard_item`, so Unique equipment (e.g.
        //    `Siegebreaker` Ornate Belt) is never misrouted into the Rare Craft Lab solver.
        if let Some(roll) = poe2_merchant::analyze_unique_rolls(trimmed_txt) {
            if !self.hud_pob2_upgrade_enabled && self.enabled {
                self.show_unique_price(tick, copy, trimmed_txt, roll);
            }
        } else if poe2_merchant::is_craftable_clipboard_item(trimmed_txt) {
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
                let drawn = self.show_unveil_card(win, ucard, "auto-unveil card");
                if drawn {
                    tracing::info!(
                        ms = t0.elapsed().as_millis() as u64,
                        "auto-drew Well of Souls / Reforging unveil advisor HUD on Ctrl+C"
                    );
                }
                return drawn;
            }
        }
        false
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
                let scene = self.card_scene(win, frame0_card.clone());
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
                    self.publish_hud_visible(true);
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
        let ninja_floor_div = ninja_floor_div(&self.engine.price_book, &roll.name);
        let league_dir = league_state_dir(&self.state_dir, &self.league);
        let cached_lc = poe2_merchant::lookup_cached_unique_high_roll_comps(
            trimmed_txt,
            &self.league,
            &league_dir,
        );
        // Never run an automatic Trade2 network search on Ctrl+C; show instant poe.ninja floor +
        // roll percentile (plus any previously cached F9 lookup) and let F9 fetch live comps on demand.
        let should_fetch_live = false;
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
            let scene = self.card_scene(win, unique_card);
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
                    self.publish_hud_visible(true);
                }
                Shown::DrawFailed => {
                    self.publish_hud_visible(false);
                }
                Shown::NoSurface => {}
            }
        }
        self.copy.active_unique_req_id = None;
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
                    let scene = self.card_scene(win, price_card.clone());
                    if self.hud.show(win.client_box, &scene, "price card") == Shown::Drawn {
                        self.panels.unveil_exempt_rects.clear();
                        self.publish_hud_visible(true);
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

    /// Look up live Trade2 comps for a Unique in the background. The answer arrives in
    /// [`Self::drain_unique_comps`]; an older lookup still running is ignored. Returns its ID.
    pub(super) fn spawn_unique_lookup(
        &mut self,
        thread_name: &str,
        raw_text: &str,
        roll: poe2_merchant::UniqueRollReport,
        (x, y): (i32, i32),
        started: Instant,
    ) -> u64 {
        let book = &self.engine.price_book;
        let cpd = positive_or(book.chaos_per_div, 25.0);
        let epd = positive_or(book.ex_per_div, 250.0);
        let ninja_floor_div = ninja_floor_div(book, &roll.name);
        self.copy.next_unique_req_id = next_req_id(self.copy.next_unique_req_id);
        let req_id = self.copy.next_unique_req_id;
        self.copy.active_unique_req_id = Some(req_id);
        let tx = self.copy.unique_tx.clone();
        let raw_bg = raw_text.to_string();
        let lg_bg = self.league.clone();
        let ldir_bg = league_state_dir(&self.state_dir, &self.league);
        let _ = std::thread::Builder::new()
            .name(thread_name.into())
            .spawn(move || {
                let sid = poe2_win::credential::read_poe_session();
                let comps = poe2_merchant::fetch_unique_high_roll_comps(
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
                    comps,
                    x,
                    y,
                    started,
                });
            });
        req_id
    }
}
