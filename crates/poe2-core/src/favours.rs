//! Brightness- and HDR-invariant PoE2 Ritual Favours 12×10 grid detector.
//!
//! Strictly passive, pure-Rust analysis of a single manually captured frame (`&ImageBgr`).
//! Performs zero screen captures, zero polling, and zero input injection — preserving
//! `ggg_policy_manual_capture_only_invariant`.
//!
//! Detection method:
//! 1. Normalize the captured frame to 1440p reference coordinates via [`GameView`].
//! 2. Compute a single grayscale integral image (`integral_gray`) in O(W·H).
//! 3. Score candidate 12×10 grid bounding boxes using a **48×6 integral-image normalized
//!    luminance strip** (48 horizontal bins = 4 sub-bins per column × 12 columns, 6 vertical
//!    bands) correlated via zero-mean unit-variance Pearson NCC against the periodic cell-border
//!    comb signature, combined with an orthogonal 10-row vertical periodicity verifier.
//! 4. Because every strip is Z-score normalized (`(v - mean) / std`), linear brightness/HDR
//!    gain shifts cancel out cleanly without requiring prior calibration.

use crate::models::{GameView, ItemGround, PixelBox};
use poe2_cv::{ImageBgr, Rect, cvt_bgr_to_gray, estimate_hdr_gain, integral_gray};
use serde::{Deserialize, Serialize};

/// Number of columns in PoE2's Ritual Favours item grid.
pub const FAVOURS_COLS: usize = 12;
/// Number of rows in PoE2's Ritual Favours item grid.
pub const FAVOURS_ROWS: usize = 10;
/// Horizontal bins in the normalized luminance strip (`12 columns × 4 sub-bins/col = 48`).
pub const STRIP_COLS: usize = 48;
/// Vertical bands in the normalized luminance strip.
pub const STRIP_ROWS: usize = 6;
/// Minimum normalized strip + row-comb confidence required to accept a Ritual Favours grid.
pub const DEFAULT_MIN_CONFIDENCE: f64 = 0.55;

/// Configurable search bounds for [`detect_ritual_favours_grid_with_config`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FavoursDetectConfig {
    /// Minimum candidate cell size in 1440p reference pixels.
    pub min_cell_px: usize,
    /// Maximum candidate cell size in 1440p reference pixels.
    pub max_cell_px: usize,
    /// Search region `(x_min, x_max)` fraction of normalized frame width.
    pub search_x_frac: (f64, f64),
    /// Search region `(y_min, y_max)` fraction of normalized frame height.
    pub search_y_frac: (f64, f64),
    /// Coarse step in pixels for candidate top-left `(x, y)` scanning.
    pub coarse_step_px: usize,
    /// Coarse step in pixels for candidate `cell_size`.
    pub cell_step_px: usize,
    /// Minimum combined confidence score (`0.0..=1.0`).
    pub min_confidence: f64,
}

impl Default for FavoursDetectConfig {
    fn default() -> Self {
        Self {
            min_cell_px: 56,
            max_cell_px: 84,
            search_x_frac: (0.02, 0.55),
            search_y_frac: (0.08, 0.48),
            coarse_step_px: 6,
            cell_step_px: 2,
            min_confidence: DEFAULT_MIN_CONFIDENCE,
        }
    }
}

/// One cell of the detected 12×10 Ritual Favours item grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FavoursCell {
    pub col: usize,
    pub row: usize,
    pub bounds: PixelBox,
    /// True when the cell interior shows PoE2 item-ground tint or bright icon contrast.
    pub occupied: bool,
    /// Fraction of perimeter-ring pixels matching PoE2 item-ground colors.
    pub ground_share: f64,
}

