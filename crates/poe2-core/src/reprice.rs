//! Merchant Tab Reprice Overlay model & 1440p `HudScene` builder.
//!
//! Reads the per-league exchange file `%LOCALAPPDATA%\poe2-ledger\leagues\<league>\reprice_sheet.json`
//! and maps item `(x, y, w, h)` grid coordinates onto PoE2's left-side 12×12 (or 24×24 quad)
//! stash/merchant panel in 1440p reference coordinates so `CompositionHud` can draw click-through
//! Direct2D price badges directly over the in-game Merchant Tab.

use crate::models::{GameView, HudLabel, HudScene, PixelBox, PriceTier};
use crate::state::{HudTheme, league_state_dir};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Exact measured 1440p reference inner grid of PoE2's left-side 12×12 / 24×24 stash & merchant panel.
pub const DEFAULT_GRID_X: f64 = 22.0;
pub const DEFAULT_GRID_Y: f64 = 168.0;
pub const DEFAULT_GRID_W: f64 = 842.0;
pub const DEFAULT_GRID_H: f64 = 842.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GridRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Default for GridRect {
    fn default() -> Self {
        Self {
            x: DEFAULT_GRID_X,
            y: DEFAULT_GRID_Y,
            width: DEFAULT_GRID_W,
            height: DEFAULT_GRID_H,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepriceTabMeta {
    pub name: String,
    #[serde(default = "default_grid_dim")]
    pub grid: u32,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub cut: usize,
    #[serde(default)]
    pub hold: usize,
    #[serde(default)]
    pub raise: usize,
}

fn default_grid_dim() -> u32 {
    12
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepriceItem {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub base: String,
    pub tab: String,
    pub x: u32,
    pub y: u32,
    #[serde(default = "default_span")]
    pub w: u32,
    #[serde(default = "default_span")]
    pub h: u32,
    pub current_price: String,
    pub new_price: String,
    pub action: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub age_hours: f64,
}

fn default_span() -> u32 {
    1
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RepriceSheet {
    #[serde(default)]
    pub at_utc: String,
    #[serde(default)]
    pub grid_rect: Option<GridRect>,
    #[serde(default)]
    pub tabs: HashMap<String, RepriceTabMeta>,
    #[serde(default)]
    pub items: Vec<RepriceItem>,
    #[serde(default)]
    pub done_ids: Vec<String>,
}

pub fn reprice_sheet_path(state_dir: &Path, league: &str) -> PathBuf {
    league_state_dir(state_dir, league).join("reprice_sheet.json")
}

pub fn load_reprice_sheet(state_dir: &Path, league: &str) -> Option<RepriceSheet> {
    let path = reprice_sheet_path(state_dir, league);
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<RepriceSheet>(&raw).ok()
}

/// Order tabs by actionable (`CUT` + `RAISE`) count descending, then total items descending.
pub fn ordered_tabs(sheet: &RepriceSheet) -> Vec<String> {
    let done: HashSet<&str> = sheet.done_ids.iter().map(String::as_str).collect();
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for it in &sheet.items {
        let entry = counts.entry(it.tab.as_str()).or_insert((0, 0));
        entry.1 += 1;
        let act = it.action.to_ascii_uppercase();
        if (act == "CUT" || act == "RAISE") && !done.contains(it.id.as_str()) {
            entry.0 += 1;
        }
    }
    let mut tabs: Vec<(&str, usize, usize)> = counts
        .into_iter()
        .map(|(name, (actionable, total))| (name, actionable, total))
        .collect();
    tabs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)).then_with(|| a.0.cmp(b.0)));
    tabs.into_iter().map(|(n, _, _)| n.to_string()).collect()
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
    let grid_dim = sheet
        .tabs
        .get(tab_name)
        .map(|t| t.grid.max(12))
        .unwrap_or(12) as f64;
    let cell_w = grid_rect.width / grid_dim;
    let cell_h = grid_rect.height / grid_dim;

    let done: HashSet<&str> = sheet.done_ids.iter().map(String::as_str).collect();
    let mut labels = Vec::new();
    let mut cut_cnt = 0usize;
    let mut raise_cnt = 0usize;
    let mut hold_cnt = 0usize;

    for it in sheet.items.iter().filter(|i| i.tab == tab_name) {
        let is_done = done.contains(it.id.as_str());
        let act = it.action.to_ascii_uppercase();
        if is_done {
            continue;
        }
        let x0 = (grid_rect.x + it.x as f64 * cell_w).round() as i32;
        let y0 = (grid_rect.y + it.y as f64 * cell_h).round() as i32;
        let x1 = (grid_rect.x + (it.x + it.w.max(1)) as f64 * cell_w).round() as i32;
        let y1 = (grid_rect.y + (it.y + it.h.max(1)) as f64 * cell_h).round() as i32;
        let bounds = PixelBox::new(x0, y0, (x1 - x0).max(16), (y1 - y0).max(16));

        match act.as_str() {
            "CUT" => {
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
            "RAISE" => {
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
            _ => {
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
        "REPRICE · Tab \"{tab_name}\" ({}/{}) · {cut_cnt} CUT · {raise_cnt} RAISE · {hold_cnt} HOLD · Alt+R next · Esc clear",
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
            },
        );
        RepriceSheet {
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
