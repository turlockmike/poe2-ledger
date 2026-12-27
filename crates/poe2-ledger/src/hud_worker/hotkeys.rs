//! Hotkeys that act at once: `F9`, `Alt+F`, `Alt+C`, `Ctrl+V`, and dispatch of all others.

use super::decide::{
    HotkeyStep, base_scene, next_req_id, ninja_floor_div, positive_or, route_hotkey,
};
use super::resync_now;
use super::state::{HudWorker, PendingCopy, PendingCraftCard, ShownItem, Tick, UniqueCompsDone};
use crate::AtomicFlagGuard;
use crate::hud_cards::{is_poe2_clipboard_item, mark_hud_card_fetching_live_comps};
use poe2_core::rare::{build_rare_trade_query, evaluate_pob2_upgrade, parse_clipboard_item};
use poe2_core::state::league_state_dir;
use poe2_win::input::{HotkeyAction, clipboard_sequence_number, read_clipboard_text};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

impl HudWorker<'_> {
    /// Act on one observed key press or click.
    pub(super) fn on_hotkey(&mut self, act: HotkeyAction, tick: &mut Tick) {
        // Read per key: an earlier key in the same poll can change `enabled` or the HUD.
        let step = route_hotkey(act, self.hotkey_gate(tick), |x, y| {
            self.click_keeps_hud(x, y)
        });
        match step {
            HotkeyStep::ScanScreen => tick.trigger_scan = true,
            HotkeyStep::UnveilScan => tick.trigger_unveil = true,
            HotkeyStep::FetchLiveComps => self.fetch_live_comps_for_shown_item(tick),
            HotkeyStep::Diagnose => tick.trigger_diag = true,
            HotkeyStep::ToggleOverlay => self.toggle_overlay(tick),
            HotkeyStep::CheckRareClipboard => self.check_rare_clipboard(),
            HotkeyStep::CycleRepriceOverlay => self.cycle_reprice_overlay(tick),
            HotkeyStep::CycleCraftStashOverlay => self.cycle_craft_stash_overlay(tick),
            HotkeyStep::CopyItem { x, y } => {
                // Snapshot OS clipboard sequence counter (0 lock contention); poll it every 2ms
                // so we read the clipboard strictly ONCE the instant PoE2 finishes writing (~4–10ms).
                self.copy.pending_copy = Some(PendingCopy {
                    started: Instant::now(),
                    seq_before: clipboard_sequence_number(),
                    x,
                    y,
                });
            }
            HotkeyStep::EquipClipboardItem { x, y } => self.equip_clipboard_item(x, y),
            HotkeyStep::Clear(reason) => tick.clear_reason = Some(reason),
            HotkeyStep::Ignore => {}
        }
    }

    /// Stamp the visible `Ctrl+C` card as "fetching" and start the on-demand Trade2 lookup (`F9`).
    fn fetch_live_comps_for_shown_item(&mut self, tick: &Tick) {
        if let Some(ShownItem {
            raw_text: raw_txt,
            x: cx,
            y: cy,
            is_unique,
            mut card,
        }) = self.copy.shown.clone()
        {
            mark_hud_card_fetching_live_comps(&mut card);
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
                raw_text: raw_txt.clone(),
                x: cx,
                y: cy,
                is_unique,
                card,
            });

            if is_unique {
                if let Some(roll) = poe2_merchant::analyze_unique_rolls(&raw_txt) {
                    let cpd = positive_or(self.engine.price_book.chaos_per_div, 25.0);
                    let epd = positive_or(self.engine.price_book.ex_per_div, 250.0);
                    let ninja_floor_div = ninja_floor_div(&self.engine.price_book, &roll.name);
                    self.copy.next_unique_req_id = next_req_id(self.copy.next_unique_req_id);
                    let req_id = self.copy.next_unique_req_id;
                    self.copy.active_unique_req_id = Some(req_id);
                    let tx = self.copy.unique_tx.clone();
                    let raw_bg = raw_txt;
                    let lg_bg = self.league.clone();
                    let ldir_bg = league_state_dir(&self.state_dir, &self.league);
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
                    tracing::info!(req_id, "triggered on-demand F9 Unique Live Trade2 Comps");
                }
            } else {
                self.copy.next_craft_req_id = next_req_id(self.copy.next_craft_req_id);
                let req_id = self.copy.next_craft_req_id;
                self.copy.pending_craft = Some(PendingCraftCard {
                    req_id,
                    raw_text: raw_txt.clone(),
                    x: cx,
                    y: cy,
                    started: Instant::now(),
                });
                let _ = self.craft_req_tx.send(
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

    fn toggle_overlay(&mut self, tick: &mut Tick) {
        self.enabled = !self.enabled;
        tracing::info!(enabled = self.enabled, "overlay toggled via hotkey");
        if !self.enabled {
            tick.clear_reason = Some("toggle_off");
        }
        self.last_snap_sync = resync_now();
    }

    /// One clipboard read: solve the item, and check its Trade2 price and build upgrade in the background.
    fn check_rare_clipboard(&mut self) {
        if let Some(txt) = read_clipboard_text()
            && is_poe2_clipboard_item(&txt)
        {
            if poe2_merchant::is_craftable_clipboard_item(&txt) {
                self.copy.next_craft_req_id = next_req_id(self.copy.next_craft_req_id);
                let _ = self
                    .craft_req_tx
                    .send(crate::craft_lab_worker::CraftLabReq::SolveText {
                        req_id: self.copy.next_craft_req_id,
                        item_text: txt.clone(),
                        auto_triggered: true,
                    });
            }
            if let Some(item) = parse_clipboard_item(&txt)
                && self.engine.settings.enable_rare_check
                && self
                    .rare_check_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                let trade_bg = Arc::clone(&self.tasks.trade);
                let lg_bg = self.league.clone();
                let book_bg = self.engine.price_book.clone();
                let in_person = self.engine.settings.trade_in_person;
                let eff_pob2_exe = self.pob2_exe.clone().or_else(|| {
                    self.engine
                        .settings
                        .pob2_exe
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from)
                });
                let eff_build_xml = self.build_xml.clone().or_else(|| {
                    self.engine
                        .settings
                        .pob2_build_xml
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from)
                });
                let flag_bg = Arc::clone(&self.rare_check_in_flight);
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
                    self.rare_check_in_flight.store(false, Ordering::Release);
                }
            }
        }
    }

    fn equip_clipboard_item(&self, x: i32, y: i32) {
        // Strictly 1 clipboard read on manual Ctrl+V: only triggers when clipboard
        // holds a valid PoE2 gear item (never interferes with pasting whispers/regexes).
        if let Some(txt) = read_clipboard_text()
            && let Some(item) = parse_clipboard_item(&txt)
        {
            let slots = poe2_core::pob2_bridge::candidate_slots_for_item_class(&item.item_class);
            if !slots.is_empty() {
                let target_slot = self
                    .last_item_sim
                    .as_ref()
                    .filter(|sim| sim.raw_item_text == txt)
                    .map(|sim| sim.card.slot.clone())
                    .unwrap_or_else(|| slots[0].to_string());
                let _ = self
                    .build_req_tx
                    .send(crate::build_worker::BuildReq::EquipItem {
                        slot: target_slot,
                        item_text: txt,
                        cursor: Some((x, y)),
                    });
            }
        }
    }
}
