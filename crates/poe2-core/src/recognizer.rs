//! Ritual Favours 12×10 grid locator, icon recognizer, exact u128 beam DP partitioner,
//! OmenGroups HSV grey detector, RarityCorners unmasker, CellMemory diff tracker, and
//! Controller SelectionDetector.

use crate::models::{
    AppearanceModel, Catalog, CatalogItem, GameView, ItemGround, ItemMatch, PixelBox, UiMode,
};
use poe2_cv::{
    ImageBgr, ImageBgra, ImageGray, Interpolation, MatchMethod, Point, Rect, bounding_rect,
    cvt_bgr_to_gray, cvt_bgr_to_hsv, imread_bgr, imread_bgra, imread_gray, in_range_3ch,
    match_template_gray, min_max_loc, resize_bgr, resize_bgra_area, resize_gray, sobel_x_gray,
    sobel_y_gray, warp_affine_bgra,
};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

// ----------------------------------------------------------------------------- Anchor & FavoursLocator

pub fn anchor_in_row(bgr: &ImageBgr, tmpl_gray: &ImageGray, y: i32, radius: i32) -> (f64, Point) {
    let band_y = (y - radius).max(0);
    let band_h = (tmpl_gray.height as i32 + 2 * radius).min(bgr.height as i32 - band_y);
    if band_h < tmpl_gray.height as i32 || bgr.width < tmpl_gray.width {
        return (0.0, Point::default());
    }
    let strip = bgr.crop(Rect::new(0, band_y, bgr.width as i32, band_h));
    let gray = cvt_bgr_to_gray(&strip);
    let map = match_template_gray(&gray, tmpl_gray, MatchMethod::CcoeffNormed);
    let mm = min_max_loc(&map);
    (mm.max_val, Point::new(mm.max_loc.x, band_y + mm.max_loc.y))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FavoursGrid {
    pub mode: UiMode,
    pub bounds: PixelBox,
    pub cell: f64,
    pub anchor_score: f64,
}

impl FavoursGrid {
    pub fn cell_box(&self, cx: i32, cy: i32, w: i32, h: i32) -> PixelBox {
        let left = (self.bounds.x as f64 + cx as f64 * self.cell).round() as i32;
        let top = (self.bounds.y as f64 + cy as f64 * self.cell).round() as i32;
        let right = (self.bounds.x as f64 + (cx + w) as f64 * self.cell).round() as i32;
        let bottom = (self.bounds.y as f64 + (cy + h) as f64 * self.cell).round() as i32;
        PixelBox::new(left, top, right - left, bottom - top)
    }
}

pub struct FavoursLocator {
    anchor: ImageGray,
    anchor_half: ImageGray,
}

impl FavoursLocator {
    pub const CELL: f64 = 70.18;
    const SEARCH_RADIUS: i32 = 16;
    const MIN_SCORE: f64 = 0.70;
    const PROBE_MIN_SCORE: f64 = 0.60;
    const PROBE_REF_Y0: i32 = 1040;
    const PROBE_REF_H: i32 = 195;

    pub fn load(ui_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let anchor = imread_gray(ui_dir.as_ref().join("favours-tribute-bar.png"))?;
        let anchor_half = resize_gray(
            &anchor,
            (anchor.width / 2).max(1),
            (anchor.height / 2).max(1),
            Interpolation::Area,
        );
        Ok(Self {
            anchor,
            anchor_half,
        })
    }

    /// Screen-coordinate strip covering both KB+M and Controller Ritual tribute-bar positions
    /// (~13% of screen height), used for ultra-cheap sub-rect probing while in a combat map.
    pub fn probe_screen_rect(&self, client_box: PixelBox) -> PixelBox {
        let view = GameView::new(client_box.width, client_box.height);
        let sy = (Self::PROBE_REF_Y0 as f64 * view.scale).floor() as i32;
        let sh = ((Self::PROBE_REF_H as f64 * view.scale).ceil() as i32)
            .min(client_box.height - sy)
            .max(1);
        let sx = client_box.x + view.crop_left;
        let sw = (client_box.width - 2 * view.crop_left).max(1);
        PixelBox::new(sx, client_box.y + sy, sw, sh)
    }

    /// Ultra-fast (~0.5ms) half-resolution check on the sub-rect returned by `probe_screen_rect`.
    /// Returns `true` only if the Ritual Favours tribute bar is likely visible.
    pub fn probe_band(&self, band_bgr: &ImageBgr, client_box: PixelBox) -> bool {
        if band_bgr.is_empty() {
            return false;
        }
        let view = GameView::new(client_box.width, client_box.height);
        let target_w = ((band_bgr.width as f64 / view.scale) * 0.5).round().max(1.0) as usize;
        let target_h = ((band_bgr.height as f64 / view.scale) * 0.5).round().max(1.0) as usize;
        if target_w < self.anchor_half.width || target_h < self.anchor_half.height {
            return false;
        }
        let gray = cvt_bgr_to_gray(band_bgr);
        let half = resize_gray(&gray, target_w, target_h, Interpolation::Area);
        let map = match_template_gray(&half, &self.anchor_half, MatchMethod::CcoeffNormed);
        min_max_loc(&map).max_val >= Self::PROBE_MIN_SCORE
    }

    pub fn locate(&self, bgr: &ImageBgr) -> Option<FavoursGrid> {
        // Ultra-fast (~0.4ms) half-res band probe before running 2 full-res FFTs (~25ms)
        let band_rect = Rect::new(
            0,
            Self::PROBE_REF_Y0,
            bgr.width as i32,
            Self::PROBE_REF_H,
        )
        .intersect(bgr.bounds());
        if band_rect.is_empty() {
            return None;
        }
        let band = bgr.crop(band_rect);
        let client_ref = PixelBox::new(0, 0, bgr.width as i32, bgr.height as i32);
        if !self.probe_band(&band, client_ref) {
            return None;
        }

        let modes = [
            (UiMode::KeyboardMouse, 356, 30, 705),
            (UiMode::Controller, 411, 31, 706),
        ];
        let mut best: Option<FavoursGrid> = None;
        for (mode, top, dx, dy) in modes {
            let (score, at) = anchor_in_row(bgr, &self.anchor, top + dy, Self::SEARCH_RADIUS);
            if score >= Self::MIN_SCORE
                && best.as_ref().is_none_or(|b| score > b.anchor_score)
            {
                let bounds = PixelBox::new(
                    at.x - dx,
                    at.y - dy,
                    (Self::CELL * 12.0).round() as i32,
                    (Self::CELL * 10.0).round() as i32,
                );
                best = Some(FavoursGrid {
                    mode,
                    bounds,
                    cell: Self::CELL,
                    anchor_score: score,
                });
            }
        }
        best
    }
}

// ----------------------------------------------------------------------------- Recognizer (24x48)

const FEAT_W: usize = 24;
const FEAT_H: usize = 48;
const FEAT_N: usize = FEAT_W * FEAT_H;

struct RefFeatures {
    catalog_id: String,
    name: String,
    gray: Vec<f32>,
    edge: Vec<f32>,
    color: Vec<f32>,
    mask: Vec<f32>,
    min_score: f64,
    learned: bool,
}

pub struct Recognizer {
    refs_by_size: HashMap<(i32, i32), Vec<RefFeatures>>,
}

impl Recognizer {
    pub fn build(
        catalog: &Catalog,
        catalog_dir: impl AsRef<Path>,
        model: Option<&AppearanceModel>,
    ) -> Self {
        let dir = catalog_dir.as_ref();
        let mut refs_by_size: HashMap<(i32, i32), Vec<RefFeatures>> = HashMap::new();
        let mut names_by_id: HashMap<&str, &CatalogItem> = HashMap::new();

        // Decode and featurize all catalog items in parallel across CPU cores (~10x faster startup)
        let built: Vec<((i32, i32), Vec<RefFeatures>)> = catalog
            .items
            .par_iter()
            .filter(|item| item.width > 0 && item.height > 0 && item.width <= 2 && item.height <= 4)
            .filter_map(|item| {
                let path = dir.join(&item.image);
                let (bgra, channels) = imread_bgra(&path).ok()?;
                if channels != 4 {
                    return None;
                }
                let fitted = fit_to_slot(&bgra, item.width, item.height);
                let variants: &[(f64, f64, f64)] = if item.id.starts_with("Omen_") {
                    &[
                        (1.0, 0.0, 0.0),
                        (0.96, -0.025, 0.0),
                        (0.96, -0.025, -0.025),
                        (0.78, 0.0, 0.0),
                    ]
                } else if item.kind == "currency" && item.width == 1 && item.height == 1 {
                    &[(1.0, 0.0, 0.0), (0.78, 0.0, 0.0)]
                } else {
                    &[(1.0, 0.0, 0.0)]
                };
                let mut feats = Vec::with_capacity(variants.len());
                for &(s, sx, sy) in variants {
                    let warped = if (s - 1.0).abs() < 1e-6 && sx == 0.0 && sy == 0.0 {
                        fitted.clone()
                    } else {
                        let w = fitted.width as f64;
                        let h = fitted.height as f64;
                        let m = [
                            [s, 0.0, w * ((1.0 - s) * 0.5 + sx)],
                            [0.0, s, h * ((1.0 - s) * 0.5 + sy)],
                        ];
                        warp_affine_bgra(&fitted, m, fitted.width, fitted.height)
                    };
                    let bgr = warped.to_bgr_premultiplied();
                    let (gray, edge) = describe_bgr(&bgr);
                    let color = color_pixels(&bgr);
                    let mask = alpha_mask(&warped.alpha_channel(), item.width, item.height);
                    feats.push(RefFeatures {
                        catalog_id: item.id.clone(),
                        name: item.name_en.clone(),
                        gray,
                        edge,
                        color,
                        mask,
                        min_score: 0.0,
                        learned: false,
                    });
                }
                Some(((item.width, item.height), feats))
            })
            .collect();

        for item in &catalog.items {
            names_by_id.insert(item.id.as_str(), item);
        }
        for (sz_key, feats) in built {
            refs_by_size.entry(sz_key).or_default().extend(feats);
        }

        if let Some(m) = model
            && m.catalog_version == catalog.version
        {
            for p in &m.prototypes {
                let Some(item) = names_by_id.get(p.catalog_id.as_str()) else {
                    continue;
                };
                if p.gray.len() != FEAT_N || p.edge.len() != FEAT_N || p.color.len() != FEAT_N * 3 {
                    continue;
                }
                let mask = example_mask(p.columns, p.rows);
                refs_by_size
                    .entry((p.columns, p.rows))
                    .or_default()
                    .push(RefFeatures {
                        catalog_id: p.catalog_id.clone(),
                        name: item.name_en.clone(),
                        gray: p.gray.clone(),
                        edge: p.edge.clone(),
                        color: p.color.clone(),
                        mask,
                        min_score: 0.82,
                        learned: true,
                    });
            }
        }

        Self { refs_by_size }
    }

    pub fn occupied_grid(&self, bgr: &ImageBgr, grid: &FavoursGrid) -> [bool; 120] {
        let mut occ = [false; 120];
        for cy in 0..10 {
            for cx in 0..12 {
                let b = grid.cell_box(cx, cy, 1, 1);
                let c = grid.cell;
                let rx = b.x + (c * 0.09) as i32;
                let ry = b.y + (c * 0.08) as i32;
                let rw = ((c * 0.80) as i32).max(4);
                let rh = ((c * 0.80) as i32).max(4);
                let crop = bgr.crop(Rect::new(rx, ry, rw, rh));
                if crop.is_empty() {
                    continue;
                }
                let mut n = 0usize;
                let mut blue = 0usize;
                let mut red = 0usize;
                let mut green = 0usize;
                let mut bright = 0usize;
                for y in (0..crop.height).step_by(2) {
                    for x in (0..crop.width).step_by(2) {
                        n += 1;
                        let p = crop.get(x, y);
                        if ItemGround::is_blue(p) {
                            blue += 1;
                        }
                        if ItemGround::is_red(p) {
                            red += 1;
                        }
                        if ItemGround::is_green(p) {
                            green += 1;
                        }
                        if p[0].max(p[1]).max(p[2]) > 65 {
                            bright += 1;
                        }
                    }
                }
                if n > 0 {
                    let nf = n as f64;
                    occ[(cy * 12 + cx) as usize] = (blue as f64 / nf) > 0.14
                        || (red as f64 / nf) > 0.14
                        || (green as f64 / nf) > 0.14
                        || (bright as f64 / nf) > 0.08;
                }
            }
        }
        occ
    }

    pub fn recognize(&self, bgr: &ImageBgr, grid: &FavoursGrid) -> Vec<ItemMatch> {
        let occ = self.occupied_grid(bgr, grid);
        let mut proposals: Vec<Vec<Proposal>> = vec![Vec::new(); 120];

        for cy in 0..10 {
            for cx in 0..12 {
                if !occ[(cy * 12 + cx) as usize] {
                    continue;
                }
                for (&(cols, rows), refs) in &self.refs_by_size {
                    if cx + cols > 12 || cy + rows > 10 {
                        continue;
                    }
                    let mut all_occ = true;
                    for dy in 0..rows {
                        for dx in 0..cols {
                            if !occ[((cy + dy) * 12 + (cx + dx)) as usize] {
                                all_occ = false;
                                break;
                            }
                        }
                    }
                    if !all_occ {
                        continue;
                    }

                    let bounds = grid.cell_box(cx, cy, cols, rows);
                    let crop = bgr.crop(bounds.to_rect());
                    if crop.is_empty() {
                        continue;
                    }
                    let (g, e) = describe_bgr(&crop);
                    let c = color_pixels(&crop);

                    let mut best_by_id: HashMap<&str, (&RefFeatures, f64)> = HashMap::new();
                    let mut learned_best: HashMap<&str, f64> = HashMap::new();
                    for r in refs {
                        let s = 0.70 * weighted_corr(&g, &r.gray, &r.mask)
                            + 0.30 * weighted_corr(&e, &r.edge, &r.mask)
                            - color_penalty(&c, &r.color, &r.mask);
                        if r.min_score > 0.0 && s < r.min_score {
                            continue;
                        }
                        if r.learned {
                            let le = learned_best.entry(&r.catalog_id).or_insert(f64::NEG_INFINITY);
                            if s > *le {
                                *le = s;
                            }
                        } else {
                            best_by_id
                                .entry(&r.catalog_id)
                                .and_modify(|e| {
                                    if s > e.1 {
                                        *e = (r, s);
                                    }
                                })
                                .or_insert((r, s));
                        }
                    }

                    // Gate learned prototypes by lead >= 0.04
                    let mut learned_sorted: Vec<(&str, f64)> = learned_best.into_iter().collect();
                    learned_sorted.sort_by(|a, b| b.1.total_cmp(&a.1));
                    let allow_learned = match learned_sorted.as_slice() {
                        [(_, s1)] => *s1 >= 0.82,
                        [(_, s1), (_, s2), ..] => *s1 >= 0.82 && (s1 - s2) >= 0.04,
                        _ => false,
                    };
                    if allow_learned {
                        for r in refs.iter().filter(|r| r.learned) {
                            if let Some(&(_, s)) =
                                learned_sorted.iter().find(|&&(id, _)| id == r.catalog_id)
                            {
                                best_by_id
                                    .entry(&r.catalog_id)
                                    .and_modify(|e| {
                                        if s > e.1 {
                                            *e = (r, s);
                                        }
                                    })
                                    .or_insert((r, s));
                            }
                        }
                    }

                    let mut ranked: Vec<(&RefFeatures, f64)> = best_by_id
                        .into_values()
                        .filter(|&(_, s)| s > 0.0)
                        .collect();
                    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
                    if ranked.is_empty() {
                        continue;
                    }
                    let margin = if ranked.len() >= 2 {
                        ranked[0].1 - ranked[1].1
                    } else {
                        ranked[0].1
                    };
                    if cols * rows > 1 && (ranked[0].1 < 0.60 || margin < 0.10) {
                        continue;
                    }

                    for (r, s) in ranked.into_iter().take(3) {
                        let m = if s == 0.0 { 0.0 } else { margin };
                        proposals[(cy * 12 + cx) as usize].push(Proposal {
                            cell_x: cx,
                            cell_y: cy,
                            cols,
                            rows,
                            bounds,
                            catalog_id: r.catalog_id.clone(),
                            name: r.name.clone(),
                            score: s,
                            margin: m,
                            mask: rect_bitmask(cx, cy, cols, rows),
                        });
                    }
                }
            }
        }

        partition_grid(&proposals)
            .into_iter()
            .map(|p| ItemMatch {
                cell_x: p.cell_x,
                cell_y: p.cell_y,
                cols: p.cols,
                rows: p.rows,
                bounds: p.bounds,
                catalog_id: p.catalog_id,
                name: p.name,
                score: p.score,
                margin: p.margin,
                uncertain: p.score < 0.45 || p.margin < 0.03,
                group: None,
                resolved_by: None,
                stack_count: None,
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
struct Proposal {
    cell_x: i32,
    cell_y: i32,
    cols: i32,
    rows: i32,
    bounds: PixelBox,
    catalog_id: String,
    name: String,
    score: f64,
    margin: f64,
    mask: u128,
}

fn rect_bitmask(cx: i32, cy: i32, cols: i32, rows: i32) -> u128 {
    let mut m = 0u128;
    for dy in 0..rows {
        for dx in 0..cols {
            let bit = ((cy + dy) * 12 + (cx + dx)) as u32;
            m |= 1u128 << bit;
        }
    }
    m
}

/// Exact Beam DP grid partitioner (`RegionPartitioner.cs`, beam width 96 over 120 cells).
fn partition_grid(proposals: &[Vec<Proposal>]) -> Vec<Proposal> {
    #[derive(Clone)]
    struct State {
        covered: u128,
        score: f64,
        picked: Vec<Proposal>,
    }

    let mut beam = vec![State {
        covered: 0,
        score: 0.0,
        picked: Vec::new(),
    }];

    for (cell, cell_props) in proposals.iter().enumerate().take(120) {
        let bit = 1u128 << cell;
        let past_mask = if cell == 119 {
            u128::MAX
        } else {
            (1u128 << (cell + 1)) - 1
        };
        let mut next_by_frontier: HashMap<u128, State> = HashMap::new();

        for st in beam {
            if (st.covered & bit) != 0 || cell_props.is_empty() {
                let frontier = st.covered & !past_mask;
                next_by_frontier
                    .entry(frontier)
                    .and_modify(|e| {
                        if st.score > e.score {
                            *e = st.clone();
                        }
                    })
                    .or_insert(st);
                continue;
            }
            for p in cell_props {
                if (st.covered & p.mask) != 0 {
                    continue;
                }
                let covered = st.covered | p.mask;
                let s = p.score.max(0.01);
                let score = st.score + (p.cols * p.rows) as f64 * s * s;
                let frontier = covered & !past_mask;
                let replace = next_by_frontier
                    .get(&frontier)
                    .is_none_or(|e| score > e.score);
                if replace {
                    let mut picked = st.picked.clone();
                    picked.push(p.clone());
                    next_by_frontier.insert(
                        frontier,
                        State {
                            covered,
                            score,
                            picked,
                        },
                    );
                }
            }
        }

        let mut next: Vec<State> = next_by_frontier.into_values().collect();
        next.sort_by(|a, b| b.score.total_cmp(&a.score));
        next.truncate(96);
        beam = next;
    }

    beam.into_iter()
        .max_by(|a, b| a.score.total_cmp(&b.score))
        .map(|s| s.picked)
        .unwrap_or_default()
}

fn fit_to_slot(bgra: &ImageBgra, cols: i32, rows: i32) -> ImageBgra {
    let slot_aspect = cols as f64 / rows as f64;
    let art_aspect = bgra.width as f64 / bgra.height.max(1) as f64;
    let (cw, ch) = if art_aspect < slot_aspect * 0.9 {
        ((bgra.height as f64 * slot_aspect).round() as usize, bgra.height)
    } else if art_aspect > slot_aspect * 1.1 {
        (bgra.width, (bgra.width as f64 / slot_aspect).round() as usize)
    } else {
        return bgra.clone();
    };
    let mut canvas = ImageBgra::new(cw, ch, [0, 0, 0, 0]);
    let ox = (cw.saturating_sub(bgra.width)) / 2;
    let oy = (ch.saturating_sub(bgra.height)) / 2;
    for y in 0..bgra.height {
        for x in 0..bgra.width {
            canvas.set(ox + x, oy + y, bgra.get(x, y));
        }
    }
    canvas
}

fn describe_bgr(bgr: &ImageBgr) -> (Vec<f32>, Vec<f32>) {
    let small = resize_bgr(bgr, FEAT_W, FEAT_H, Interpolation::Area);
    let gray = cvt_bgr_to_gray(&small);
    let gx = sobel_x_gray(&gray);
    let gy = sobel_y_gray(&gray);
    let g: Vec<f32> = gray.data.iter().map(|&v| v as f32).collect();
    let e: Vec<f32> = gx
        .data
        .iter()
        .zip(&gy.data)
        .map(|(&x, &y)| x.abs() + y.abs())
        .collect();
    (g, e)
}

fn color_pixels(bgr: &ImageBgr) -> Vec<f32> {
    let small = resize_bgr(bgr, FEAT_W, FEAT_H, Interpolation::Area);
    let mut out = vec![0.0f32; FEAT_N * 3];
    for (i, p) in small.data.chunks_exact(3).enumerate() {
        let sum = p[0] as f32 + p[1] as f32 + p[2] as f32;
        if sum >= 100.0 {
            out[i * 3] = p[0] as f32 / sum;
            out[i * 3 + 1] = p[1] as f32 / sum;
            out[i * 3 + 2] = p[2] as f32 / sum;
        }
    }
    out
}

#[inline]
fn corner_of_one_cell(x: usize, y: usize, cols: i32, rows: i32) -> bool {
    cols == 1 && rows == 1 && ((x < 8 && y < 15) || (x > 15 && y > 31))
}

fn alpha_mask(alpha: &ImageGray, cols: i32, rows: i32) -> Vec<f32> {
    let small = resize_gray(alpha, FEAT_W, FEAT_H, Interpolation::Linear);
    let mut mask = vec![0.0f32; FEAT_N];
    for y in 2..=45 {
        for x in 2..=21 {
            if corner_of_one_cell(x, y, cols, rows) {
                continue;
            }
            let a = small.get(x, y);
            if a > 80 {
                mask[y * FEAT_W + x] = a as f32 / 255.0;
            }
        }
    }
    mask
}

fn example_mask(cols: i32, rows: i32) -> Vec<f32> {
    let mut mask = vec![0.0f32; FEAT_N];
    for y in 3..45 {
        for x in 2..22 {
            if !corner_of_one_cell(x, y, cols, rows) {
                mask[y * FEAT_W + x] = 1.0;
            }
        }
    }
    mask
}

fn weighted_corr(a: &[f32], b: &[f32], m: &[f32]) -> f64 {
    let mut wsum = 0.0f64;
    let mut ma = 0.0f64;
    let mut mb = 0.0f64;
    for i in 0..a.len() {
        let w = m[i] as f64;
        if w > 0.0 {
            wsum += w;
            ma += w * a[i] as f64;
            mb += w * b[i] as f64;
        }
    }
    if wsum < 8.0 {
        return -1.0;
    }
    ma /= wsum;
    mb /= wsum;
    let mut cov = 0.0f64;
    let mut va = 0.0f64;
    let mut vb = 0.0f64;
    for i in 0..a.len() {
        let w = m[i] as f64;
        if w > 0.0 {
            let da = a[i] as f64 - ma;
            let db = b[i] as f64 - mb;
            cov += w * da * db;
            va += w * da * da;
            vb += w * db * db;
        }
    }
    cov / (va * vb).max(1.0).sqrt()
}

fn color_penalty(a: &[f32], b: &[f32], m: &[f32]) -> f64 {
    let mut sat = 0.0f64;
    let mut dist = 0.0f64;
    let mut n = 0usize;
    for (i, &mv) in m.iter().enumerate() {
        if mv == 0.0 {
            continue;
        }
        let j = i * 3;
        let sa = a[j] + a[j + 1] + a[j + 2];
        let sb = b[j] + b[j + 1] + b[j + 2];
        if sa >= 0.5 && sb >= 0.5 {
            let mx = a[j].max(a[j + 1]).max(a[j + 2]);
            let mn = a[j].min(a[j + 1]).min(a[j + 2]);
            sat += (mx - mn) as f64;
            dist += (a[j] - b[j]).abs() as f64
                + (a[j + 1] - b[j + 1]).abs() as f64
                + (a[j + 2] - b[j + 2]).abs() as f64;
            n += 1;
        }
    }
    if n > 12 && (sat / n as f64) > 0.10 {
        0.45 * dist / n as f64
    } else {
        0.0
    }
}

// ----------------------------------------------------------------------------- OmenGroups

pub struct OmenGroups {
    member_to_group: HashMap<String, Vec<String>>,
}

impl OmenGroups {
    pub fn build(catalog: &Catalog) -> Self {
        let mut by_stem: HashMap<String, Vec<String>> = HashMap::new();
        for item in &catalog.items {
            if let Some(stem) = voodoo_omen_stem(&item.art) {
                by_stem.entry(stem).or_default().push(item.id.clone());
            }
        }
        let mut member_to_group = HashMap::new();
        for (_, members) in by_stem {
            if members.len() > 1 {
                for m in &members {
                    member_to_group.insert(m.clone(), members.clone());
                }
            }
        }
        Self { member_to_group }
    }

    pub fn mark_greyed(&self, bgr: &ImageBgr, items: &mut [ItemMatch]) {
        for item in items.iter_mut() {
            if item.cols != 1 || item.rows != 1 {
                continue;
            }
            let Some(group) = self.member_to_group.get(&item.catalog_id) else {
                continue;
            };
            if is_grey_omen(bgr, item.bounds) {
                item.uncertain = true;
                item.group = Some(group.clone());
            }
        }
    }
}

fn voodoo_omen_stem(art: &str) -> Option<String> {
    let idx = art.rfind("/VoodooOmens")?;
    let tail = &art[idx + 1..];
    let prefix_len = "VoodooOmens".len();
    let digits_end = tail[prefix_len..]
        .find(|c: char| !c.is_ascii_digit())
        .map(|i| prefix_len + i)
        .unwrap_or(tail.len());
    if digits_end == prefix_len {
        return None;
    }
    if tail[digits_end..].chars().all(|c| c.is_ascii_alphabetic()) {
        Some(tail[..digits_end].to_string())
    } else {
        None
    }
}

fn is_grey_omen(bgr: &ImageBgr, bounds: PixelBox) -> bool {
    let s = bounds.width as f64 / 70.0;
    let crop = bgr.crop(Rect::new(
        bounds.x + (12.0 * s).round() as i32,
        bounds.y + (14.0 * s).round() as i32,
        (38.0 * s).round().max(1.0) as i32,
        (36.0 * s).round().max(1.0) as i32,
    ));
    if crop.is_empty() {
        return false;
    }
    let hsv = cvt_bgr_to_hsv(&crop);
    let mut sats = Vec::new();
    for p in hsv.data.chunks_exact(3) {
        if p[2] >= 60 {
            sats.push(p[1]);
        }
    }
    if sats.len() <= 20 {
        return false;
    }
    sats.sort_unstable();
    sats[(sats.len() as f64 * 0.75) as usize] < 80
}

// ----------------------------------------------------------------------------- RarityCorners

struct CornerTemplate {
    w: usize,
    h: usize,
    pixels: Vec<(usize, usize, f64)>,
    length: f64,
}

pub struct RarityCorners {
    top_left: CornerTemplate,
    bottom_right: CornerTemplate,
}

impl RarityCorners {
    pub fn load(ui_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let dir = ui_dir.as_ref();
        Ok(Self {
            top_left: load_corner(&dir.join("rarity-unique-topleft.png"))?,
            bottom_right: load_corner(&dir.join("rarity-unique-bottomright.png"))?,
        })
    }

    pub fn unmask(&self, bgr: &ImageBgr, catalog: &Catalog, items: &mut [ItemMatch]) {
        let currency_ids: std::collections::HashSet<&str> = catalog
            .items
            .iter()
            .filter(|i| i.kind == "currency")
            .map(|i| i.id.as_str())
            .collect();
        let gray = cvt_bgr_to_gray(bgr);
        for item in items.iter_mut() {
            if item.uncertain || item.cols != 1 || item.rows != 1 {
                continue;
            }
            if !currency_ids.contains(item.catalog_id.as_str()) {
                continue;
            }
            let tl = corner_score(&gray, &self.top_left, item.bounds.x, item.bounds.y, 3);
            let br = corner_score(
                &gray,
                &self.bottom_right,
                item.bounds.right() - self.bottom_right.w as i32,
                item.bounds.bottom() - self.bottom_right.h as i32,
                3,
            );
            if tl >= 0.66 || br >= 0.66 {
                item.uncertain = true;
            }
        }
    }
}

fn load_corner(path: &Path) -> anyhow::Result<CornerTemplate> {
    let (bgra, _) = imread_bgra(path)?;
    let nw = (bgra.width as f64 * 0.90).round().max(1.0) as usize;
    let nh = (bgra.height as f64 * 0.90).round().max(1.0) as usize;
    let resized = resize_bgra_area(&bgra, nw, nh);
    let gray = resized.to_gray();
    let alpha = resized.alpha_channel();
    let mask = ImageGray {
        width: nw,
        height: nh,
        data: alpha
            .data
            .iter()
            .map(|&a| if a > 100 { 255 } else { 0 })
            .collect(),
    };
    let bb = bounding_rect(&mask);
    let mut raw = Vec::new();
    for y in bb.y..bb.bottom() {
        for x in bb.x..bb.right() {
            if mask.get(x as usize, y as usize) != 0 {
                raw.push((
                    (x - bb.x) as usize,
                    (y - bb.y) as usize,
                    gray.get(x as usize, y as usize) as f64,
                ));
            }
        }
    }
    let mean = raw.iter().map(|p| p.2).sum::<f64>() / raw.len().max(1) as f64;
    let mut sum2 = 0.0;
    let pixels: Vec<_> = raw
        .into_iter()
        .map(|(x, y, v)| {
            let d = v - mean;
            sum2 += d * d;
            (x, y, d)
        })
        .collect();
    let length = sum2.sqrt();
    anyhow::ensure!(length >= 1.0, "degenerate corner template {:?}", path);
    Ok(CornerTemplate {
        w: bb.width as usize,
        h: bb.height as usize,
        pixels,
        length,
    })
}

fn corner_score(gray: &ImageGray, tmpl: &CornerTemplate, base_x: i32, base_y: i32, search: i32) -> f64 {
    let n = tmpl.pixels.len() as f64;
    let mut best = 0.0f64;
    for dy in -search..=search {
        for dx in -search..=search {
            let ox = base_x + dx;
            let oy = base_y + dy;
            if ox < 0
                || oy < 0
                || ox + tmpl.w as i32 > gray.width as i32
                || oy + tmpl.h as i32 > gray.height as i32
            {
                continue;
            }
            let mut sum = 0.0;
            let mut sum2 = 0.0;
            let mut dot = 0.0;
            for &(px, py, tv) in &tmpl.pixels {
                let iv = gray.get((ox as usize) + px, (oy as usize) + py) as f64;
                sum += iv;
                sum2 += iv * iv;
                dot += iv * tv;
            }
            let spread = sum2 - (sum * sum) / n;
            if spread > 1e-6 {
                let s = dot / (spread.sqrt() * tmpl.length);
                if s > best {
                    best = s;
                }
            }
        }
    }
    best
}

// ----------------------------------------------------------------------------- SelectionDetector

pub struct SelectionDetector {
    caret_mask: ImageGray,
}

impl SelectionDetector {
    pub fn load(ui_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let bgr = imread_bgr(ui_dir.as_ref().join("controller-caret.png"))?;
        let caret_mask = in_range_3ch(&bgr, [120, 185, 200], [255, 255, 255]);
        Ok(Self { caret_mask })
    }

    pub fn locate(&self, bgr: &ImageBgr, grid: &FavoursGrid) -> Option<Point> {
        let area = Rect::new(
            grid.bounds.x - 10,
            grid.bounds.y,
            grid.bounds.width + 20,
            grid.bounds.height + 20,
        )
        .intersect(bgr.bounds());
        let crop = bgr.crop(area);
        let mask = in_range_3ch(&crop, [120, 185, 200], [255, 255, 255]);
        let map = match_template_gray(&mask, &self.caret_mask, MatchMethod::CcoeffNormed);
        let mm = min_max_loc(&map);
        if mm.max_val < 0.55 {
            return None;
        }
        Some(Point::new(
            area.x + mm.max_loc.x + self.caret_mask.width as i32 / 2,
            area.y + mm.max_loc.y + 14,
        ))
    }

    pub fn selected_index(&self, bgr: &ImageBgr, grid: &FavoursGrid, items: &[ItemMatch]) -> Option<usize> {
        let p = self.locate(bgr, grid)?;
        items.iter().position(|it| {
            (it.bounds.bottom() - p.y).abs() <= 8 && (it.bounds.center_x() - p.x).abs() <= 10
        })
    }
}

// ----------------------------------------------------------------------------- CellMemory

#[derive(Debug, Clone, Copy)]
pub struct CellLook {
    pub structure: f64,
    pub brightness: f64,
}

impl CellLook {
    pub fn between(then: &[u8], now: &[u8]) -> Self {
        let n = then.len().min(now.len());
        if n == 0 {
            return Self {
                structure: 0.0,
                brightness: 1.0,
            };
        }
        let mut s_t = 0.0;
        let mut s_n = 0.0;
        let mut s_tt = 0.0;
        let mut s_nn = 0.0;
        let mut s_tn = 0.0;
        let mut ratios = Vec::new();
        for i in 0..n {
            let t = then[i] as f64;
            let c = now[i] as f64;
            s_t += t;
            s_n += c;
            s_tt += t * t;
            s_nn += c * c;
            s_tn += t * c;
            if then[i] > 12 {
                ratios.push(c / t);
            }
        }
        let nf = n as f64;
        let vt = s_tt - (s_t * s_t) / nf;
        let vn = s_nn - (s_n * s_n) / nf;
        let structure = if vt > 0.0 && vn > 0.0 {
            (s_tn - (s_t * s_n) / nf) / (vt * vn).sqrt()
        } else {
            0.0
        };
        let brightness = if ratios.len() >= 30 {
            ratios.sort_by(|a, b| a.total_cmp(b));
            ratios[ratios.len() / 2]
        } else {
            (s_n / nf + 1.0) / (s_t / nf + 1.0)
        };
        Self {
            structure,
            brightness,
        }
    }

    pub fn is_covered(self) -> bool {
        self.brightness < 0.40
    }
    pub fn is_uncovered(self) -> bool {
        self.brightness > 2.5
    }
    pub fn is_visible(self) -> bool {
        !self.is_covered() && !self.is_uncovered()
    }
    pub fn is_same(self) -> bool {
        self.is_visible() && self.structure >= 0.80
    }
    pub fn is_replaced(self) -> bool {
        self.structure < 0.20
    }
}

pub struct CellMemory {
    pub grid: FavoursGrid,
    baseline: ImageGray,
    stored: [bool; 120],
}

impl CellMemory {
    pub fn capture(bgr: &ImageBgr, grid: FavoursGrid, stored: [bool; 120]) -> Self {
        let crop = bgr.crop(grid.bounds.to_rect());
        let baseline = cvt_bgr_to_gray(&crop);
        Self {
            grid,
            baseline,
            stored,
        }
    }

    pub fn still_there(&self, bgr: &ImageBgr) -> bool {
        let now_gray = cvt_bgr_to_gray(&bgr.crop(self.grid.bounds.to_rect()));
        let mut total = 0usize;
        let mut same = 0usize;
        for cell in 0..120usize {
            if !self.stored[cell] {
                continue;
            }
            total += 1;
            let cx = (cell % 12) as i32;
            let cy = (cell / 12) as i32;
            let b = self.grid.cell_box(cx, cy, 1, 1);
            let rel = Rect::new(
                b.x - self.grid.bounds.x,
                b.y - self.grid.bounds.y,
                b.width,
                b.height,
            );
            let then_c = self.baseline.crop(rel);
            let now_c = now_gray.crop(rel);
            if CellLook::between(&then_c.data, &now_c.data).is_same() {
                same += 1;
            }
        }
        total > 0 && (same as f64 / total as f64) >= 0.25
    }

    pub fn window_dimmed(&self, bgr: &ImageBgr) -> bool {
        let now_gray = cvt_bgr_to_gray(&bgr.crop(self.grid.bounds.to_rect()));
        let mut total = 0usize;
        let mut dimmed = 0usize;
        for cell in 0..120usize {
            if !self.stored[cell] {
                continue;
            }
            total += 1;
            let cx = (cell % 12) as i32;
            let cy = (cell / 12) as i32;
            let b = self.grid.cell_box(cx, cy, 1, 1);
            let rel = Rect::new(
                b.x - self.grid.bounds.x,
                b.y - self.grid.bounds.y,
                b.width,
                b.height,
            );
            let then_c = self.baseline.crop(rel);
            let now_c = now_gray.crop(rel);
            if CellLook::between(&then_c.data, &now_c.data).brightness < 0.70 {
                dimmed += 1;
            }
        }
        total > 0 && (dimmed as f64 / total as f64) >= 0.90
    }
}
