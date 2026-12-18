//! Merchant Tab Reprice Overlay model & 1440p `HudScene` builder.
//!
//! Reads the per-league exchange file `<app_data_root>\leagues\<league>\reprice_sheet.json`
//! (primary `%LOCALAPPDATA%\poe2-crafting-bench\`, fallback `%LOCALAPPDATA%\poe2-ledger\`)
//! and maps item `(x, y, w, h)` grid coordinates onto PoE2's left-side 12×12 (or 24×24 quad)
//! stash/merchant panel in 1440p reference coordinates so `CompositionHud` can draw click-through
//! Direct2D price badges directly over the in-game Merchant Tab.

use crate::models::{GameView, HudLabel, HudScene, PixelBox, PriceTier};
use crate::state::HudTheme;
use poe2_merchant::{DoneState, RepriceAction, reprice_done_path, tile_rect_in_grid};
use std::path::Path;

pub use crate::craft_stash::{build_craft_stash_overlay_frame, load_craft_stash_sheet};
pub use poe2_merchant::{
    DEFAULT_GRID_H, DEFAULT_GRID_W, DEFAULT_GRID_X, DEFAULT_GRID_Y, GridRect, RepriceItem,
    RepriceSheet, RepriceTabMeta, ordered_tabs, reprice_sheet_path,
};

pub fn load_reprice_sheet(state_dir: &Path, league: &str) -> Option<RepriceSheet> {
    let mut sheet = RepriceSheet::load_for_league(state_dir, league)?;
    let done_path = reprice_done_path(state_dir, league);
    if let Ok(done) = DoneState::load(&done_path) {
        sheet.merge_done_state(&done);
    }
    Some(sheet)
}