/// Detected 12×10 Ritual Favours window grid in 1440p reference coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RitualFavoursGrid {
    pub grid_box: PixelBox,
    pub cols: usize,
    pub rows: usize,
    pub cell_width: f64,
    pub cell_height: f64,
    /// Combined brightness/HDR-invariant correlation score (`0.0..=1.0`).
    pub confidence: f64,
    /// Horizontal 48×6 strip Pearson NCC score (`-1.0..=1.0`).
    pub strip_ncc: f64,
    /// Vertical 10-row divider comb score (`-1.0..=1.0`).
    pub row_ncc: f64,
    /// Optional linear-light HDR gain estimated from navy cell pixels inside the grid.
    pub hdr_gain: Option<f32>,
    /// All 120 cells ordered row-major (`row * 12 + col`).
    pub cells: Vec<FavoursCell>,
}

impl RitualFavoursGrid {
    /// Return the 1440p reference bounding box of cell `(col, row)`.
    pub fn cell_rect(&self, col: usize, row: usize) -> Option<PixelBox> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        self.cells.get(row * self.cols + col).map(|c| c.bounds)
    }

    /// Count how many of the 120 cells appear occupied by a favour item.
    pub fn occupied_count(&self) -> usize {
        self.cells.iter().filter(|c| c.occupied).count()
    }
}

