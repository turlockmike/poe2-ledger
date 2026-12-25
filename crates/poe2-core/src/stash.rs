//! Special stash tab detector, slot reader, stack-count integrator, and icon identifier.
//! Exact Rust port of `StashTab.cs` and `StashIdentifier.cs`, extended with stack counts.

use crate::models::{
    Catalog, ItemGround, PixelBox, REFERENCE_HEIGHT, REFERENCE_WIDTH, UiMode, slot_lettering_mask,
};
use crate::stack_digits::StackDigitReader;
use poe2_cv::{
    ImageBgr, ImageF32, ImageGray, Interpolation, MatchMethod, Rect, StructuringElement,
    bitwise_and, bitwise_not, count_non_zero, cvt_bgr_to_gray, dilate_gray, draw_rect_filled_gray,
    gaussian_blur_f32, imread_bgra, imread_gray, match_template_bgr, match_template_bgr_masked,
    mean_bgr, min_max_loc, resize_bgr, resize_bgra_area, resize_gray,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const HEIGHT_TOLERANCE: i32 = 30;
const SHRINK: usize = 4;
const TILES_ACROSS: usize = 5;
const MINIMUM_TILE_PIXELS: usize = 30;
const SLOT_MASK_MARGIN: i32 = 12;
const BEST_TILES: f64 = 0.4;
pub const MINIMUM_SCORE: f64 = 0.75;
const BLANK_SCORE: f64 = 0.60;
const CONTROLLER_NARROWER: i32 = 5;
const FOLDER_DROP: i32 = 47;
const MINIMUM_GLOW_LEAD: f64 = 25.0;
const MINIMUM_LIT_GLOW: f64 = 70.0;
const MINIMUM_FULL_SCORE: f64 = 0.60;
const SLOT_INSET: i32 = 5;
const RING: usize = 6;
const MINIMUM_BLUE: f64 = 0.05;
const MINIMUM_BRIGHT: u8 = 130;
/// Solid item-ground fallback for dark icons (e.g. Collarbones, Gnawed Rib, Wolf/Stag Idols):
/// empty stash frames max out at `blue <= 0.30` and `bright <= 68`, whereas occupied dark items
/// fill >65% of the perimeter ring with blue item ground and reach `bright >= 100`.
const DARK_ITEM_BLUE: f64 = 0.45;
const DARK_ITEM_BRIGHT: u8 = 85;
const BRIGHT_PERCENTILE_SHARE: usize = 20;
const EVIDENCE_SHARE: f64 = 0.30;
const LABEL_PARTS: usize = 3;
const COVERED_BELOW: f64 = 0.35;
const COVERED_QUARTER_BELOW: f64 = 0.40;
const RING_COVERED_BELOW: f64 = 0.85;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Region {
    x: i32,
    y: i32,
    #[serde(default)]
    width: i32,
    #[serde(default)]
    height: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SlotSpec {
    x: f64,
    y: f64,
    w: i32,
    h: i32,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    free: bool,
    #[serde(default)]
    alternatives: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubtabSpec {
    active: Region,
    #[serde(default)]
    other: Option<Region>,
    #[serde(default)]
    others: Option<Vec<Region>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TabSpec {
    kind: String,
    template: String,
    #[serde(default)]
    extra_templates: Vec<String>,
    categories: Vec<String>,
    slots: Vec<SlotSpec>,
    #[serde(default)]
    masks: Option<Vec<Region>>,
    #[serde(default)]
    active_subtab: Option<SubtabSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Layout {
    template_area: Region,
    controller_offset: Region,
    tabs: Vec<TabSpec>,
}

#[derive(Debug, Clone)]
struct Tile {
    pixels: Vec<u32>,
    values: Vec<f32>,
}

#[derive(Debug, Clone)]
struct TemplateVariant {
    tiles: Vec<Tile>,
    full: Vec<Tile>,
}

#[derive(Debug, Clone)]
struct TabModel {
    spec: TabSpec,
    variants: Vec<TemplateVariant>,
}

impl TabModel {
    fn best_score(&self, img_hp: &[f32]) -> (f64, &TemplateVariant) {
        let mut best_s = f64::NEG_INFINITY;
        let mut best_v = &self.variants[0];
        for v in &self.variants {
            let s = score_tiles(img_hp, &v.tiles, BEST_TILES);
            if s > best_s {
                best_s = s;
                best_v = v;
            }
        }
        (best_s, best_v)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StashTabWindow {
    pub kind: String,
    pub mode: UiMode,
    pub offset_x: i32,
    pub offset_y: i32,
    pub anchor_score: f64,
    #[serde(default)]
    pub window_box: PixelBox,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StashSlot {
    pub index: usize,
    pub name: Option<String>,
    pub bounds: PixelBox,
    pub present: bool,
    pub blue: f64,
    #[serde(default)]
    pub bright: u8,
    pub free: bool,
    pub named_by: Option<String>,
    pub alternatives: Option<Vec<String>>,
    pub covered: bool,
    /// Stack count read from top-left digits (`Some(1)` when present with no count drawn).
    pub stack_count: Option<u32>,
}

pub struct StashTabReader {
    layout: Layout,
    tabs: Vec<TabModel>,
    blank: Vec<Vec<Tile>>,
    width: usize,
    height: usize,
    digits: Option<StackDigitReader>,
    last_placement: AtomicUsize,
}

impl StashTabReader {
    pub fn load(ui_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let ui_dir = ui_dir.as_ref();
        let raw = std::fs::read_to_string(ui_dir.join("stash-tabs.json"))?;
        let layout: Layout = serde_json::from_str(&raw)?;
        let a = &layout.template_area;
        if a.width <= 0 || a.height <= 0 {
            anyhow::bail!(
                "invalid stash-tabs.json template_area dimensions: {}x{}",
                a.width,
                a.height
            );
        }
        let width = a.width as usize / SHRINK;
        let height = a.height as usize / SHRINK;
        if width == 0 || height == 0 {
            anyhow::bail!(
                "stash-tabs.json template_area {}x{} is smaller than shrink factor {}",
                a.width,
                a.height,
                SHRINK
            );
        }

        let tabs: Vec<TabModel> = layout
            .tabs
            .par_iter()
            .map(|spec| -> anyhow::Result<TabModel> {
                let template_names: Vec<&str> = std::iter::once(spec.template.as_str())
                    .chain(spec.extra_templates.iter().map(String::as_str))
                    .collect();
                let mut variants = Vec::with_capacity(template_names.len());
                for tmpl_name in template_names {
                    let full = imread_gray(ui_dir.join(tmpl_name))?;
                    let mut full_mask = ImageGray::new(full.width, full.height, 255);
                    for s in &spec.slots {
                        let rx =
                            (s.x - s.w as f64 / 2.0 - SLOT_MASK_MARGIN as f64) as i32 - a.x;
                        let ry =
                            (s.y - s.h as f64 / 2.0 - SLOT_MASK_MARGIN as f64) as i32 - a.y;
                        draw_rect_filled_gray(
                            &mut full_mask,
                            Rect::new(
                                rx,
                                ry,
                                s.w + 2 * SLOT_MASK_MARGIN,
                                s.h + 2 * SLOT_MASK_MARGIN,
                            ),
                            0,
                        );
                    }
                    if let Some(masks) = &spec.masks {
                        for m in masks {
                            draw_rect_filled_gray(
                                &mut full_mask,
                                Rect::new(m.x - a.x, m.y - a.y, m.width, m.height),
                                0,
                            );
                        }
                    }
                    let hp = high_pass(&full, width, height);
                    let mask_small = resize_gray(&full_mask, width, height, Interpolation::Nearest);
                    let tiles = build_tiles(&hp, width, height, |x, y| mask_small.get(x, y) != 0);
                    let full_tiles = build_tiles(&hp, width, height, |_, _| true);
                    variants.push(TemplateVariant {
                        tiles,
                        full: full_tiles,
                    });
                }
                Ok(TabModel {
                    spec: spec.clone(),
                    variants,
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;

        let mut blank = Vec::new();
        for fname in ["stash-blank.png", "stash-blank-keyboard.png"] {
            let p = ui_dir.join(fname);
            if p.exists() {
                let g = imread_gray(p)?;
                let hp = high_pass(&g, width, height);
                blank.push(build_tiles(&hp, width, height, |_, _| true));
            }
        }

        let digits_dir = ui_dir.join("stack-digits");
        let digits = if digits_dir.is_dir() {
            StackDigitReader::load(digits_dir).ok()
        } else {
            None
        };

        Ok(Self {
            layout,
            tabs,
            blank,
            width,
            height,
            digits,
            last_placement: AtomicUsize::new(0),
        })
    }

    pub fn categories_of(&self, kind: &str) -> &[String] {
        self.tabs
            .iter()
            .find(|t| t.spec.kind == kind)
            .map(|t| t.spec.categories.as_slice())
            .unwrap_or(&[])
    }

    pub fn tab_kinds(&self) -> Vec<&str> {
        self.tabs.iter().map(|t| t.spec.kind.as_str()).collect()
    }

    pub fn digits(&self) -> Option<&StackDigitReader> {
        self.digits.as_ref()
    }

    /// Diagnostic helper: return top-N tab correlation scores across all placements even if below threshold.
    pub fn diagnose_top_scores(&self, bgr: &ImageBgr, top_n: usize) -> Vec<(String, UiMode, i32, i32, f64, f64)> {
        let a = &self.layout.template_area;
        let mut scores = Vec::new();
        let placements = self.placements(bgr.width as i32);
        let hint = self.last_placement.load(Ordering::Relaxed) % placements.len();
        let order = [hint, (hint + 1) % 3, (hint + 2) % 3];

        for idx in order {
            let (mode, dx, dy) = placements[idx];
            let roi = Rect::new(a.x + dx, a.y + dy, a.width, a.height);
            if roi.x < 0
                || roi.y < 0
                || roi.right() > bgr.width as i32
                || roi.bottom() > bgr.height as i32
            {
                continue;
            }
            let crop_bgr = bgr.crop(roi);
            let gray = cvt_bgr_to_gray(&crop_bgr);
            let img_hp = high_pass(&gray, self.width, self.height);
            let blank_max = self
                .blank
                .iter()
                .map(|bt| score_tiles(&img_hp, bt, 1.0))
                .fold(0.0f64, f64::max);
            for tab in &self.tabs {
                let (s, _) = tab.best_score(&img_hp);
                scores.push((tab.spec.kind.clone(), mode, dx, dy, s, blank_max));
            }
        }
        scores.sort_by(|x, y| y.4.total_cmp(&x.4));
        scores.truncate(top_n);
        scores
    }

    fn placements(&self, img_w: i32) -> [(UiMode, i32, i32); 3] {
        let wider = img_w - REFERENCE_WIDTH;
        let shift = if wider >= 0 {
            wider / 2
        } else {
            CONTROLLER_NARROWER
        };
        [
            (UiMode::KeyboardMouse, 0, 0),
            (
                UiMode::Controller,
                self.layout.controller_offset.x + shift,
                self.layout.controller_offset.y,
            ),
            (UiMode::KeyboardMouse, 0, FOLDER_DROP),
        ]
    }

    pub fn locate(&self, bgr: &ImageBgr) -> Option<StashTabWindow> {
        if (bgr.height as i32 - REFERENCE_HEIGHT).abs() > HEIGHT_TOLERANCE {
            return None;
        }
        let a = &self.layout.template_area;
        let mut best: Option<(StashTabWindow, f64)> = None;

        let placements = self.placements(bgr.width as i32);
        let hint = self.last_placement.load(Ordering::Relaxed) % placements.len();
        let order = [hint, (hint + 1) % 3, (hint + 2) % 3];

        for idx in order {
            let (mode, dx, dy) = placements[idx];
            let roi = Rect::new(a.x + dx, a.y + dy, a.width, a.height);
            if roi.x < 0
                || roi.y < 0
                || roi.right() > bgr.width as i32
                || roi.bottom() > bgr.height as i32
            {
                continue;
            }
            let crop_bgr = bgr.crop(roi);
            let gray = cvt_bgr_to_gray(&crop_bgr);
            let img_hp = high_pass(&gray, self.width, self.height);

            // Reject bare stash ground between tabs
            if self
                .blank
                .iter()
                .any(|bt| score_tiles(&img_hp, bt, 1.0) >= BLANK_SCORE)
            {
                continue;
            }

            for tab in &self.tabs {
                let (s, variant) = tab.best_score(&img_hp);
                if s < MINIMUM_SCORE {
                    continue;
                }
                let mut rank = s;
                if let Some(sub) = &tab.spec.active_subtab {
                    let active = glow(bgr, &sub.active, dx, dy);
                    let others_slice: Vec<&Region> = if let Some(os) = &sub.others {
                        os.iter().collect()
                    } else if let Some(o) = &sub.other {
                        vec![o]
                    } else {
                        vec![]
                    };
                    let other = others_slice
                        .iter()
                        .map(|r| glow(bgr, r, dx, dy))
                        .fold(f64::NEG_INFINITY, f64::max);
                    if active - other < MINIMUM_GLOW_LEAD {
                        if active.max(other) >= MINIMUM_LIT_GLOW {
                            continue;
                        }
                        rank = score_tiles(&img_hp, &variant.full, BEST_TILES);
                        if rank < MINIMUM_FULL_SCORE {
                            continue;
                        }
                    }
                }
                if best.as_ref().is_none_or(|(_, br)| rank > *br) {
                    let mut min_x = a.x + dx;
                    let mut min_y = a.y + dy;
                    let mut max_x = a.x + dx + a.width;
                    let mut max_y = a.y + dy + a.height;
                    for s_spec in &tab.spec.slots {
                        let sx0 = s_spec.x.round() as i32 + dx - s_spec.w / 2;
                        let sy0 = s_spec.y.round() as i32 + dy - s_spec.h / 2;
                        min_x = min_x.min(sx0);
                        min_y = min_y.min(sy0);
                        max_x = max_x.max(sx0 + s_spec.w);
                        max_y = max_y.max(sy0 + s_spec.h);
                    }
                    let window_box =
                        PixelBox::new(min_x, min_y, (max_x - min_x).max(0), (max_y - min_y).max(0));
                    best = Some((
                        StashTabWindow {
                            kind: tab.spec.kind.clone(),
                            mode,
                            offset_x: dx,
                            offset_y: dy,
                            anchor_score: s,
                            window_box,
                        },
                        rank,
                    ));
                }
            }
            if let Some((ref best_w, best_r)) = best
                && best_r >= 0.90
                && best_w.mode == mode
            {
                // High-confidence hit on this placement: remember it for next frame and skip others!
                self.last_placement.store(idx, Ordering::Relaxed);
                break;
            }
        }

        if let Some((ref best_w, _)) = best {
            for (idx, &(m, dx, dy)) in placements.iter().enumerate() {
                if m == best_w.mode && dx == best_w.offset_x && dy == best_w.offset_y {
                    self.last_placement.store(idx, Ordering::Relaxed);
                    break;
                }
            }
        }
        best.map(|(w, _)| w)
    }

    /// Screen-space rectangle of the active stash tab's template area (for fast 60Hz close detection).
    pub fn template_screen_rect(
        &self,
        win: &StashTabWindow,
        screen_box: PixelBox,
        scale: f64,
        crop_left: i32,
    ) -> PixelBox {
        let a = &self.layout.template_area;
        let x = screen_box.x + crop_left + ((a.x + win.offset_x) as f64 * scale).round() as i32;
        let y = screen_box.y + ((a.y + win.offset_y) as f64 * scale).round() as i32;
        let w = (a.width as f64 * scale).round().max(1.0) as i32;
        let h = (a.height as f64 * scale).round().max(1.0) as i32;
        PixelBox::new(x, y, w, h)
    }

    /// Ultra-fast (~0.5ms) check verifying whether a single already-active stash tab is still open
    /// given a sub-rect capture of `template_screen_rect`.
    pub fn is_tab_still_present(&self, template_crop_bgr: &ImageBgr, kind: &str) -> bool {
        if template_crop_bgr.is_empty() {
            return false;
        }
        let Some(tab) = self.tabs.iter().find(|t| t.spec.kind == kind) else {
            return false;
        };
        let gray = cvt_bgr_to_gray(template_crop_bgr);
        let img_hp = high_pass(&gray, self.width, self.height);
        if self
            .blank
            .iter()
            .any(|bt| score_tiles(&img_hp, bt, 1.0) >= BLANK_SCORE)
        {
            return false;
        }
        tab.best_score(&img_hp).0 >= MINIMUM_SCORE
    }

    pub fn read(&self, bgr: &ImageBgr, window: &StashTabWindow) -> Vec<StashSlot> {
        let Some(tab) = self.tabs.iter().find(|t| t.spec.kind == window.kind) else {
            return Vec::new();
        };
        let dx = window.offset_x;
        let dy = window.offset_y;

        struct RawSlot {
            index: usize,
            spec: SlotSpec,
            bounds: PixelBox,
            present: bool,
            blue: f64,
            bright: u8,
            crop: Option<ImageBgr>,
        }

        let mut raw_slots = Vec::with_capacity(tab.spec.slots.len());
        let mut present_grounds = Vec::new();

        for (index, s) in tab.spec.slots.iter().enumerate() {
            let bx = s.x.round() as i32 + dx - s.w / 2;
            let by = s.y.round() as i32 + dy - s.h / 2;
            let bounds = PixelBox::new(bx, by, s.w, s.h);
            let inner = Rect::new(
                bx + SLOT_INSET,
                by + SLOT_INSET,
                (s.w - 2 * SLOT_INSET).max(1),
                (s.h - 2 * SLOT_INSET).max(1),
            )
            .intersect(bgr.bounds());

            if inner.is_empty() {
                raw_slots.push(RawSlot {
                    index,
                    spec: s.clone(),
                    bounds,
                    present: false,
                    blue: 0.0,
                    bright: 0,
                    crop: None,
                });
                continue;
            }

            let crop = bgr.crop(inner);
            let (blue_share, ground_bright) = ring_stats(&crop, None);
            let bright = bright_percentile(&crop);
            let present = (blue_share >= MINIMUM_BLUE && bright >= MINIMUM_BRIGHT)
                || (blue_share >= DARK_ITEM_BLUE && bright >= DARK_ITEM_BRIGHT);
            if present && ground_bright > 0.0 {
                present_grounds.push(ground_bright);
            }
            raw_slots.push(RawSlot {
                index,
                spec: s.clone(),
                bounds,
                present,
                blue: blue_share,
                bright,
                crop: present.then_some(crop),
            });
        }

        present_grounds.sort_by(|a, b| a.total_cmp(b));
        let usual = if present_grounds.len() >= 3 {
            present_grounds[present_grounds.len() / 2]
        } else {
            0.0
        };

        let mut out = Vec::with_capacity(raw_slots.len());
        for rs in raw_slots {
            let mut covered = false;
            let mut stack_count = None;

            if rs.present {
                if usual > 0.0
                    && let Some(crop) = rs.crop.as_ref()
                {
                    let lettering = slot_lettering_mask(crop, 6);
                    let strip_val = bottom_strip_value(crop, &lettering, usual);
                    let (_, ring_bright) = ring_stats(crop, Some(&lettering));
                    covered = strip_val < usual
                        || (ring_bright >= 0.0 && ring_bright < usual * RING_COVERED_BELOW);
                }

                // Skip stack digit OCR when slot is covered by a tooltip/occluder
                if !covered {
                    stack_count = if let Some(dr) = &self.digits {
                        Some(dr.read_slot(bgr, rs.bounds.to_rect()).unwrap_or(1))
                    } else {
                        Some(1)
                    };
                }
            }

            out.push(StashSlot {
                index: rs.index,
                name: rs.spec.name,
                bounds: rs.bounds,
                present: rs.present,
                blue: rs.blue,
                bright: rs.bright,
                free: rs.spec.free,
                named_by: None,
                alternatives: rs.spec.alternatives,
                covered,
                stack_count,
            });
        }
        out
    }
}

fn high_pass(gray: &ImageGray, w: usize, h: usize) -> Vec<f32> {
    let small = resize_gray(gray, w, h, Interpolation::Area);
    let f = ImageF32 {
        width: w,
        height: h,
        data: small.data.into_iter().map(|v| v as f32).collect(),
    };
    let blurred = gaussian_blur_f32(&f, 0, 2.0);
    f.data
        .iter()
        .zip(&blurred.data)
        .map(|(&a, &b)| a - b)
        .collect()
}

fn build_tiles<F>(hp: &[f32], w: usize, h: usize, allow: F) -> Vec<Tile>
where
    F: Fn(usize, usize) -> bool,
{
    let mut tiles = Vec::new();
    for ty in 0..TILES_ACROSS {
        let y0 = ty * h / TILES_ACROSS;
        let y1 = (ty + 1) * h / TILES_ACROSS;
        for tx in 0..TILES_ACROSS {
            let x0 = tx * w / TILES_ACROSS;
            let x1 = (tx + 1) * w / TILES_ACROSS;
            let mut pixels = Vec::new();
            let mut vals = Vec::new();
            for y in y0..y1 {
                for x in x0..x1 {
                    if allow(x, y) {
                        let idx = y * w + x;
                        pixels.push(idx as u32);
                        vals.push(hp[idx]);
                    }
                }
            }
            if pixels.len() < MINIMUM_TILE_PIXELS {
                continue;
            }
            let mean = vals.iter().sum::<f32>() / vals.len() as f32;
            let mut norm2 = 0.0f32;
            for v in &mut vals {
                *v -= mean;
                norm2 += *v * *v;
            }
            let inv = 1.0 / (norm2.sqrt() + 1e-6);
            for v in &mut vals {
                *v *= inv;
            }
            tiles.push(Tile {
                pixels,
                values: vals,
            });
        }
    }
    tiles
}

fn score_tiles(img_hp: &[f32], tiles: &[Tile], share: f64) -> f64 {
    const MAX_TILES: usize = TILES_ACROSS * TILES_ACROSS;
    let count = tiles.len().min(MAX_TILES);
    if count == 0 {
        return 0.0;
    }
    let mut scores = [0.0f64; MAX_TILES];
    for (dst, tile) in scores[..count].iter_mut().zip(tiles.iter()) {
        let n = tile.pixels.len() as f32;
        let mut mean = 0.0f32;
        for &idx in &tile.pixels {
            mean += img_hp[idx as usize];
        }
        mean /= n;
        let mut dot = 0.0f32;
        let mut norm2 = 0.0f32;
        for (&idx, &tv) in tile.pixels.iter().zip(&tile.values) {
            let v = img_hp[idx as usize] - mean;
            dot += v * tv;
            norm2 += v * v;
        }
        *dst = if norm2 > 0.0 {
            (dot / norm2.sqrt()) as f64
        } else {
            0.0
        };
    }
    let slice = &mut scores[..count];
    slice.sort_by(|a, b| a.total_cmp(b));
    let take = ((count as f64 * share).ceil() as usize).clamp(1, count);
    let start = count - take;
    slice[start..].iter().sum::<f64>() / take as f64
}

fn glow(bgr: &ImageBgr, reg: &Region, dx: i32, dy: i32) -> f64 {
    let crop = bgr.crop(Rect::new(reg.x + dx, reg.y + dy, reg.width, reg.height));
    if crop.is_empty() {
        return f64::NEG_INFINITY;
    }
    let m = mean_bgr(&crop, None);
    m[2] - m[0] // mean(R) - mean(B)
}

fn ring_stats(crop: &ImageBgr, exclude_mask: Option<&ImageGray>) -> (f64, f64) {
    let w = crop.width;
    let h = crop.height;
    let mut total = 0usize;
    let mut matched = 0usize;
    let mut brights = Vec::new();
    for y in 0..h {
        let in_y_ring = y < RING || y + RING >= h;
        for x in 0..w {
            if !in_y_ring && x >= RING && x + RING < w {
                continue;
            }
            if let Some(m) = exclude_mask
                && m.get(x, y) != 0
            {
                continue;
            }
            total += 1;
            let p = crop.get(x, y);
            if ItemGround::is_any(p) {
                matched += 1;
                brights.push(p[0].max(p[1]).max(p[2]));
            }
        }
    }
    let share = if total == 0 {
        0.0
    } else {
        matched as f64 / total as f64
    };
    let med = if brights.is_empty() {
        -1.0
    } else {
        brights.sort_unstable();
        brights[brights.len() / 2] as f64
    };
    (share, med)
}

fn bright_percentile(crop: &ImageBgr) -> u8 {
    let mut hist = [0usize; 256];
    for p in crop.data.chunks_exact(3) {
        hist[p[0].max(p[1]).max(p[2]) as usize] += 1;
    }
    let target = (crop.width * crop.height) / BRIGHT_PERCENTILE_SHARE;
    let mut count = 0usize;
    for v in (0..=255).rev() {
        count += hist[v];
        if count > target {
            return v as u8;
        }
    }
    0
}

fn bottom_strip_value(crop: &ImageBgr, lettering: &ImageGray, usual: f64) -> f64 {
    let w = crop.width;
    let h = crop.height;
    let y0 = h.saturating_sub(RING);
    let strip_area = w * (h - y0);
    let mut all_vals = Vec::new();
    let mut part_vals = [Vec::new(), Vec::new(), Vec::new()];
    let part_w = (w / LABEL_PARTS).max(1);

    for y in y0..h {
        for x in 0..w {
            if lettering.get(x, y) != 0 {
                continue;
            }
            let p = crop.get(x, y);
            let v = p[0].max(p[1]).max(p[2]);
            all_vals.push(v);
            let pi = (x / part_w).min(LABEL_PARTS - 1);
            part_vals[pi].push(v);
        }
    }
    if (all_vals.len() as f64) < (strip_area as f64) * EVIDENCE_SHARE {
        return f64::INFINITY;
    }
    all_vals.sort_unstable();
    let mut part_meds = [f64::INFINITY; LABEL_PARTS];
    for (dst, pv) in part_meds.iter_mut().zip(part_vals.iter_mut()) {
        if !pv.is_empty() {
            pv.sort_unstable();
            *dst = pv[pv.len() / 2] as f64;
        }
    }
    // A rectangular tooltip/dialog overlapping a ~60px slot always covers at least one outer
    // corner (left or right third). If BOTH outer thirds remain at full item-ground brightness
    // (>= 0.70 * usual), any darkening in the center third is centered item artwork (e.g.
    // Crystallised Corruption's dark circular rim), never an occluding tooltip.
    if usual > 0.0 && part_meds[0] >= usual * 0.70 && part_meds[2] >= usual * 0.70 {
        return f64::INFINITY;
    }
    let quarter = all_vals[all_vals.len() / 4] as f64 / COVERED_QUARTER_BELOW;
    let mut darkest_part = f64::INFINITY;
    for med in part_meds {
        if med.is_finite() {
            darkest_part = darkest_part.min(med / COVERED_BELOW);
        }
    }
    darkest_part.min(quarter)
}

// ----------------------------------------------------------------------------- StashIdentifier

struct PreparedArt {
    bgr: ImageBgr,
    mask: ImageGray,
    dilated: ImageGray,
    art_px: usize,
}

pub struct StashIdentifier {
    catalog_dir: PathBuf,
    image_paths: HashMap<String, PathBuf>,
    item_dims: HashMap<String, (i32, i32)>,
    thumb_cache: HashMap<String, Vec<f32>>,
    art_cache: HashMap<(String, usize), PreparedArt>,
    slot_cache: HashMap<String, Option<String>>,
}

impl StashIdentifier {
    pub fn new(catalog: &Catalog, catalog_dir: impl AsRef<Path>) -> Self {
        let dir = catalog_dir.as_ref().to_path_buf();
        let mut image_paths = HashMap::new();
        let mut item_dims = HashMap::new();
        for item in &catalog.items {
            image_paths
                .entry(item.name_en.clone())
                .or_insert_with(|| dir.join(&item.image));
            item_dims
                .entry(item.name_en.clone())
                .or_insert((item.width, item.height));
        }
        Self {
            catalog_dir: dir,
            image_paths,
            item_dims,
            thumb_cache: HashMap::new(),
            art_cache: HashMap::new(),
            slot_cache: HashMap::new(),
        }
    }

    pub fn is_1x1(&self, name: &str) -> bool {
        self.item_dims
            .get(name)
            .is_some_and(|&(w, h)| w == 1 && h == 1)
    }

    pub fn catalog_dir(&self) -> &Path {
        &self.catalog_dir
    }

    pub fn clear_slot_cache(&mut self) {
        self.slot_cache.clear();
    }

    /// Decode missing 12×12 candidate thumbnails in parallel (432 bytes each, never populates full art_cache).
    fn ensure_thumbs(&mut self, candidates: &[String]) {
        let missing: Vec<(String, PathBuf)> = candidates
            .iter()
            .filter(|c| !self.thumb_cache.contains_key(c.as_str()))
            .filter_map(|c| Some((c.clone(), self.image_paths.get(c)?.clone())))
            .collect();
        if missing.is_empty() {
            return;
        }
        let decoded: Vec<(String, Vec<f32>)> = missing
            .into_par_iter()
            .filter_map(|(name, path)| {
                let (bgra, _) = imread_bgra(&path).ok()?;
                let small = resize_bgra_area(&bgra, 12, 12);
                let bgr = small.composite_over([55, 14, 14]);
                Some((name, thumb_vector(&bgr)))
            })
            .collect();
        for (name, thumb) in decoded {
            self.thumb_cache.insert(name, thumb);
        }
    }

    fn build_prepared_art(path: &Path, size: usize) -> Option<PreparedArt> {
        let (bgra, _) = imread_bgra(path).ok()?;
        let resized = resize_bgra_area(&bgra, size, size);
        let bgr = resized.composite_over([55, 14, 14]);
        let alpha = resized.alpha_channel();
        let mask_data = alpha
            .data
            .iter()
            .map(|&a| if a > 160 { 255 } else { 0 })
            .collect();
        let mask = ImageGray {
            width: size,
            height: size,
            data: mask_data,
        };
        let art_px = count_non_zero(&mask);
        let dilated = dilate_gray(&mask, StructuringElement::Ellipse, 5, 5);
        Some(PreparedArt {
            bgr,
            mask,
            dilated,
            art_px,
        })
    }

    fn ensure_art_batch(&mut self, names: &[String], sizes: &[usize]) {
        // Evict BEFORE computing `missing` so candidates that were already cached before the
        // clear are rebuilt rather than silently missing from `art_cache` (which caused free
        // slot #8+ to score -1.0 for previously seen items like Sanguine Iron!).
        let needed = names.len().saturating_mul(sizes.len());
        if self.art_cache.len() + needed > 512 {
            self.art_cache.clear();
        }
        let missing: Vec<(String, usize, PathBuf)> = names
            .iter()
            .flat_map(|n| sizes.iter().map(move |&sz| (n, sz)))
            .filter(|(n, sz)| !self.art_cache.contains_key(&(n.to_string(), *sz)))
            .filter_map(|(n, sz)| Some((n.clone(), sz, self.image_paths.get(n)?.clone())))
            .collect();
        if missing.is_empty() {
            return;
        }
        let built: Vec<((String, usize), PreparedArt)> = missing
            .into_par_iter()
            .filter_map(|(name, sz, path)| {
                let art = Self::build_prepared_art(&path, sz)?;
                Some(((name, sz), art))
            })
            .collect();
        for (k, v) in built {
            self.art_cache.insert(k, v);
        }
    }

    fn prepare_art(&mut self, name: &str, size: usize) -> Option<&PreparedArt> {
        let key = (name.to_string(), size);
        if !self.art_cache.contains_key(&key) {
            if self.art_cache.len() >= 256 {
                self.art_cache.clear();
            }
            let path = self.image_paths.get(name)?.clone();
            let art = Self::build_prepared_art(&path, size)?;
            self.art_cache.insert(key.clone(), art);
        }
        self.art_cache.get(&key)
    }

    fn score_prepared(
        slot_roi: &ImageBgr,
        keep: &ImageGray,
        slot: PixelBox,
        sizes: &[usize],
        arts: &[Option<&PreparedArt>],
    ) -> f64 {
        let mut best = -1.0f64;
        let shift = 3i32;
        let cx = slot.width / 2;
        let cy = slot.height / 2;

        for (&sz, art_opt) in sizes.iter().zip(arts.iter()) {
            let Some(art) = art_opt else {
                continue;
            };
            let sx = (cx - sz as i32 / 2 - shift).max(0);
            let sy = (cy - sz as i32 / 2 - shift).max(0);
            let sw = (sz as i32 + shift * 2).min(slot.width - sx);
            let sh = (sz as i32 + shift * 2).min(slot.height - sy);
            if sw < sz as i32 || sh < sz as i32 {
                continue;
            }
            let search_bgr = slot_roi.crop(Rect::new(sx, sy, sw, sh));
            let keep_crop = keep.crop(Rect::new(
                (cx - sz as i32 / 2).max(0),
                (cy - sz as i32 / 2).max(0),
                sz as i32,
                sz as i32,
            ));

            let (corr_map, lettered, within_mask) =
                if keep_crop.width == sz && keep_crop.height == sz {
                    let both = bitwise_and(&art.mask, &keep_crop);
                    if art.art_px > 0 && count_non_zero(&both) * 4 >= art.art_px {
                        let compared = bitwise_and(&art.dilated, &keep_crop);
                        (
                            match_template_bgr_masked(
                                &search_bgr,
                                &art.bgr,
                                &compared,
                                MatchMethod::CcoeffNormed,
                            ),
                            true,
                            both,
                        )
                    } else {
                        (
                            match_template_bgr(&search_bgr, &art.bgr, MatchMethod::CcoeffNormed),
                            false,
                            art.mask.clone(),
                        )
                    }
                } else {
                    (
                        match_template_bgr(&search_bgr, &art.bgr, MatchMethod::CcoeffNormed),
                        false,
                        art.mask.clone(),
                    )
                };

            let mm = min_max_loc(&corr_map);
            let matched_crop = search_bgr.crop(Rect::new(
                mm.max_loc.x,
                mm.max_loc.y,
                sz as i32,
                sz as i32,
            ));
            let mask_ref = if lettered { &within_mask } else { &art.mask };
            let c_slot = norm_mean_colour(&matched_crop, mask_ref);
            let c_art = norm_mean_colour(&art.bgr, mask_ref);
            let diff = (c_slot[0] - c_art[0]).abs()
                + (c_slot[1] - c_art[1]).abs()
                + (c_slot[2] - c_art[2]).abs();
            let s = mm.max_val - 2.0 * diff;
            if s > best {
                best = s;
            }
        }
        best
    }

    pub fn score(&mut self, frame_bgr: &ImageBgr, slot: PixelBox, name: &str) -> f64 {
        let slot_roi = frame_bgr.crop(slot.to_rect());
        if slot_roi.is_empty() {
            return -1.0;
        }
        let lettering = slot_lettering_mask(&slot_roi, 6);
        let keep = bitwise_not(&lettering);
        let min_dim = slot.width.min(slot.height) as f64;
        let sizes: Vec<usize> = [0.84f64, 0.90, 0.96]
            .iter()
            .map(|f| (min_dim * f).round().max(8.0) as usize)
            .collect();
        for &sz in &sizes {
            let _ = self.prepare_art(name, sz);
        }
        let arts: Vec<Option<&PreparedArt>> = sizes
            .iter()
            .map(|&sz| self.art_cache.get(&(name.to_string(), sz)))
            .collect();
        Self::score_prepared(&slot_roi, &keep, slot, &sizes, &arts)
    }

    pub fn verify_or_identify(
        &mut self,
        frame_bgr: &ImageBgr,
        kind: &str,
        slot: &StashSlot,
        candidates: &[String],
    ) -> Option<String> {
        let is_unnamed_free = slot.alternatives.is_none() && slot.name.is_none();
        if is_unnamed_free && candidates.is_empty() {
            return None;
        }
        let sig = slot_signature(frame_bgr, kind, slot);
        if let Some(cached) = self.slot_cache.get(&sig) {
            return cached.clone();
        }
        let result = if let Some(alts) = &slot.alternatives {
            alts.iter()
                .map(|a| (a, self.score(frame_bgr, slot.bounds, a)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .filter(|(_, s)| *s >= 0.25)
                .map(|(a, _)| a.clone())
        } else if let Some(name) = &slot.name {
            if self.score(frame_bgr, slot.bounds, name) >= 0.25 {
                Some(name.clone())
            } else {
                None
            }
        } else {
            // Free/unnamed slot: parallel lightweight 12×12 thumbnail preselect top 24 DISTINCT
            // icon images (deduplicating tiered/multi-level currencies that share artwork so
            // clusters like 8x Thaumaturgic Flux or 14x Perfect Runes never crowd out the true
            // icon before full-resolution template matching).
            self.ensure_thumbs(candidates);
            let slot_crop = frame_bgr.crop(slot.bounds.to_rect());
            if slot_crop.is_empty() {
                return None;
            }
            let slot_thumb = thumb_vector(&slot_crop);
            let mut pre: Vec<(String, f32)> = candidates
                .iter()
                .filter_map(|c| {
                    let thumb = self.thumb_cache.get(c)?;
                    let dot: f32 = slot_thumb
                        .iter()
                        .zip(thumb)
                        .map(|(&a, &b)| a * b)
                        .sum();
                    Some((c.clone(), dot))
                })
                .collect();
            pre.sort_by(|a, b| b.1.total_cmp(&a.1));

            let mut distinct_top: Vec<(String, f32)> = Vec::with_capacity(24);
            let mut seen_paths: std::collections::HashSet<&Path> =
                std::collections::HashSet::with_capacity(24);
            for (name, dot) in pre {
                if let Some(p) = self.image_paths.get(&name)
                    && !seen_paths.insert(p.as_path())
                {
                    continue;
                }
                distinct_top.push((name, dot));
                if distinct_top.len() >= 24 {
                    break;
                }
            }

            // Fast reject non-currency equipment/junk items with very weak thumbnail correlation
            if distinct_top.first().is_none_or(|(_, dot)| *dot < 0.30) {
                None
            } else {
                let min_dim = slot.bounds.width.min(slot.bounds.height) as f64;
                let sizes: Vec<usize> = [0.84f64, 0.90, 0.96]
                    .iter()
                    .map(|f| (min_dim * f).round().max(8.0) as usize)
                    .collect();
                let top_names: Vec<String> = distinct_top.into_iter().map(|(n, _)| n).collect();
                self.ensure_art_batch(&top_names, &sizes);

                let lettering = slot_lettering_mask(&slot_crop, 6);
                let keep = bitwise_not(&lettering);
                let cache_ref = &self.art_cache;
                let mut scored: Vec<(String, f64)> = top_names
                    .par_iter()
                    .map(|name| {
                        let arts: Vec<Option<&PreparedArt>> = sizes
                            .iter()
                            .map(|&sz| cache_ref.get(&(name.clone(), sz)))
                            .collect();
                        let s = Self::score_prepared(&slot_crop, &keep, slot.bounds, &sizes, &arts);
                        (name.clone(), s)
                    })
                    .collect();
                scored.sort_by(|a, b| b.1.total_cmp(&a.1));
                if let Some((best_name, best_score)) = scored.first() {
                    let best_path = self.image_paths.get(best_name.as_str());
                    // Compare only against candidates with a DIFFERENT icon image so tiered
                    // currencies sharing identical artwork (Chaos/Greater/Perfect Chaos, Exalted,
                    // Regal, Augmentation, Transmutation) never cancel each other out.
                    let second_distinct = scored
                        .iter()
                        .skip(1)
                        .find(|(n, _)| self.image_paths.get(n.as_str()) != best_path)
                        .map(|(_, s)| *s)
                        .unwrap_or(-1.0);
                    let margin = *best_score - second_distinct;
                    let accepted = (*best_score >= 0.50 && margin >= 0.12)
                        || (*best_score >= 0.72 && margin >= 0.015)
                        || (*best_score >= 0.80 && margin >= 0.005);
                    if accepted {
                        Some(disambiguate_tiered_currency(
                            &slot_crop,
                            best_name,
                            best_path,
                            &self.image_paths,
                            candidates,
                        ))
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
        };
        if !(candidates.is_empty() && result.is_none()) {
            if self.slot_cache.len() >= 4096 {
                self.slot_cache.clear();
            }
            self.slot_cache.insert(sig, result.clone());
        }
        result
    }
}

fn thumb_vector(bgr: &ImageBgr) -> Vec<f32> {
    let small = resize_bgr(bgr, 12, 12, Interpolation::Area);
    let n = small.data.len() as f32;
    let mean = small.data.iter().map(|&v| v as f32).sum::<f32>() / n.max(1.0);
    let mut out = Vec::with_capacity(small.data.len());
    let mut sum2 = 0.0f32;
    for &v in &small.data {
        let x = v as f32 - mean;
        sum2 += x * x;
        out.push(x);
    }
    let inv = 1.0 / (sum2.sqrt() + 1e-6);
    for x in &mut out {
        *x *= inv;
    }
    out
}

fn norm_mean_colour(bgr: &ImageBgr, mask: &ImageGray) -> [f64; 3] {
    let m = mean_bgr(bgr, Some(mask));
    let s = m[0] + m[1] + m[2] + 1e-6;
    [m[0] / s, m[1] / s, m[2] / s]
}

fn slot_signature(frame_bgr: &ImageBgr, kind: &str, slot: &StashSlot) -> String {
    let crop = frame_bgr.crop(slot.bounds.to_rect());
    let small = resize_bgr(&crop, 6, 6, Interpolation::Area);
    let mut hex = String::with_capacity(small.data.len() + 40);
    for &b in &small.data {
        hex.push(char::from_digit((b / 16) as u32, 16).unwrap_or('0'));
    }
    // Also sample & classify the bottom-right Roman numeral corner (`II`/`III`) so swapping
    // base / Greater / Perfect currencies in the same free slot invalidates `slot_cache`.
    let tier = detect_tier_roman_badge(&crop);
    let w = crop.width;
    let h = crop.height;
    if w >= 12 && h >= 12 {
        let x0 = (w * 58) / 100;
        let x1 = (w * 97) / 100;
        let y0 = (h * 65) / 100;
        let y1 = (h * 95) / 100;
        let rw = x1.saturating_sub(x0);
        let rh = y1.saturating_sub(y0);
        if rw >= 4 && rh >= 4 {
            let corner = crop.crop(Rect::new(x0 as i32, y0 as i32, rw as i32, rh as i32));
            let corner_small = resize_bgr(&corner, 4, 3, Interpolation::Area);
            hex.push(':');
            for &b in &corner_small.data {
                hex.push(char::from_digit((b / 16) as u32, 16).unwrap_or('0'));
            }
        }
    }
    format!(
        "{}/{}/{}/t{}/{}",
        kind,
        slot.index,
        slot.name.as_deref().unwrap_or(""),
        tier,
        hex
    )
}

/// Detect the bottom-right Roman numeral tier badge (`II` -> 2, `III` -> 3, base -> 1)
/// drawn on PoE2 1.0 tiered currencies (`Greater ...` / `Perfect ...`).
pub fn detect_tier_roman_badge(slot_bgr: &ImageBgr) -> u8 {
    let w = slot_bgr.width;
    let h = slot_bgr.height;
    if w < 24 || h < 24 {
        return 1;
    }
    let x0 = (w * 58) / 100;
    let x1 = (w * 97) / 100;
    let y0 = (h * 65) / 100;
    let y1 = (h * 95) / 100;
    let rw = x1.saturating_sub(x0);
    let rh = y1.saturating_sub(y0);
    if rw < 6 || rh < 6 {
        return 1;
    }

    // Measure vertical bar column counts ONLY over the middle vertical band so top/bottom
    // serifs on PoE2's `II`/`III` Roman numerals never bridge adjacent strokes into one wide bar.
    let mut band_y0 = rh / 4;
    let mut band_y1 = (3 * rh) / 4;
    if band_y1 <= band_y0 + 1 {
        band_y0 = 1;
        band_y1 = rh - 1;
    }
    let band_h = band_y1.saturating_sub(band_y0);
    if band_h == 0 {
        return 1;
    }

    // Crisp low-saturation bright-white lettering pixels in BGR
    let mut col_counts = vec![0usize; rw];
    let mut col_min_y = vec![rh; rw];
    let mut col_max_y = vec![0usize; rw];
    for ry in band_y0..band_y1 {
        let y = y0 + ry;
        let row_base = y * w * 3;
        for rx in 0..rw {
            let off = row_base + (x0 + rx) * 3;
            let b = slot_bgr.data[off];
            let g = slot_bgr.data[off + 1];
            let r = slot_bgr.data[off + 2];
            let mn = b.min(g).min(r);
            let mx = b.max(g).max(r);
            if mn >= 175 && mx - mn <= 55 {
                col_counts[rx] += 1;
                col_min_y[rx] = col_min_y[rx].min(ry);
                col_max_y[rx] = col_max_y[rx].max(ry);
            }
        }
    }

    let min_col_px = ((band_h as f64) * 0.55).ceil().max(2.0) as usize;
    let min_vspan = ((band_h as f64) * 0.65).ceil().max(2.0) as usize;
    let max_bar_w = ((rw as f64) * 0.24).ceil().max(5.0) as usize;

    let mut bars = 0u8;
    let mut rx = 0usize;
    while rx < rw {
        if col_counts[rx] >= min_col_px {
            let start = rx;
            let mut min_y = rh;
            let mut max_y = 0usize;
            while rx < rw && col_counts[rx] >= min_col_px {
                min_y = min_y.min(col_min_y[rx]);
                max_y = max_y.max(col_max_y[rx]);
                rx += 1;
            }
            let bar_w = rx - start;
            let vspan = if max_y >= min_y { max_y - min_y + 1 } else { 0 };
            if vspan >= min_vspan && bar_w <= max_bar_w {
                bars = bars.saturating_add(1);
            }
        } else {
            rx += 1;
        }
    }

    match bars {
        2 => 2,
        3 => 3,
        _ => 1,
    }
}

/// If multiple candidates share the winning item's icon image (e.g. `Chaos Orb`,
/// `Greater Chaos Orb`, `Perfect Chaos Orb`), resolve the exact tier from the slot's
/// bottom-right Roman numeral badge (`II` = Greater, `III` = Perfect, none = base).
fn disambiguate_tiered_currency(
    slot_crop: &ImageBgr,
    best_name: &str,
    best_path: Option<&PathBuf>,
    image_paths: &HashMap<String, PathBuf>,
    candidates: &[String],
) -> String {
    let Some(bp) = best_path else {
        return best_name.to_string();
    };
    let siblings: Vec<&String> = candidates
        .iter()
        .filter(|c| image_paths.get(c.as_str()) == Some(bp))
        .collect();
    if siblings.len() <= 1 {
        return best_name.to_string();
    }

    let has_greater = siblings.iter().any(|s| s.starts_with("Greater "));
    let has_perfect = siblings.iter().any(|s| s.starts_with("Perfect "));
    if has_greater || has_perfect {
        let tier = detect_tier_roman_badge(slot_crop);
        let pick = match tier {
            3 => siblings
                .iter()
                .copied()
                .filter(|s| s.starts_with("Perfect "))
                .min(),
            2 => siblings
                .iter()
                .copied()
                .filter(|s| s.starts_with("Greater "))
                .min(),
            _ => siblings
                .iter()
                .copied()
                .filter(|s| {
                    !s.starts_with("Lesser ")
                        && !s.starts_with("Greater ")
                        && !s.starts_with("Perfect ")
                })
                .min()
                .or_else(|| {
                    siblings
                        .iter()
                        .copied()
                        .filter(|s| !s.starts_with("Greater ") && !s.starts_with("Perfect "))
                        .min()
                }),
        };
        if let Some(name) = pick {
            return name.clone();
        }
    }
    best_name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint_roman_bars(img: &mut ImageBgr, bars: usize) {
        let w = img.width;
        let h = img.height;
        let x0 = (w * 58) / 100;
        let y0 = (h * 65) / 100;
        let y1 = (h * 95) / 100;
        for b in 0..bars {
            let bx = x0 + 3 + b * 6;
            for y in (y0 + 1)..(y1.saturating_sub(1)) {
                for dx in 0..2 {
                    if bx + dx < w && y < h {
                        img.set(bx + dx, y, [240, 240, 240]);
                    }
                }
            }
        }
    }

    #[test]
    fn stash_tab_reader_rejects_non_positive_template_area_without_panic() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2_stash_bad_area_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let bad_json = r#"{
            "template_area": { "x": 0, "y": 0, "width": -10, "height": 0 },
            "tabs": []
        }"#;
        std::fs::write(tmp.join("stash-tabs.json"), bad_json).unwrap();
        let res = StashTabReader::load(&tmp);
        assert!(res.is_err(), "negative/zero template_area must return Err, not panic");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn slot_signature_distinguishes_base_greater_and_perfect_roman_badges() {
        let base_img = ImageBgr::new(70, 70, [30, 30, 35]);
        let mut greater_img = base_img.clone();
        paint_roman_bars(&mut greater_img, 2);
        let mut perfect_img = base_img.clone();
        paint_roman_bars(&mut perfect_img, 3);

        let slot = StashSlot {
            index: 7,
            name: None,
            bounds: PixelBox::new(0, 0, 70, 70),
            present: true,
            blue: 0.0,
            bright: 120,
            free: true,
            named_by: None,
            alternatives: None,
            covered: false,
            stack_count: Some(1),
        };

        let sig_base = slot_signature(&base_img, "Orbs", &slot);
        let sig_greater = slot_signature(&greater_img, "Orbs", &slot);
        let sig_perfect = slot_signature(&perfect_img, "Orbs", &slot);

        assert_ne!(sig_base, sig_greater);
        assert_ne!(sig_greater, sig_perfect);
        assert_ne!(sig_base, sig_perfect);
    }

    #[test]
    fn disambiguate_tiered_currency_is_deterministic_on_tier_1_preferring_base_over_lesser() {
        let shared = PathBuf::from("chaos.png");
        let mut image_paths = HashMap::new();
        for name in [
            "Lesser Chaos Orb",
            "Chaos Orb",
            "Greater Chaos Orb",
            "Perfect Chaos Orb",
        ] {
            image_paths.insert(name.to_string(), shared.clone());
        }
        let base_img = ImageBgr::new(70, 70, [20, 20, 24]);

        // Even when "Lesser ..." appears FIRST in candidates, tier 1 must pick bare "Chaos Orb"
        let order_a: Vec<String> = vec![
            "Lesser Chaos Orb".into(),
            "Greater Chaos Orb".into(),
            "Chaos Orb".into(),
            "Perfect Chaos Orb".into(),
        ];
        let order_b: Vec<String> = vec![
            "Perfect Chaos Orb".into(),
            "Chaos Orb".into(),
            "Lesser Chaos Orb".into(),
            "Greater Chaos Orb".into(),
        ];
        assert_eq!(
            disambiguate_tiered_currency(&base_img, "Lesser Chaos Orb", Some(&shared), &image_paths, &order_a),
            "Chaos Orb"
        );
        assert_eq!(
            disambiguate_tiered_currency(&base_img, "Lesser Chaos Orb", Some(&shared), &image_paths, &order_b),
            "Chaos Orb"
        );

        let mut greater_img = base_img.clone();
        paint_roman_bars(&mut greater_img, 2);
        assert_eq!(
            disambiguate_tiered_currency(&greater_img, "Chaos Orb", Some(&shared), &image_paths, &order_a),
            "Greater Chaos Orb"
        );

        let mut perfect_img = base_img.clone();
        paint_roman_bars(&mut perfect_img, 3);
        assert_eq!(
            disambiguate_tiered_currency(&perfect_img, "Chaos Orb", Some(&shared), &image_paths, &order_a),
            "Perfect Chaos Orb"
        );
    }
}