/// Build a Direct2D `HudScene` overlaying a single merchant tab's items directly on PoE2's grid,
/// plus the screen-space panel bounding box so clicks inside the tab do not dismiss the overlay.
pub fn build_reprice_scene(
    sheet: &RepriceSheet,
    tab_name: &str,
    tab_idx: usize,
    tab_count: usize,
    screen: PixelBox,
    theme: &HudTheme,
) -> (HudScene, PixelBox) {
    let view = GameView::new(screen.width, screen.height);
    let grid_rect = sheet.grid_rect.unwrap_or_default();
    let grid_dim_u32 = sheet.grid_dim_for_tab(tab_name);
    let grid_dim = grid_dim_u32 as f64;

    let done = sheet.done_set();
    let mut labels = Vec::new();
    let mut cut_cnt = 0usize;
    let mut raise_cnt = 0usize;
    let mut hold_cnt = 0usize;

    for it in sheet.items.iter().filter(|i| i.tab == tab_name) {
        if done.contains(it.id.as_str()) {
            continue;
        }
        let rect = tile_rect_in_grid(it, grid_rect, grid_dim_u32);
        let x0 = rect.x.round() as i32;
        let y0 = rect.y.round() as i32;
        let x1 = (rect.x + rect.width).round() as i32;
        let y1 = (rect.y + rect.height).round() as i32;
        let bounds = PixelBox::new(x0, y0, (x1 - x0).max(16), (y1 - y0).max(16));

        match it.parsed_action() {
            RepriceAction::Cut => {
                cut_cnt += 1;
                labels.push(HudLabel {
                    bounds,
                    text: it.new_price.clone(),
                    tier: PriceTier::Divine,
                    mark: Some("CUT".into()),
                    caption: Some(it.name.clone()),
                    highlight: true,
                    unit_hint: Some(format!("{}→", it.current_price)),
                    show_div_icon: false,
                    color: Some("#FF6B63".into()),
                    font_size: Some(if grid_dim > 12.0 { 13.0 } else { 18.0 }),
                    dim: false,
                });
            }
            RepriceAction::Raise => {
                raise_cnt += 1;
                labels.push(HudLabel {
                    bounds,
                    text: it.new_price.clone(),
                    tier: PriceTier::High,
                    mark: Some("RAISE".into()),
                    caption: Some(it.name.clone()),
                    highlight: true,
                    unit_hint: Some(format!("{}→", it.current_price)),
                    show_div_icon: false,
                    color: Some("#7EE887".into()),
                    font_size: Some(if grid_dim > 12.0 { 13.0 } else { 18.0 }),
                    dim: false,
                });
            }
            RepriceAction::Craft | RepriceAction::Hold => {
                hold_cnt += 1;
                labels.push(HudLabel {
                    bounds,
                    text: it.current_price.clone(),
                    tier: PriceTier::Low,
                    mark: None,
                    caption: None,
                    highlight: false,
                    unit_hint: None,
                    show_div_icon: false,
                    color: Some("#8D8070".into()),
                    font_size: Some(if grid_dim > 12.0 { 9.5 } else { 11.5 }),
                    dim: true,
                });
            }
        }
    }

    let summary_line = format!(
        "REPRICE · Tab \"{tab_name}\" ({}/{}) · {cut_cnt} CUT · {raise_cnt} RAISE · {hold_cnt} HOLD · F6 next · Esc clear",
        tab_idx + 1,
        tab_count.max(1)
    );
    let summary_anchor = PixelBox::new(
        grid_rect.x.round() as i32,
        (grid_rect.y - 44.0).max(8.0).round() as i32,
        grid_rect.width.round() as i32,
        36,
    );

    // Screen-space bounding rect covering the Merchant Tab + header so clicking items inside
    // to reprice them never dismisses the overlay.
    let panel_x = ((grid_rect.x - 16.0).max(0.0) * view.scale).round() as i32 + view.crop_left + screen.x;
    let panel_y = ((grid_rect.y - 120.0).max(0.0) * view.scale).round() as i32 + screen.y;
    let panel_w = ((grid_rect.width + 64.0) * view.scale).round() as i32;
    let panel_h = ((grid_rect.height + 240.0) * view.scale).round() as i32;
    let panel_screen_rect = PixelBox::new(panel_x, panel_y, panel_w, panel_h);

    let scene = HudScene {
        screen,
        scale: view.scale,
        crop_left: view.crop_left,
        labels,
        summary_lines: vec![summary_line],
        summary_anchor: Some(summary_anchor),
        cutouts: Vec::new(),
        upgrade_card: None,
        theme: theme.clone(),
    };
    (scene, panel_screen_rect)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn sample_sheet() -> RepriceSheet {
        let mut tabs = HashMap::new();
        tabs.insert(
            "Boots".into(),
            RepriceTabMeta {
                name: "Boots".into(),
                grid: 12,
                total: 2,
                cut: 1,
                hold: 1,
                raise: 0,
                craft: 0,
            },
        );
        tabs.insert(
            "2+d".into(),
            RepriceTabMeta {
                name: "2+d".into(),
                grid: 12,
                total: 2,
                cut: 2,
                hold: 0,
                raise: 0,
                craft: 0,
            },
        );
        RepriceSheet {
            schema_version: None,
            at_utc: "2026-12-17T09:00:00Z".into(),
            grid_rect: None,
            tabs,
            items: vec![
                RepriceItem {
                    id: "a".into(),
                    name: "Ghoul Road".into(),
                    base: "Sekhema Sandals".into(),
                    tab: "Boots".into(),
                    x: 0,
                    y: 0,
                    w: 2,
                    h: 2,
                    current_price: "12d".into(),
                    new_price: "11d".into(),
                    action: "CUT".into(),
                    reason: "Slow 10h".into(),
                    age_hours: 10.0,
                },
                RepriceItem {
                    id: "b".into(),
                    name: "Hold Boot".into(),
                    base: "Bound Sandals".into(),
                    tab: "Boots".into(),
                    x: 2,
                    y: 0,
                    w: 2,
                    h: 2,
                    current_price: "5d".into(),
                    new_price: "5d".into(),
                    action: "HOLD".into(),
                    reason: "Fresh".into(),
                    age_hours: 1.0,
                },
                RepriceItem {
                    id: "c".into(),
                    name: "Storm Bind".into(),
                    base: "Wide Belt".into(),
                    tab: "2+d".into(),
                    x: 4,
                    y: 8,
                    w: 2,
                    h: 1,
                    current_price: "4d".into(),
                    new_price: "95c".into(),
                    action: "CUT".into(),
                    reason: "Slow".into(),
                    age_hours: 10.0,
                },
                RepriceItem {
                    id: "d".into(),
                    name: "Victory Call".into(),
                    base: "Tasalian Focus".into(),
                    tab: "2+d".into(),
                    x: 10,
                    y: 2,
                    w: 2,
                    h: 2,
                    current_price: "30d".into(),
                    new_price: "27d".into(),
                    action: "CUT".into(),
                    reason: "Trim".into(),
                    age_hours: 5.0,
                },
            ],
            done_ids: Vec::new(),
        }
    }

    #[test]
    fn ordered_tabs_prioritizes_highest_cut_count() {
        let sheet = sample_sheet();
        let order = ordered_tabs(&sheet);
        assert_eq!(order, vec!["2+d".to_string(), "Boots".to_string()]);
    }

    #[test]
    fn build_scene_maps_exact_1440p_grid_and_highlights_cuts() {
        let sheet = sample_sheet();
        let screen = PixelBox::new(0, 0, 2560, 1440);
        let (scene, panel) =
            build_reprice_scene(&sheet, "Boots", 1, 2, screen, &HudTheme::default());
        assert_eq!(scene.labels.len(), 2);
        let cut = scene.labels.iter().find(|l| l.highlight).expect("CUT label");
        assert_eq!(cut.text, "11d");
        assert_eq!(cut.unit_hint.as_deref(), Some("12d→"));
        assert_eq!(cut.bounds.x, 22);
        assert_eq!(cut.bounds.y, 168);
        assert_eq!(cut.bounds.width, 140);
        assert_eq!(cut.bounds.height, 140);
        assert!(panel.holds(400, 500));
        assert!(!panel.holds(1600, 500));
    }
}