#[inline]
fn rect_mean(integ: &[u64], iw: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> f64 {
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let sum = integ[y1 * iw + x1] + integ[y0 * iw + x0]
        - integ[y0 * iw + x1]
        - integ[y1 * iw + x0];
    let area = ((x1 - x0) * (y1 - y0)) as f64;
    sum as f64 / area
}

/// Sample a `48 × 6` normalized (zero-mean, unit-variance) luminance strip from an integral
/// image over `(x0, y0, width, height)`.
///
/// Returns `None` if the region has near-zero variance (flat/solid color).
pub fn sample_normalized_strip_48x6(
    integ: &[u64],
    img_w: usize,
    img_h: usize,
    x0: usize,
    y0: usize,
    width: usize,
    height: usize,
) -> Option<[f64; STRIP_COLS * STRIP_ROWS]> {
    if width < STRIP_COLS || height < STRIP_ROWS || x0 + width > img_w || y0 + height > img_h {
        return None;
    }
    let iw = img_w + 1;
    let mut vals = [0.0f64; STRIP_COLS * STRIP_ROWS];
    let mut sum = 0.0;

    for r in 0..STRIP_ROWS {
        let ry0 = y0 + (r * height) / STRIP_ROWS;
        let ry1 = (y0 + ((r + 1) * height) / STRIP_ROWS).max(ry0 + 1);
        for c in 0..STRIP_COLS {
            let cx0 = x0 + (c * width) / STRIP_COLS;
            let cx1 = (x0 + ((c + 1) * width) / STRIP_COLS).max(cx0 + 1);
            let m = rect_mean(integ, iw, cx0, ry0, cx1, ry1);
            vals[r * STRIP_COLS + c] = m;
            sum += m;
        }
    }

    let n = (STRIP_COLS * STRIP_ROWS) as f64;
    let mean = sum / n;
    let mut var = 0.0;
    for v in &mut vals {
        *v -= mean;
        var += *v * *v;
    }
    let std = (var / n).sqrt();
    if std < 1.5 {
        return None;
    }
    for v in &mut vals {
        *v /= std;
    }
    Some(vals)
}

/// Score the 12-column periodicity of a `48 × 6` integral-image luminance strip using a
/// per-column median across the 6 vertical bands followed by zero-mean, unit-variance Pearson NCC.
///
/// Taking the median across the 6 vertical bands makes the `48 × 6` strip robust to bright
/// item artwork occupying individual cells inside the Ritual Favours grid, while Z-score
/// normalization keeps the response strictly invariant to SDR/HDR linear brightness shifts.
pub fn score_strip_48x6_comb(
    integ: &[u64],
    img_w: usize,
    img_h: usize,
    x0: usize,
    y0: usize,
    width: usize,
    height: usize,
) -> Option<f64> {
    if width < STRIP_COLS || height < STRIP_ROWS || x0 + width > img_w || y0 + height > img_h {
        return None;
    }
    let iw = img_w + 1;
    let mut col_med = [0.0f64; STRIP_COLS];
    let mut sum = 0.0;
    let mut band_vals = [0.0f64; STRIP_ROWS];

    for c in 0..STRIP_COLS {
        let cx0 = x0 + (c * width) / STRIP_COLS;
        let cx1 = (x0 + ((c + 1) * width) / STRIP_COLS).max(cx0 + 1);
        for (r, slot) in band_vals.iter_mut().enumerate() {
            let ry0 = y0 + (r * height) / STRIP_ROWS;
            let ry1 = (y0 + ((r + 1) * height) / STRIP_ROWS).max(ry0 + 1);
            *slot = rect_mean(integ, iw, cx0, ry0, cx1, ry1);
        }
        band_vals.sort_by(|a, b| a.total_cmp(b));
        // Lower-median (index 2 of 6) resists up to 50% bright occupied cells per column
        let m = band_vals[STRIP_ROWS / 2 - 1];
        col_med[c] = m;
        sum += m;
    }

    let n = STRIP_COLS as f64;
    let mean = sum / n;
    let mut var = 0.0;
    for v in &mut col_med {
        *v -= mean;
        var += *v * *v;
    }
    let std = (var / n).sqrt();
    if std < 0.75 {
        return None;
    }
    let mut dot = 0.0;
    for (c, &v) in col_med.iter().enumerate() {
        let t = match c % 4 {
            0 | 3 => 1.0,
            _ => -1.0,
        };
        dot += (v / std) * t;
    }
    Some(dot / n)
}

/// Score the 10-row horizontal grid-line periodicity using 40 vertical bins × 6 horizontal bands
/// (lower-median projected across the 6 bands, then Z-score normalized for HDR invariance).
fn score_vertical_row_comb(
    integ: &[u64],
    img_w: usize,
    img_h: usize,
    x0: usize,
    y0: usize,
    width: usize,
    height: usize,
) -> Option<f64> {
    const V_BINS: usize = FAVOURS_ROWS * 4; // 40 vertical bins (4 per row)
    if width < STRIP_ROWS || height < V_BINS || x0 + width > img_w || y0 + height > img_h {
        return None;
    }
    let iw = img_w + 1;
    let mut row_med = [0.0f64; V_BINS];
    let mut sum = 0.0;
    let mut band_vals = [0.0f64; STRIP_ROWS];

    for r in 0..V_BINS {
        let ry0 = y0 + (r * height) / V_BINS;
        let ry1 = (y0 + ((r + 1) * height) / V_BINS).max(ry0 + 1);
        for (b, slot) in band_vals.iter_mut().enumerate() {
            let bx0 = x0 + (b * width) / STRIP_ROWS;
            let bx1 = (x0 + ((b + 1) * width) / STRIP_ROWS).max(bx0 + 1);
            *slot = rect_mean(integ, iw, bx0, ry0, bx1, ry1);
        }
        band_vals.sort_by(|a, b| a.total_cmp(b));
        let m = band_vals[STRIP_ROWS / 2 - 1];
        row_med[r] = m;
        sum += m;
    }

    let n = V_BINS as f64;
    let mean = sum / n;
    let mut var = 0.0;
    for v in &mut row_med {
        *v -= mean;
        var += *v * *v;
    }
    let std = (var / n).sqrt();
    if std < 0.75 {
        return None;
    }
    let mut dot = 0.0;
    for (r, &v) in row_med.iter().enumerate() {
        let t = match r % 4 {
            0 | 3 => 1.0,
            _ => -1.0,
        };
        dot += (v / std) * t;
    }
    Some(dot / n)
}

/// Verify thin grid-divider sharpness right on the exact cell edges (`k * cell_px`) vs cell centers,
/// explicitly anchoring all 4 outer perimeter walls (`col=0`, `col=12`, `row=0`, `row=10`) so a
/// 1-cell shifted candidate cannot tie or beat the true 12×10 grid origin.
fn score_exact_divider_alignment(
    integ: &[u64],
    img_w: usize,
    img_h: usize,
    x0: usize,
    y0: usize,
    cell: usize,
) -> f64 {
    let grid_w = FAVOURS_COLS * cell;
    let grid_h = FAVOURS_ROWS * cell;
    if x0 + grid_w > img_w || y0 + grid_h > img_h || cell < 16 {
        return -1.0;
    }
    let iw = img_w + 1;

    // Measure each of the 13 vertical divider lines and 12 column interiors
    let mut v_walls = [0.0f64; FAVOURS_COLS + 1];
    for (col, slot) in v_walls.iter_mut().enumerate() {
        let bx = (x0 + col * cell).min(img_w - 1);
        let bx0 = bx.saturating_sub(1);
        let bx1 = (bx + 2).min(img_w);
        *slot = rect_mean(integ, iw, bx0, y0, bx1, y0 + grid_h);
    }
    let mut v_inners = [0.0f64; FAVOURS_COLS];
    for (col, slot) in v_inners.iter_mut().enumerate() {
        let ix0 = x0 + col * cell + cell / 4;
        let ix1 = x0 + col * cell + (cell * 3) / 4;
        *slot = rect_mean(integ, iw, ix0, y0, ix1, y0 + grid_h);
    }

    // Measure each of the 11 horizontal divider lines and 10 row interiors
    let mut h_walls = [0.0f64; FAVOURS_ROWS + 1];
    for (row, slot) in h_walls.iter_mut().enumerate() {
        let by = (y0 + row * cell).min(img_h - 1);
        let by0 = by.saturating_sub(1);
        let by1 = (by + 2).min(img_h);
        *slot = rect_mean(integ, iw, x0, by0, x0 + grid_w, by1);
    }
    let mut h_inners = [0.0f64; FAVOURS_ROWS];
    for (row, slot) in h_inners.iter_mut().enumerate() {
        let iy0 = y0 + row * cell + cell / 4;
        let iy1 = y0 + row * cell + (cell * 3) / 4;
        *slot = rect_mean(integ, iw, x0, iy0, x0 + grid_w, iy1);
    }

    // Use median cell interior (robust against bright occupied item icons!) as baseline.
    let mut all_inners: Vec<f64> = v_inners.iter().chain(h_inners.iter()).copied().collect();
    all_inners.sort_by(|a, b| a.total_cmp(b));
    let med_inner = all_inners[all_inners.len() / 2];

    let wall_contrast = |w: f64| -> f64 { ((w - med_inner) / (w + med_inner + 1.0)).clamp(-1.0, 1.0) };

    // Anchor all 4 outer walls: if shifted by even 1 cell, at least one outer wall lands on
    // blank panel/background and collapses to <= 0.0!
    let left_wall = wall_contrast(v_walls[0]);
    let right_wall = wall_contrast(v_walls[FAVOURS_COLS]);
    let top_wall = wall_contrast(h_walls[0]);
    let bottom_wall = wall_contrast(h_walls[FAVOURS_ROWS]);
    let min_outer_wall = left_wall.min(right_wall).min(top_wall).min(bottom_wall);
    if min_outer_wall <= 0.05 {
        return -1.0;
    }

    let mean_wall_c: f64 = v_walls
        .iter()
        .chain(h_walls.iter())
        .map(|&w| wall_contrast(w))
        .sum::<f64>()
        / (FAVOURS_COLS + FAVOURS_ROWS + 2) as f64;

    (0.55 * mean_wall_c + 0.45 * min_outer_wall).clamp(-1.0, 1.0)
}

fn evaluate_coarse_candidate(
    integ: &[u64],
    img_w: usize,
    img_h: usize,
    x0: usize,
    y0: usize,
    cell: usize,
    coarse_tol: usize,
) -> Option<(f64, f64, f64)> {
    let grid_w = FAVOURS_COLS * cell;
    let grid_h = FAVOURS_ROWS * cell;
    if x0 + grid_w > img_w || y0 + grid_h > img_h {
        return None;
    }
    let strip_ncc = score_strip_48x6_comb(integ, img_w, img_h, x0, y0, grid_w, grid_h)?;
    if strip_ncc <= 0.15 {
        return None;
    }
    let row_ncc = score_vertical_row_comb(integ, img_w, img_h, x0, y0, grid_w, grid_h)?;
    if row_ncc <= 0.15 {
        return None;
    }
    // Coarse outer-border band check (wide enough to tolerate coarse_step_px / 2 offset)
    let iw = img_w + 1;
    let half = coarse_tol.max(2);
    let left = rect_mean(
        integ,
        iw,
        x0.saturating_sub(half),
        y0,
        (x0 + half + 1).min(img_w),
        y0 + grid_h,
    );
    let right = rect_mean(
        integ,
        iw,
        (x0 + grid_w).saturating_sub(half),
        y0,
        (x0 + grid_w + half + 1).min(img_w),
        y0 + grid_h,
    );
    let top = rect_mean(
        integ,
        iw,
        x0,
        y0.saturating_sub(half),
        x0 + grid_w,
        (y0 + half + 1).min(img_h),
    );
    let bottom = rect_mean(
        integ,
        iw,
        x0,
        (y0 + grid_h).saturating_sub(half),
        x0 + grid_w,
        (y0 + grid_h + half + 1).min(img_h),
    );
    let interior = rect_mean(
        integ,
        iw,
        x0 + cell / 4,
        y0 + cell / 4,
        x0 + grid_w - cell / 4,
        y0 + grid_h - cell / 4,
    );
    let min_outer = left.min(right).min(top).min(bottom);
    let outer_bonus = ((min_outer - interior) / (min_outer + interior + 1.0)).clamp(-0.5, 1.0);
    let score = 0.35 * strip_ncc + 0.30 * row_ncc + 0.35 * outer_bonus;
    Some((score, strip_ncc, row_ncc))
}

fn evaluate_fine_candidate(
    integ: &[u64],
    img_w: usize,
    img_h: usize,
    x0: usize,
    y0: usize,
    cell: usize,
) -> Option<(f64, f64, f64)> {
    let grid_w = FAVOURS_COLS * cell;
    let grid_h = FAVOURS_ROWS * cell;
    if x0 + grid_w > img_w || y0 + grid_h > img_h {
        return None;
    }
    let strip_ncc = score_strip_48x6_comb(integ, img_w, img_h, x0, y0, grid_w, grid_h)?;
    if strip_ncc <= 0.15 {
        return None;
    }
    let row_ncc = score_vertical_row_comb(integ, img_w, img_h, x0, y0, grid_w, grid_h)?;
    if row_ncc <= 0.15 {
        return None;
    }
    let edge_contrast = score_exact_divider_alignment(integ, img_w, img_h, x0, y0, cell);
    if edge_contrast <= 0.05 {
        return None;
    }
    let combined = (0.45 * strip_ncc + 0.35 * row_ncc + 0.20 * (edge_contrast * 1.5).min(1.0))
        .clamp(0.0, 1.0);
    Some((combined, strip_ncc, row_ncc))
}

fn classify_cell_occupied(frame: &ImageBgr, bounds: PixelBox) -> (bool, f64) {
    let inset = 4;
    let r = Rect::new(
        bounds.x + inset,
        bounds.y + inset,
        (bounds.width - inset * 2).max(1),
        (bounds.height - inset * 2).max(1),
    )
    .intersect(frame.bounds());
    if r.is_empty() {
        return (false, 0.0);
    }

    let mut total = 0usize;
    let mut ground_hits = 0usize;
    let mut bright_hits = 0usize;
    let ring = 5i32;

    for y in r.y..r.bottom() {
        let in_y_ring = (y - r.y) < ring || (r.bottom() - 1 - y) < ring;
        for x in r.x..r.right() {
            let p = frame.get(x as usize, y as usize);
            let vmax = p[0].max(p[1]).max(p[2]);
            if vmax >= 120 {
                bright_hits += 1;
            }
            if in_y_ring || (x - r.x) < ring || (r.right() - 1 - x) < ring {
                total += 1;
                if ItemGround::is_any(p) {
                    ground_hits += 1;
                }
            }
        }
    }

    let ground_share = if total == 0 {
        0.0
    } else {
        ground_hits as f64 / total as f64
    };
    let area = (r.width * r.height).max(1) as f64;
    let bright_share = bright_hits as f64 / area;
    let occupied = ground_share >= 0.25 || bright_share >= 0.08;
    (occupied, ground_share)
}

/// Detect the 12×10 Ritual Favours item grid on a manually captured PoE2 frame.
///
/// Works on SDR and HDR captures without requiring prior HDR calibration.
/// Returns `None` if no Ritual Favours grid is visible in the frame.
pub fn detect_ritual_favours_grid(frame: &ImageBgr) -> Option<RitualFavoursGrid> {
    detect_ritual_favours_grid_with_config(frame, FavoursDetectConfig::default())
}

/// Detect the 12×10 Ritual Favours grid with explicit search bounds and thresholds.
pub fn detect_ritual_favours_grid_with_config(
    frame: &ImageBgr,
    cfg: FavoursDetectConfig,
) -> Option<RitualFavoursGrid> {
    if frame.width < FAVOURS_COLS * cfg.min_cell_px
        || frame.height < FAVOURS_ROWS * cfg.min_cell_px
    {
        return None;
    }

    let view = GameView::new(frame.width as i32, frame.height as i32);
    let norm = view.normalize(frame);
    let img_w = norm.width;
    let img_h = norm.height;
    let gray = cvt_bgr_to_gray(&norm);
    let integ = integral_gray(&gray);

    let x_min = ((img_w as f64) * cfg.search_x_frac.0).floor().max(0.0) as usize;
    let x_max_raw = ((img_w as f64) * cfg.search_x_frac.1).ceil() as usize;
    let y_min = ((img_h as f64) * cfg.search_y_frac.0).floor().max(0.0) as usize;
    let y_max_raw = ((img_h as f64) * cfg.search_y_frac.1).ceil() as usize;

    let step_xy = cfg.coarse_step_px.max(1);
    let step_cell = cfg.cell_step_px.max(1);

    // Phase 1: Coarse scan collecting top spatially distinct peaks over (cell_size, x0, y0)
    let mut coarse_peaks: Vec<(f64, usize, usize, usize)> = Vec::new();
    let coarse_tol = (step_xy / 2).max(2);
    let mut cell = cfg.min_cell_px;
    while cell <= cfg.max_cell_px {
        let grid_w = FAVOURS_COLS * cell;
        let grid_h = FAVOURS_ROWS * cell;
        if grid_w >= img_w || grid_h >= img_h {
            break;
        }
        let x_hi = x_max_raw.min(img_w - grid_w);
        let y_hi = y_max_raw.min(img_h - grid_h);
        if x_min <= x_hi && y_min <= y_hi {
            let mut y0 = y_min;
            while y0 <= y_hi {
                let mut x0 = x_min;
                while x0 <= x_hi {
                    if let Some((score, _, _)) =
                        evaluate_coarse_candidate(&integ, img_w, img_h, x0, y0, cell, coarse_tol)
                        && score >= 0.20
                    {
                        coarse_peaks.push((score, x0, y0, cell));
                    }
                    x0 += step_xy;
                }
                y0 += step_xy;
            }
        }
        cell += step_cell;
    }

    if coarse_peaks.is_empty() {
        return None;
    }
    coarse_peaks.sort_by(|a, b| b.0.total_cmp(&a.0));

    // Keep up to 12 spatially distinct peaks (non-maximum suppression radius = 24px) so
    // any 1-cell shifted alias can never crowd out the true 12x10 grid origin.
    let mut seeds: Vec<(usize, usize, usize)> = Vec::new();
    for &(_, px, py, pcell) in &coarse_peaks {
        let near_existing = seeds.iter().any(|&(sx, sy, sc)| {
            px.abs_diff(sx) <= 24 && py.abs_diff(sy) <= 24 && pcell.abs_diff(sc) <= 4
        });
        if !near_existing {
            seeds.push((px, py, pcell));
            if seeds.len() >= 12 {
                break;
            }
        }
    }

    // Phase 2: 1px fine alignment with strict 4-outer-wall anchoring around each distinct seed
    let mut best_fine: Option<(f64, usize, usize, usize, f64, f64)> = None;
    for (cx, cy, c_cell) in seeds {
        let cell_lo = c_cell.saturating_sub(step_cell + 1).max(cfg.min_cell_px);
        let cell_hi = (c_cell + step_cell + 1).min(cfg.max_cell_px);
        for fine_cell in cell_lo..=cell_hi {
            let grid_w = FAVOURS_COLS * fine_cell;
            let grid_h = FAVOURS_ROWS * fine_cell;
            if grid_w > img_w || grid_h > img_h {
                continue;
            }
            let fx_lo = cx.saturating_sub(step_xy);
            let fx_hi = (cx + step_xy).min(img_w - grid_w);
            let fy_lo = cy.saturating_sub(step_xy);
            let fy_hi = (cy + step_xy).min(img_h - grid_h);
            for fy in fy_lo..=fy_hi {
                for fx in fx_lo..=fx_hi {
                    if let Some((score, s_ncc, r_ncc)) =
                        evaluate_fine_candidate(&integ, img_w, img_h, fx, fy, fine_cell)
                        && best_fine.is_none_or(|b| score > b.0)
                    {
                        best_fine = Some((score, fx, fy, fine_cell, s_ncc, r_ncc));
                    }
                }
            }
        }
    }

    let (confidence, bx, by, best_cell, strip_ncc, row_ncc) = best_fine?;
    if confidence < cfg.min_confidence {
        return None;
    }

    let grid_w = FAVOURS_COLS * best_cell;
    let grid_h = FAVOURS_ROWS * best_cell;
    let grid_box = PixelBox::new(bx as i32, by as i32, grid_w as i32, grid_h as i32);
    let hdr_gain = estimate_hdr_gain(&norm, Some(grid_box.to_rect())).map(|e| e.gain);

    let mut cells = Vec::with_capacity(FAVOURS_COLS * FAVOURS_ROWS);
    for row in 0..FAVOURS_ROWS {
        for col in 0..FAVOURS_COLS {
            let bounds = PixelBox::new(
                (bx + col * best_cell) as i32,
                (by + row * best_cell) as i32,
                best_cell as i32,
                best_cell as i32,
            );
            let (occupied, ground_share) = classify_cell_occupied(&norm, bounds);
            cells.push(FavoursCell {
                col,
                row,
                bounds,
                occupied,
                ground_share,
            });
        }
    }

    Some(RitualFavoursGrid {
        grid_box,
        cols: FAVOURS_COLS,
        rows: FAVOURS_ROWS,
        cell_width: best_cell as f64,
        cell_height: best_cell as f64,
        confidence,
        strip_ncc,
        row_ncc,
        hdr_gain,
        cells,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_cv::{DEFAULT_NAVY_REF_BGR, apply_gain};

    /// Render a synthetic 1440p PoE2 frame containing a 12×10 Ritual Favours grid at `(gx, gy)`
    /// with `cell` px square cells and optional occupied item icons.
    fn make_synthetic_favours_frame(
        gx: usize,
        gy: usize,
        cell: usize,
        occupied_cells: &[(usize, usize)],
    ) -> ImageBgr {
        let mut img = ImageBgr::new(2560, 1440, [14, 16, 18]);
        let grid_w = FAVOURS_COLS * cell;
        let grid_h = FAVOURS_ROWS * cell;

        // Subtle outer UI panel frame
        let px0 = gx.saturating_sub(24);
        let py0 = gy.saturating_sub(60);
        let px1 = (gx + grid_w + 24).min(2560);
        let py1 = (gy + grid_h + 48).min(1440);
        for y in py0..py1 {
            for x in px0..px1 {
                img.set(x, y, [22, 24, 28]);
            }
        }

        // Fill dark cell interiors
        for y in gy..(gy + grid_h) {
            for x in gx..(gx + grid_w) {
                img.set(x, y, [18, 15, 13]);
            }
        }

        // Paint occupied cells with PoE2 navy item-cell ground + golden icon center
        for &(col, row) in occupied_cells {
            let cx = gx + col * cell;
            let cy = gy + row * cell;
            for dy in 3..(cell - 3) {
                for dx in 3..(cell - 3) {
                    img.set(cx + dx, cy + dy, DEFAULT_NAVY_REF_BGR);
                }
            }
            for dy in (cell / 4)..((cell * 3) / 4) {
                for dx in (cell / 4)..((cell * 3) / 4) {
                    img.set(cx + dx, cy + dy, [75, 170, 220]);
                }
            }
        }

        // Draw crisp 3px cell borders/dividers (13 vertical lines, 11 horizontal lines)
        let border_bgr = [68, 72, 82];
        for col in 0..=FAVOURS_COLS {
            let bx = gx + col * cell;
            for t in 0..3usize {
                let x = (bx + t).saturating_sub(1).min(2559);
                for y in gy..=(gy + grid_h).min(1439) {
                    img.set(x, y, border_bgr);
                }
            }
        }
        for row in 0..=FAVOURS_ROWS {
            let by = gy + row * cell;
            for t in 0..3usize {
                let y = (by + t).saturating_sub(1).min(1439);
                for x in gx..=(gx + grid_w).min(2559) {
                    img.set(x, y, border_bgr);
                }
            }
        }

        img
    }

    #[test]
    fn detects_ritual_favours_grid_across_sdr_bright_hdr_and_dim_hdr() {
        let occupied = [(0, 0), (1, 0), (5, 4), (11, 9)];
        let sdr = make_synthetic_favours_frame(148, 286, 68, &occupied);

        for (label, gain) in [("SDR 1.0x", 1.0f32), ("HDR 2.3x", 2.3), ("Dim HDR 0.45x", 0.45)] {
            let frame = apply_gain(&sdr, gain);
            let det = detect_ritual_favours_grid(&frame)
                .unwrap_or_else(|| panic!("expected detection for {label}"));

            assert_eq!(det.cols, 12);
            assert_eq!(det.rows, 10);
            assert_eq!(det.cells.len(), 120);
            assert!(
                (det.grid_box.x - 148).abs() <= 3 && (det.grid_box.y - 286).abs() <= 3,
                "{label}: grid origin off: {:?}",
                det.grid_box
            );
            assert!(
                (det.cell_width - 68.0).abs() <= 1.0,
                "{label}: cell size off: {}",
                det.cell_width
            );
            assert!(
                det.confidence >= 0.65,
                "{label}: low confidence {:.3} (strip={:.3}, row={:.3})",
                det.confidence,
                det.strip_ncc,
                det.row_ncc
            );
            assert_eq!(
                det.occupied_count(),
                occupied.len(),
                "{label}: occupied count mismatch"
            );
            for &(c, r) in &occupied {
                assert!(
                    det.cells[r * 12 + c].occupied,
                    "{label}: expected cell ({c},{r}) occupied"
                );
            }
        }
    }

    #[test]
    fn rejects_blank_and_non_grid_frames() {
        let flat = ImageBgr::new(2560, 1440, [20, 20, 20]);
        assert!(detect_ritual_favours_grid(&flat).is_none());

        // Smooth horizontal gradient (no 12x10 periodic divider comb)
        let mut grad = ImageBgr::new(2560, 1440, [0, 0, 0]);
        for y in 0..1440 {
            for x in 0..2560 {
                let v = ((x * 255) / 2560) as u8;
                grad.set(x, y, [v, v, v]);
            }
        }
        assert!(detect_ritual_favours_grid(&grad).is_none());
    }
}
