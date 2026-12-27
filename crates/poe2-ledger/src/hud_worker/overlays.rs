//! `F6` Merchant Reprice and `F7` Craft Stash overlays.

use super::decide::{empty_scene, next_overlay_tab};
use super::state::{HudWorker, Tick};
use super::surface::Shown;
use crate::hud_cards::next_pending_reprice_tab;

impl HudWorker<'_> {
    /// `F6`: show the next Merchant tab that still has prices to change.
    pub(super) fn cycle_reprice_overlay(&mut self, tick: &mut Tick) {
        self.panels.craft_stash_tab_idx = None;
        self.panels.craft_stash_panel_rect = None;
        self.panels.unveil_exempt_rects.clear();
        if let Some(ref win) = tick.win
            && win.visible_unobstructed
            && let Some(sheet) =
                poe2_core::reprice::load_reprice_sheet(&self.state_dir, &self.league)
        {
            let (pending_tabs, next_target) =
                next_pending_reprice_tab(&sheet, self.panels.reprice_tab_name.as_deref());
            if pending_tabs.is_empty() {
                if self.panels.reprice_empty_banner {
                    tick.clear_reason = Some("reprice_empty_off");
                } else {
                    let banner_scene = poe2_core::models::HudScene {
                        summary_lines: vec!["F6 Reprice: Nothing left to reprice".to_string()],
                        summary_anchor: Some(poe2_core::models::PixelBox::new(28, 88, 320, 40)),
                        ..empty_scene(win.client_box, &self.engine.settings.theme)
                    };
                    match self
                        .hud
                        .show(win.client_box, &banner_scene, "F6 empty banner")
                    {
                        Shown::Drawn => {
                            self.panels.reprice_tab_name = None;
                            self.panels.reprice_empty_banner = true;
                            self.panels.reprice_panel_rect = None;
                            if let Ok(mut snap) = self.web_snap.lock() {
                                snap.hud_visible = true;
                            }
                            tracing::info!("drew F6 banner: Nothing left to reprice");
                        }
                        Shown::DrawFailed => {
                            self.panels.reprice_tab_name = None;
                            self.panels.reprice_empty_banner = false;
                            self.panels.reprice_panel_rect = None;
                            if let Ok(mut snap) = self.web_snap.lock() {
                                snap.hud_visible = false;
                            }
                        }
                        Shown::NoSurface => {}
                    }
                }
            } else if let Some((idx, tab_name)) = next_target {
                self.panels.reprice_empty_banner = false;
                let (scene, panel_rect) = poe2_core::reprice::build_reprice_scene(
                    &sheet,
                    &tab_name,
                    idx,
                    pending_tabs.len(),
                    win.client_box,
                    &self.engine.settings.theme,
                );
                match self.hud.show(win.client_box, &scene, "reprice overlay") {
                    Shown::Drawn => {
                        self.panels.reprice_tab_name = Some(tab_name.clone());
                        self.panels.reprice_panel_rect = Some(panel_rect);
                        if let Ok(mut snap) = self.web_snap.lock() {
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
                        self.panels.reprice_tab_name = None;
                        self.panels.reprice_empty_banner = false;
                        self.panels.reprice_panel_rect = None;
                    }
                    Shown::NoSurface => {}
                }
            } else {
                tick.clear_reason = Some("reprice_cycle_off");
            }
        }
    }

    /// `F7`: show the next Craft Stash tab.
    pub(super) fn cycle_craft_stash_overlay(&mut self, tick: &mut Tick) {
        self.panels.reprice_tab_name = None;
        self.panels.reprice_empty_banner = false;
        self.panels.reprice_panel_rect = None;
        self.panels.unveil_exempt_rects.clear();
        let Some(ref win) = tick.win else {
            tracing::warn!("F7 Craft Stash overlay skipped: PoE2 window unavailable");
            return;
        };
        if !win.visible_unobstructed {
            tracing::info!("F7 Craft Stash overlay skipped: PoE2 window obstructed or minimized");
            return;
        }
        let Some(sheet) =
            poe2_core::craft_stash::load_craft_stash_sheet(&self.state_dir, &self.league)
        else {
            tracing::warn!(
                league = %self.league,
                path = %poe2_merchant::craft_stash_sheet_path(&self.state_dir, &self.league).display(),
                "F7 Craft Stash overlay skipped: craft_stash_sheet.json missing or unreadable"
            );
            return;
        };
        let tabs = sheet.ordered_tabs();
        if tabs.is_empty() {
            tracing::info!(
                league = %self.league,
                "F7 Craft Stash overlay skipped: craft_stash_sheet.json has 0 tabs"
            );
            tick.clear_reason = Some("craft_stash_empty");
        } else {
            let next_idx = next_overlay_tab(self.panels.craft_stash_tab_idx, tabs.len());
            if let Some(idx) = next_idx {
                let tab_name = &tabs[idx];
                let (scene, panel_rect) =
                    poe2_core::craft_stash::build_craft_stash_overlay_frame_with_min_gain(
                        &sheet,
                        tab_name,
                        idx,
                        tabs.len(),
                        win.client_box,
                        &self.engine.settings.theme,
                        self.engine
                            .settings
                            .craft_stash_min_gain_div
                            .max(self.engine.settings.min_craft_net_div),
                    );
                match self.hud.show(win.client_box, &scene, "craft stash overlay") {
                    Shown::Drawn => {
                        self.panels.craft_stash_tab_idx = Some(idx);
                        self.panels.craft_stash_panel_rect = Some(panel_rect);
                        if let Ok(mut snap) = self.web_snap.lock() {
                            snap.hud_visible = true;
                        }
                        tracing::info!(
                            tab = %tab_name,
                            labels = scene.labels.len(),
                            "drew Craft Stash HUD overlay (F7)"
                        );
                    }
                    Shown::DrawFailed => {
                        self.panels.craft_stash_tab_idx = None;
                        self.panels.craft_stash_panel_rect = None;
                    }
                    Shown::NoSurface => {}
                }
            } else {
                tracing::info!("F7 Craft Stash overlay cycled off");
                tick.clear_reason = Some("craft_stash_cycle_off");
            }
        }
    }
}
