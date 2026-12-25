//! InventoryPanel detector + 12×5 player inventory bag scanner & differ,
//! OccluderDetector (tooltips, notifications, hints, dialogs), and NumberGlyphs digit reader.

use crate::models::{ItemGround, PixelBox, UiMode, undimmed_gray};
use crate::stack_digits::StackDigitReader;
use crate::stash::StashIdentifier;
use poe2_cv::{
    ImageBgr, ImageGray, Interpolation, MatchMethod, Point, Rect, cvt_bgr_to_gray, imread_gray,
    match_template_gray, min_max_loc, resize_gray, resize_gray_cubic,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

// ----------------------------------------------------------------------------- InventoryPanel + 12×5 Bag

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InventoryWindow {
    pub mode: UiMode,
    pub panel: PixelBox,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BagItem {
    pub cell_x: usize,
    pub cell_y: usize,
    pub name: String,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BagSnapshot {
    pub items: HashMap<String, u32>,
    pub cells_occupied: usize,
}

impl BagSnapshot {
    /// Positive = gained in map, Negative = consumed (waystone/tablets/currency).
    pub fn diff(&self, after: &BagSnapshot) -> HashMap<String, i64> {
        let mut delta = HashMap::new();
        for (k, &v_after) in &after.items {
            let v_before = self.items.get(k).copied().unwrap_or(0);
            let d = v_after as i64 - v_before as i64;
            if d != 0 {
                delta.insert(k.clone(), d);
            }
        }
        for (k, &v_before) in &self.items {
            if !after.items.contains_key(k) && v_before > 0 {
                delta.insert(k.clone(), -(v_before as i64));
            }
        }
        delta
    }
}

struct PanelPiece {
    drawn_half: ImageGray,
    offset: Point,
}

pub struct InventoryPanel {
    pieces: HashMap<UiMode, Vec<PanelPiece>>,
}

impl InventoryPanel {
    const SEARCH_FROM: f64 = 0.45;
    const ORIGIN_Y_FROM: i32 = 60;
    const ORIGIN_Y_TO: i32 = 200;
    const PIECE_FROM: f64 = 0.60;
    const ORIGIN_SLACK: i32 = 12;
    const KEYBOARD_SCALE: f64 = 0.90;
    const CTRL_SCALE_X: f64 = 0.935;
    const CTRL_SCALE_Y: f64 = 0.965;

    pub fn load(ui_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let dir = ui_dir.as_ref();
        // (name, x, y, only_mode, native)
        let specs: &[(&str, i32, i32, Option<UiMode>, bool)] = &[
            ("right-statue", 790, 420, None, false),
            ("left-statue", 0, 470, None, false),
            ("bottom-left", 60, 620, None, false),
            ("bottom-right", 760, 640, None, false),
            ("ctrl-top-right", 804, 39, Some(UiMode::Controller), true),
            ("ctrl-gold-wing", 280, 1096, Some(UiMode::Controller), true),
        ];

        let mut loaded = Vec::new();
        for &(name, x, y, only, native) in specs {
            let p = dir.join(format!("inventory-{name}.png"));
            if !p.exists() {
                continue;
            }
            let img = imread_gray(p)?;
            loaded.push((x, y, only, native, img));
        }

        let mut pieces = HashMap::new();
        for (mode, sx, sy) in [
            (
                UiMode::KeyboardMouse,
                Self::KEYBOARD_SCALE,
                Self::KEYBOARD_SCALE,
            ),
            (UiMode::Controller, Self::CTRL_SCALE_X, Self::CTRL_SCALE_Y),
        ] {
            let mut list = Vec::new();
            for (x, y, only, native, img) in &loaded {
                if only.is_some_and(|m| m != mode) {
                    continue;
                }
                if *native {
                    let drawn_half = resize_gray(
                        img,
                        (img.width / 2).max(1),
                        (img.height / 2).max(1),
                        Interpolation::Area,
                    );
                    list.push(PanelPiece {
                        drawn_half,
                        offset: Point::new(*x, *y),
                    });
                } else {
                    let nw = (img.width as f64 * sx * 0.5).round().max(1.0) as usize;
                    let nh = (img.height as f64 * sy * 0.5).round().max(1.0) as usize;
                    list.push(PanelPiece {
                        drawn_half: resize_gray(img, nw, nh, Interpolation::Area),
                        offset: Point::new(
                            (*x as f64 * sx).round() as i32,
                            (*y as f64 * sy).round() as i32,
                        ),
                    });
                }
            }
            pieces.insert(mode, list);
        }

        Ok(Self { pieces })
    }

    pub fn locate(&self, bgr: &ImageBgr) -> Option<InventoryWindow> {
        let left = (bgr.width as f64 * Self::SEARCH_FROM) as i32;
        let roi = bgr.crop(Rect::new(left, 0, bgr.width as i32 - left, bgr.height as i32));
        let gray_full = cvt_bgr_to_gray(&roi);
        let gray = resize_gray(
            &gray_full,
            (gray_full.width / 2).max(1),
            (gray_full.height / 2).max(1),
            Interpolation::Area,
        );
        let mut best: Option<InventoryWindow> = None;

        // Check KeyboardMouse first; skip Controller pieces if KB+M already matches strongly.
        for mode in [UiMode::KeyboardMouse, UiMode::Controller] {
            let Some(set) = self.pieces.get(&mode) else {
                continue;
            };
            let mut hits: Vec<(f64, Point)> = Vec::new();
            let total_pieces = set.len();
            for (idx, p) in set.iter().enumerate() {
                let remaining = total_pieces - idx;
                if hits.len() + remaining < 2 {
                    break;
                }
                let band_y = (p.offset.y + Self::ORIGIN_Y_FROM) / 2;
                let band_h = (Self::ORIGIN_Y_TO - Self::ORIGIN_Y_FROM) / 2
                    + p.drawn_half.height as i32
                    + 2;
                let band = Rect::new(0, band_y, gray.width as i32, band_h).intersect(gray.bounds());
                if (p.drawn_half.width as i32) > band.width
                    || (p.drawn_half.height as i32) > band.height
                {
                    continue;
                }
                let sub = gray.crop(band);
                let map = match_template_gray(&sub, &p.drawn_half, MatchMethod::CcoeffNormed);
                let mm = min_max_loc(&map);
                if mm.max_val >= Self::PIECE_FROM {
                    hits.push((
                        mm.max_val,
                        Point::new(
                            left + mm.max_loc.x * 2 - p.offset.x,
                            (band.y + mm.max_loc.y) * 2 - p.offset.y,
                        ),
                    ));
                }
            }
            let (sx, sy) = match mode {
                UiMode::KeyboardMouse => (Self::KEYBOARD_SCALE, Self::KEYBOARD_SCALE),
                UiMode::Controller => (Self::CTRL_SCALE_X, Self::CTRL_SCALE_Y),
            };
            for i in 0..hits.len() {
                for j in (i + 1)..hits.len() {
                    if (hits[i].1.x - hits[j].1.x).abs() <= Self::ORIGIN_SLACK
                        && (hits[i].1.y - hits[j].1.y).abs() <= Self::ORIGIN_SLACK
                    {
                        let score = hits[i].0.min(hits[j].0);
                        if best.as_ref().is_none_or(|b| score > b.score) {
                            let ox = (hits[i].1.x + hits[j].1.x) / 2;
                            let oy = (hits[i].1.y + hits[j].1.y) / 2;
                            best = Some(InventoryWindow {
                                mode,
                                panel: PixelBox::new(
                                    ox,
                                    oy,
                                    (970.0 * sx).round() as i32,
                                    (754.0 * sy).round() as i32,
                                ),
                                score,
                            });
                        }
                    }
                }
            }
            if best.as_ref().is_some_and(|b| b.score >= 0.65) {
                break;
            }
        }
        best
    }

    /// 12×5 player inventory grid bounds in 1440p reference coords relative to detected panel.
    pub fn bag_cell_bounds(inv: &InventoryWindow, col: usize, row: usize) -> PixelBox {
        // In 1440p PoE2 KB+M UI, `InventoryPanel::locate` anchors `panel` at (1680, 94) and the
        // 12×5 inventory grid interior starts at (1694, 786) -> offset (+14, +692) with 70.18px pitch.
        let (dx, dy, cell) = match inv.mode {
            UiMode::KeyboardMouse => (14.0, 692.0, 70.18),
            UiMode::Controller => (22.0, 690.0, 72.5),
        };
        let x0 = (inv.panel.x as f64 + dx + col as f64 * cell).round() as i32;
        let y0 = (inv.panel.y as f64 + dy + row as f64 * cell).round() as i32;
        let x1 = (inv.panel.x as f64 + dx + (col + 1) as f64 * cell).round() as i32;
        let y1 = (inv.panel.y as f64 + dy + (row + 1) as f64 * cell).round() as i32;
        PixelBox::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Scan player inventory bag cells for currency/exchange/1x1 unique items + stack counts,
    /// optionally skipping `skip_left_cols` leftmost columns (e.g. permanent mapping supplies).
    pub fn scan_bag(
        bgr: &ImageBgr,
        inv: &InventoryWindow,
        identifier: &mut StashIdentifier,
        digits: Option<&StackDigitReader>,
        candidates: &[String],
        skip_left_cols: usize,
    ) -> BagSnapshot {
        let mut items: HashMap<String, u32> = HashMap::new();
        let mut occupied = 0usize;
        let start_col = skip_left_cols.min(12);

        for row in 0..5 {
            for col in start_col..12 {
                let bounds = Self::bag_cell_bounds(inv, col, row);
                let inner = Rect::new(
                    bounds.x + 5,
                    bounds.y + 5,
                    (bounds.width - 10).max(1),
                    (bounds.height - 10).max(1),
                )
                .intersect(bgr.bounds());
                if inner.is_empty() {
                    continue;
                }
                let crop = bgr.crop(inner);
                let mut ground_hits = 0usize;
                let mut bright_hits = 0usize;
                let total = crop.width * crop.height;
                for p in crop.data.chunks_exact(3) {
                    if ItemGround::is_any([p[0], p[1], p[2]]) {
                        ground_hits += 1;
                    }
                    if p[0].max(p[1]).max(p[2]) > 75 {
                        bright_hits += 1;
                    }
                }
                if total == 0
                    || ((ground_hits as f64 / total as f64) < 0.08
                        && (bright_hits as f64 / total as f64) < 0.12)
                {
                    continue;
                }
                occupied += 1;

                let fake_slot = crate::stash::StashSlot {
                    index: row * 12 + col,
                    name: None,
                    bounds,
                    present: true,
                    blue: ground_hits as f64 / total as f64,
                    bright: 255,
                    free: true,
                    named_by: None,
                    alternatives: None,
                    covered: false,
                    stack_count: None,
                };
                if let Some(name) = identifier.verify_or_identify(bgr, "Inventory", &fake_slot, candidates) {
                    if is_ignored_bag_item(&name) {
                        continue;
                    }
                    let count = digits
                        .and_then(|d| d.read_slot(bgr, bounds.to_rect()))
                        .unwrap_or(1);
                    *items.entry(name).or_insert(0) += count;
                }
            }
        }

        BagSnapshot {
            items,
            cells_occupied: occupied,
        }
    }
}

/// Items included in `scan_bag` as icon distractors (preventing false matches onto priced
/// uniques/currency) and then explicitly ignored from loot totals.
pub fn is_ignored_bag_item(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.starts_with("waystone") || low.ends_with("wombgift")
}

// ----------------------------------------------------------------------------- OccluderDetector

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Occluder {
    pub kind: String,
    pub bounds: PixelBox,
    pub title_height: i32,
}

struct HeaderTemplates {
    kind: String,
    scale: f64,
    left: ImageGray,
    right: Option<ImageGray>,
}

pub struct OccluderDetector {
    headers: Vec<HeaderTemplates>,
    notification_close: Option<ImageGray>,
    hint_alt: Option<ImageGray>,
    hint_shift: Option<ImageGray>,
}

impl OccluderDetector {
    const HEADER_SCALE: f64 = 0.9;
    const CAP_THRESHOLD: f64 = 0.75;
    const COARSE_MARGIN: i32 = 3;

    pub fn load(ui_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let dir = ui_dir.as_ref();
        let specs: &[(&str, &str, Option<&str>, f64)] = &[
            ("tooltip-currency", "tooltip-header-currency-left.png", Some("tooltip-header-currency-right.png"), 1.0),
            ("tooltip-white", "tooltip-header-white-left.png", Some("tooltip-header-white-right.png"), 1.0),
            ("tooltip-magic", "tooltip-header-magic-left.png", Some("tooltip-header-magic-right.png"), 1.0),
            ("tooltip-rare", "tooltip-header-rare-left.png", Some("tooltip-header-rare-right.png"), 1.0),
            ("tooltip-unique", "tooltip-header-unique-left.png", Some("tooltip-header-unique-right.png"), 1.0),
            ("tooltip-unique", "tooltip-header-unique-vaal-left.png", Some("tooltip-header-unique-right.png"), 2.0),
            ("tooltip-gem", "tooltip-header-gem-left.png", None, 1.0),
        ];

        let mut headers = Vec::new();
        for &(kind, left_file, right_file, scale) in specs {
            let lp = dir.join(left_file);
            if !lp.exists() {
                continue;
            }
            let left = imread_gray(lp)?;
            let right = right_file
                .map(|rf| dir.join(rf))
                .filter(|p| p.exists())
                .map(imread_gray)
                .transpose()?;
            headers.push(HeaderTemplates {
                kind: kind.to_string(),
                scale,
                left,
                right,
            });
        }

        let opt = |f: &str| {
            let p = dir.join(f);
            if p.exists() { imread_gray(p).ok() } else { None }
        };

        Ok(Self {
            headers,
            notification_close: opt("notification-close.png"),
            hint_alt: opt("hint-alt.png"),
            hint_shift: opt("hint-shift.png"),
        })
    }

    pub fn header_count(&self) -> usize {
        self.headers.len()
    }

    pub fn find_tooltips(&self, bgr: &ImageBgr, area: PixelBox, popup: f64) -> Vec<Occluder> {
        self.find_tooltips_fast(bgr, area, popup, false)
    }

    /// Parallelized tooltip detector; when `stop_on_first_rarity` is true, checks currency first
    /// and skips remaining rarities on hit (only one hovered tooltip can exist over a stash tab).
    pub fn find_tooltips_fast(
        &self,
        bgr: &ImageBgr,
        area: PixelBox,
        popup: f64,
        stop_on_first_rarity: bool,
    ) -> Vec<Occluder> {
        if self.headers.is_empty() {
            return Vec::new();
        }
        let search = area.to_rect().intersect(bgr.bounds());
        if search.is_empty() {
            return Vec::new();
        }
        // Crop BEFORE grayscale conversion — skips ~75% of 1440p pixels!
        let sub_bgr = bgr.crop(search);
        let sub = cvt_bgr_to_gray(&sub_bgr);
        let sub_half = resize_gray(
            &sub,
            (sub.width / 2).max(1),
            (sub.height / 2).max(1),
            Interpolation::Area,
        );

        #[derive(Clone)]
        struct LeftHit {
            kind: String,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            score: f64,
            header_idx: usize,
        }

        let scan_header = |idx: usize, hdr: &HeaderTemplates| -> Vec<LeftHit> {
            let s = Self::HEADER_SCALE * (popup / hdr.scale);
            let scaled = scale_gray(&hdr.left, s);
            let coarse = resize_gray(
                &scaled,
                (scaled.width / 2).max(1),
                (scaled.height / 2).max(1),
                Interpolation::Area,
            );
            if coarse.width > sub_half.width || coarse.height > sub_half.height {
                return Vec::new();
            }
            let peaks = find_peaks(&sub_half, &coarse, Self::CAP_THRESHOLD - 0.15);
            let mut hits = Vec::new();
            for (pt, _) in peaks {
                let fx = pt.x * 2 - Self::COARSE_MARGIN;
                let fy = pt.y * 2 - Self::COARSE_MARGIN;
                let fine_rect = Rect::new(
                    fx,
                    fy,
                    scaled.width as i32 + Self::COARSE_MARGIN * 2,
                    scaled.height as i32 + Self::COARSE_MARGIN * 2,
                )
                .intersect(sub.bounds());
                if fine_rect.width < scaled.width as i32 || fine_rect.height < scaled.height as i32 {
                    continue;
                }
                let fsub = sub.crop(fine_rect);
                let map = match_template_gray(&fsub, &scaled, MatchMethod::CcoeffNormed);
                let mm = min_max_loc(&map);
                if mm.max_val >= Self::CAP_THRESHOLD {
                    hits.push(LeftHit {
                        kind: hdr.kind.clone(),
                        x: search.x + fine_rect.x + mm.max_loc.x,
                        y: search.y + fine_rect.y + mm.max_loc.y,
                        w: scaled.width as i32,
                        h: scaled.height as i32,
                        score: mm.max_val,
                        header_idx: idx,
                    });
                }
            }
            hits
        };

        let mut lefts: Vec<LeftHit> = if stop_on_first_rarity {
            let first = scan_header(0, &self.headers[0]);
            if !first.is_empty() {
                first
            } else {
                self.headers[1..]
                    .par_iter()
                    .enumerate()
                    .flat_map(|(i, hdr)| scan_header(i + 1, hdr))
                    .collect()
            }
        } else {
            self.headers
                .par_iter()
                .enumerate()
                .flat_map(|(idx, hdr)| scan_header(idx, hdr))
                .collect()
        };

        // Deduplicate overlapping left caps by score
        let mut kept: Vec<LeftHit> = Vec::new();
        lefts.sort_by(|a, b| b.score.total_cmp(&a.score));
        for h in lefts {
            if !kept
                .iter()
                .any(|o| (o.x - h.x).abs() < h.w && (o.y - h.y).abs() < h.h)
            {
                kept.push(h);
            }
        }

        let inset = (1.0 * popup).round() as i32;
        let mut out = Vec::new();
        for hit in kept {
            let hdr = &self.headers[hit.header_idx];
            let s = Self::HEADER_SCALE * (popup / hdr.scale);
            let title_h = hit.h - inset;
            let right_x = if let Some(rtpl) = &hdr.right {
                let rscaled = scale_gray(rtpl, s);
                let rx0 = hit.x + (120.0 * popup).round() as i32;
                let ry0 = hit.y - (4.0 * popup).round() as i32;
                let rrect = Rect::new(
                    rx0,
                    ry0,
                    (bgr.width as i32 - rx0).min((1100.0 * popup).round() as i32),
                    rscaled.height as i32 + (8.0 * popup).round() as i32,
                )
                .intersect(bgr.bounds());
                if rrect.width >= rscaled.width as i32 && rrect.height >= rscaled.height as i32 {
                    let rsub_bgr = bgr.crop(rrect);
                    let rsub = cvt_bgr_to_gray(&rsub_bgr);
                    let rpeaks = find_peaks(&rsub, &rscaled, Self::CAP_THRESHOLD);
                    rpeaks
                        .into_iter()
                        .min_by_key(|(p, _)| p.x)
                        .map(|(p, _)| rrect.x + p.x + rscaled.width as i32 - inset)
                } else {
                    None
                }
            } else {
                Some(hit.x + (440.0 * popup).round() as i32)
            };

            let Some(rx) = right_x else {
                continue;
            };
            let lx = hit.x + inset;
            let ty = hit.y + inset;
            let w = (rx - lx).max(1);
            let body_rect = Rect::new(
                lx,
                ty,
                w,
                ((810.0 * popup).round() as i32).min(bgr.height as i32 - ty),
            )
            .intersect(bgr.bounds());
            let body_bgr = bgr.crop(body_rect);
            let body_gray = cvt_bgr_to_gray(&body_bgr);
            let bottom = body_rect.y + find_tooltip_bottom(&body_gray, 0, 0, body_rect.width, popup);
            out.push(Occluder {
                kind: hit.kind,
                bounds: PixelBox::new(lx, ty, w, (bottom - ty).max(title_h)),
                title_height: title_h,
            });
        }
        out
    }

    /// Ultra-fast (~0.5ms) search around a detected tooltip for PoE2's floating
    /// `[ALT] Inspect` / `[CTRL] Quick Move` hint pills so HUD labels tuck cleanly behind them.
    pub fn find_hint_cutouts(&self, bgr: &ImageBgr, area: PixelBox, popup: f64) -> Vec<PixelBox> {
        let Some(ref tpl) = self.hint_alt else {
            return Vec::new();
        };
        let search = area.to_rect().intersect(bgr.bounds());
        if search.is_empty() {
            return Vec::new();
        }
        let sub_bgr = bgr.crop(search);
        let sub_gray = cvt_bgr_to_gray(&sub_bgr);
        let scaled = scale_gray(tpl, popup);
        if scaled.width > sub_gray.width || scaled.height > sub_gray.height {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (pt, _) in find_peaks(&sub_gray, &scaled, 0.85) {
            let ax = search.x + pt.x;
            let ay = search.y + pt.y;
            let s = popup;
            // Top pill: [ALT] INSPECT
            out.push(PixelBox::new(
                ax - (6.0 * s).round() as i32,
                ay - (8.0 * s).round() as i32,
                (136.0 * s).round() as i32,
                (32.0 * s).round() as i32,
            ));
            // Bottom pill: [CTRL] [mouse] QUICK MOVE
            out.push(PixelBox::new(
                ax - (6.0 * s).round() as i32,
                ay + (24.0 * s).round() as i32,
                (198.0 * s).round() as i32,
                (34.0 * s).round() as i32,
            ));
        }
        out
    }

    pub fn find_notifications_and_hints(&self, bgr: &ImageBgr) -> Vec<Occluder> {
        let gray = cvt_bgr_to_gray(bgr);
        let mut out = Vec::new();
        if let Some(close) = &self.notification_close {
            for (pt, _) in find_peaks(&gray, close, 0.70) {
                out.push(Occluder {
                    kind: "notification".into(),
                    bounds: PixelBox::new(
                        pt.x - 780,
                        pt.y - 75,
                        780 + close.width as i32,
                        150,
                    ),
                    title_height: 0,
                });
            }
        }
        for (name, tpl) in [
            ("hint-alt", self.hint_alt.as_ref()),
            ("hint-shift", self.hint_shift.as_ref()),
        ] {
            if let Some(t) = tpl {
                for (pt, _) in find_peaks(&gray, t, 0.80) {
                    out.push(Occluder {
                        kind: name.into(),
                        bounds: PixelBox::new(pt.x + 10, pt.y - 5, 104, 26),
                        title_height: 0,
                    });
                }
            }
        }
        out
    }
}

/// Paint the two end caps of a magic-item tooltip header into `frame`, so tests can exercise
/// tooltip detection without a captured screenshot.
#[cfg(test)]
pub(crate) fn paint_test_magic_tooltip(
    frame: &mut ImageBgr,
    ui_dir: &Path,
    (x, y): (usize, usize),
    width: usize,
    popup: f64,
) {
    let mut paint = |file: &str, at_x: &dyn Fn(usize) -> usize| {
        let cap = imread_gray(ui_dir.join(file)).expect(file);
        let cap = scale_gray(&cap, OccluderDetector::HEADER_SCALE * popup);
        let x0 = at_x(cap.width);
        for row in 0..cap.height {
            for col in 0..cap.width {
                let i = ((y + row) * frame.width + x0 + col) * 3;
                frame.data[i..i + 3].fill(cap.data[row * cap.width + col]);
            }
        }
    };
    paint("tooltip-header-magic-left.png", &|_| x);
    paint("tooltip-header-magic-right.png", &|w| x + width - w);
}

fn scale_gray(src: &ImageGray, s: f64) -> ImageGray {
    if (s - 1.0).abs() < 0.005 {
        return src.clone();
    }
    let nw = (src.width as f64 * s).round().max(1.0) as usize;
    let nh = (src.height as f64 * s).round().max(1.0) as usize;
    if s < 1.0 {
        resize_gray(src, nw, nh, Interpolation::Area)
    } else {
        resize_gray_cubic(src, nw, nh)
    }
}

fn find_peaks(gray: &ImageGray, tpl: &ImageGray, thresh: f64) -> Vec<(Point, f64)> {
    if tpl.width > gray.width || tpl.height > gray.height {
        return Vec::new();
    }
    let mut map = match_template_gray(gray, tpl, MatchMethod::CcoeffNormed);
    let mut out = Vec::new();
    loop {
        let mm = min_max_loc(&map);
        if mm.max_val < thresh {
            break;
        }
        out.push((mm.max_loc, mm.max_val));
        let x0 = (mm.max_loc.x - tpl.width as i32).max(0) as usize;
        let y0 = (mm.max_loc.y - tpl.height as i32).max(0) as usize;
        let x1 = ((mm.max_loc.x + tpl.width as i32) as usize).min(map.width);
        let y1 = ((mm.max_loc.y + tpl.height as i32) as usize).min(map.height);
        for y in y0..y1 {
            for x in x0..x1 {
                map.set(x, y, -1.0);
            }
        }
    }
    out
}

fn find_tooltip_bottom(gray: &ImageGray, lx: i32, ty: i32, w: i32, popup: f64) -> i32 {
    let inset = (12.0 * popup).round() as i32;
    let x0 = (lx + inset).max(0) as usize;
    let x1 = (lx + w - inset).min(gray.width as i32).max(x0 as i32) as usize;
    let span = x1.saturating_sub(x0);
    if span < 10 {
        return (ty + (720.0 * popup).round() as i32).min(gray.height as i32);
    }
    let start_y = (ty + (60.0 * popup).round() as i32).min(gray.height.saturating_sub(2) as i32) as usize;
    let max_y = (ty + (800.0 * popup).round() as i32).min(gray.height.saturating_sub(2) as i32) as usize;

    let mut r0 = Vec::with_capacity(span);
    let mut r1 = Vec::with_capacity(span);
    let mut above = Vec::with_capacity(span * 6);

    // Pass 1: PoE2's exact 2-pixel bottom tooltip frame signature:
    // - Row y:   1px pure-black outer line (p25 <= 2, med <= 4)
    // - Row y+1: 1px outer bevel / exit into game frame (p25 >= 12, med >= 14, mean jump >= 14)
    // - Rows y-9..y-3: dark tooltip interior padding (p25 <= 8, med <= 12)
    // Immune to bright blue/white text lines inside the tooltip body.
    for y in start_y..max_y {
        r0.clear();
        r1.clear();
        let mut sum0 = 0u64;
        let mut sum1 = 0u64;
        for x in x0..x1 {
            let v0 = gray.get(x, y);
            let v1 = gray.get(x, y + 1);
            r0.push(v0);
            r1.push(v1);
            sum0 += v0 as u64;
            sum1 += v1 as u64;
        }
        r0.sort_unstable();
        let p25_0 = r0[span / 4];
        let med_0 = r0[span / 2];
        if p25_0 > 2 || med_0 > 4 {
            continue;
        }
        r1.sort_unstable();
        let p25_1 = r1[span / 4];
        let med_1 = r1[span / 2];
        let mean_diff = (sum1 as f64 - sum0 as f64) / span as f64;
        if p25_1 >= 12 && med_1 >= 14 && mean_diff >= 14.0 {
            let ay0 = y.saturating_sub(9);
            let ay1 = y.saturating_sub(3);
            if ay1 > ay0 {
                above.clear();
                for ay in ay0..ay1 {
                    for x in x0..x1 {
                        above.push(gray.get(x, ay));
                    }
                }
                above.sort_unstable();
                let ap25 = above[above.len() / 4];
                let amed = above[above.len() / 2];
                if ap25 <= 8 && amed <= 12 {
                    return y as i32 + 1;
                }
            }
        }
    }

    // Pass 2 (fallback for non-standard/dimmed frames): legacy bright-exit detector
    let fallback_inset = (20.0 * popup).round() as i32;
    let fx0 = (lx + fallback_inset).max(0) as usize;
    let fx1 = (lx + w - fallback_inset).min(gray.width as i32).max(fx0 as i32) as usize;
    let fspan = fx1.saturating_sub(fx0);
    let mut row_vals = Vec::with_capacity(fspan);
    for y in start_y..max_y {
        row_vals.clear();
        for x in fx0..fx1 {
            let v = gray.get(x, y);
            if v > 0 {
                row_vals.push(v);
            }
        }
        if row_vals.len() * 2 < fspan {
            continue;
        }
        row_vals.sort_unstable();
        let med = row_vals[row_vals.len() / 2];
        let p10 = row_vals[row_vals.len() / 10];
        if med >= 30 && p10 >= 6 {
            let above_mean = band_mean(gray, fx0, fx1, y.saturating_sub(10), y.saturating_sub(3));
            let below_mean =
                band_mean(gray, fx0, fx1, (y + 4).min(gray.height), (y + 11).min(gray.height));
            let undimmed = below_mean >= 2.0 * above_mean.max(4.0);
            let dark_both = above_mean <= 8.0 && below_mean <= 8.0 && p10 >= 12;
            if undimmed || dark_both {
                return y as i32 + 2;
            }
        }
    }
    max_y as i32
}

fn band_mean(gray: &ImageGray, x0: usize, x1: usize, y0: usize, y1: usize) -> f64 {
    if y0 >= y1 || x0 >= x1 {
        return 0.0;
    }
    let mut sum = 0u64;
    let mut n = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            sum += gray.get(x, y) as u64;
            n += 1;
        }
    }
    if n == 0 { 0.0 } else { sum as f64 / n as f64 }
}

// ----------------------------------------------------------------------------- NumberGlyphs (Waystone/Tablet OCR gap fallback)

pub struct NumberGlyphs {
    templates: Vec<(char, ImageGray)>,
}

impl NumberGlyphs {
    const MATCH_THRESH: f64 = 0.85;

    pub fn load(ui_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let dir = ui_dir.as_ref().join("glyphs");
        let names: &[(&str, char)] = &[
            ("0", '0'),
            ("1", '1'),
            ("2", '2'),
            ("3", '3'),
            ("4", '4'),
            ("5", '5'),
            ("6", '6'),
            ("7", '7'),
            ("8", '8'),
            ("9", '9'),
            ("paren-left", '('),
            ("paren-right", ')'),
            ("minus", '-'),
            ("percent", '%'),
            ("plus", '+'),
        ];
        let mut templates = Vec::with_capacity(names.len());
        for &(fname, ch) in names {
            let img = imread_gray(dir.join(format!("{fname}.png")))?;
            templates.push((ch, img));
        }
        Ok(Self { templates })
    }

    pub fn read(&self, bgr: &ImageBgr, gap: Rect, popup: f64) -> Option<String> {
        let crop = bgr.crop(gap);
        if crop.is_empty() {
            return None;
        }
        let kept = undimmed_gray(&crop, 100);
        let mut hits: Vec<(i32, i32, f64, char)> = Vec::new();

        for (ch, tpl) in &self.templates {
            let scaled = scale_gray(tpl, popup);
            if scaled.width > kept.width || scaled.height > kept.height {
                continue;
            }
            let map = match_template_gray(&kept, &scaled, MatchMethod::CcoeffNormed);
            for y in 0..map.height {
                for x in 0..map.width {
                    let s = map.get(x, y) as f64;
                    if s < Self::MATCH_THRESH {
                        continue;
                    }
                    // 5x5 local max check
                    let mut is_peak = true;
                    'outer: for dy in -2isize..=2 {
                        for dx in -2isize..=2 {
                            if dx == 0 && dy == 0 {
                                continue;
                            }
                            let nx = x as isize + dx;
                            let ny = y as isize + dy;
                            if nx >= 0
                                && ny >= 0
                                && nx < map.width as isize
                                && ny < map.height as isize
                                && map.get(nx as usize, ny as usize) as f64 > s
                            {
                                is_peak = false;
                                break 'outer;
                            }
                        }
                    }
                    if is_peak {
                        hits.push((x as i32, scaled.width as i32, s, *ch));
                    }
                }
            }
        }

        // Greedy NMS descending by score
        hits.sort_by(|a, b| b.2.total_cmp(&a.2));
        let mut chosen: Vec<(i32, i32, f64, char)> = Vec::new();
        for h in hits {
            let overlaps = chosen.iter().any(|c| {
                let ov = (h.0 + h.1).min(c.0 + c.1) - h.0.max(c.0);
                ov as f64 > 0.4 * h.1.min(c.1) as f64
            });
            if !overlaps {
                chosen.push(h);
            }
        }
        chosen.sort_by_key(|c| c.0);
        let s: String = chosen.into_iter().map(|c| c.3).collect();
        if is_well_formed_number_block(&s) {
            Some(s)
        } else {
            None
        }
    }
}

fn is_well_formed_number_block(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    if bytes[i] == b'+' || bytes[i] == b'-' {
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let main_digits = i - start;
    if main_digits == 0 || main_digits > 3 {
        return false;
    }
    if i < bytes.len() && bytes[i] == b'(' {
        i += 1;
        let lo_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == lo_start || i - lo_start > 3 || i >= bytes.len() || bytes[i] != b'-' {
            return false;
        }
        i += 1;
        let hi_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == hi_start || i - hi_start > 3 || i >= bytes.len() || bytes[i] != b')' {
            return false;
        }
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'%' {
        i += 1;
    }
    i == bytes.len()
}
