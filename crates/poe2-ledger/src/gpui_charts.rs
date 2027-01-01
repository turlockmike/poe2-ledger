//! GPU-accelerated vector chart & ornament widgets for the native GPUI Companion UI:
//! - Monotone Fritsch-Carlson cubic spline + vertical gold gradient area chart
//! - 2π-exact annular Donut ring chart with hover expansion & hit-testing
//! - PoE2 Baroque double-scrollwork corner filigree ornaments
//! - GPU-clipped Split-Compare diagnostic screenshot canvas

#![cfg(windows)]

use crate::gpui_primitives::FONT_UI;
use crate::theme_presets::{fmt_axis_div, fmt_comma_int, fmt_div};
use gpui::{
    AnyElement, Bounds, ContentMask, Corners, Font, FontFeatures, FontStyle, FontWeight, Image,
    ObjectFit, PathBuilder, Pixels, Point, SharedString, TextRun, Window, canvas, fill,
    linear_color_stop, linear_gradient, point, prelude::*, px, rgb, rgba, size,
};
use std::cell::Cell;
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::rc::Rc;
use std::sync::Arc;

const GOLD: u32 = 0xc8aa6e;
const GOLD_HI: u32 = 0xf0d79e;
const FILIGREE_GOLD: u32 = 0xc6a566;
const MUTED: u32 = 0x93897a;
const DONUT_SEP: u32 = 0x13110e;

#[inline]
fn pf(p: Pixels) -> f32 {
    f32::from(p)
}

// ----------------------------------------------------------------------------- Pure Chart Math

/// Choose a clean human-readable tick step (1, 2, 2.5, 5, 10 × 10^n) for 0-anchored Y axes.
pub fn nice_tick_step(max_val: f64, target_ticks: usize) -> f64 {
    let max_v = max_val.max(1e-6);
    let ticks = target_ticks.max(1) as f64;
    let rough = max_v / ticks;
    let pow10 = 10f64.powf(rough.log10().floor());
    let norm = rough / pow10;
    let nice = if norm <= 1.0 {
        1.0
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 2.5 {
        2.5
    } else if norm <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * pow10
}

/// Compute 0-anchored Y-axis tick values covering `[0, max_val]`.
pub fn compute_y_ticks(max_val: f64) -> (Vec<f64>, f64) {
    let safe_max = max_val.max(1.0);
    let step = nice_tick_step(safe_max, 3);
    let top = (safe_max / step).ceil().max(1.0) * step;
    let mut ticks = Vec::new();
    let mut v = 0.0;
    while v <= top + step * 0.001 && ticks.len() < 12 {
        ticks.push(v);
        v += step;
    }
    (ticks, top)
}

fn nice_step_125(rough: f64) -> f64 {
    let r = rough.max(1e-6);
    let pow10 = 10f64.powf(r.log10().floor());
    let norm = r / pow10;
    let nice = if norm <= 1.0 {
        1.0
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * pow10
}

fn next_nice_step_125(step: f64) -> f64 {
    let s = step.max(1e-6);
    let pow10 = 10f64.powf(s.log10().floor());
    let norm = s / pow10;
    let next = if norm < 1.5 {
        2.0
    } else if norm < 3.5 {
        5.0
    } else {
        10.0
    };
    next * pow10
}

/// Compute auto-ranged Y-axis ticks `(ticks, y_min, y_max)` for `[min_val, max_val]`.
///
/// Auto-ranges around `[min_val, max_val]` with ~15% breathing padding on top and bottom so real
/// portfolio swings (e.g. `-208 div` on a `2,320 div` stash) show clear visual shape instead of
/// flattening against a 0-anchored axis. Falls back cleanly to `[0.0, y_max]` when `min_val` is
/// already near zero (`min_val < max_val * 0.25`) or the series is flat (`max_val - min_val < 1e-6`).
pub fn compute_auto_y_ticks(min_val: f64, max_val: f64) -> (Vec<f64>, f64, f64) {
    let lo = min_val.min(max_val).max(0.0);
    let hi = max_val.max(min_val).max(0.0);
    let span = hi - lo;
    if hi <= 1e-6 || span < 1e-6 || lo < hi * 0.25 {
        let (ticks, y_top) = compute_y_ticks(hi);
        return (ticks, 0.0, y_top);
    }

    let pad = span * 0.15;
    let padded_lo = (lo - pad).max(0.0);
    let padded_hi = hi + pad;
    let padded_span = (padded_hi - padded_lo).max(1e-6);

    let mut step = nice_step_125(padded_span / 2.5);
    let mut y_min = (padded_lo / step).floor() * step;
    let mut y_max = (padded_hi / step).ceil() * step;

    while ((y_max - y_min) / step).round() as usize > 4 {
        step = next_nice_step_125(step);
        y_min = (padded_lo / step).floor() * step;
        y_max = (padded_hi / step).ceil() * step;
    }

    let mut ticks = Vec::new();
    let mut v = y_min;
    while v <= y_max + step * 0.001 && ticks.len() < 8 {
        ticks.push(v);
        v += step;
    }
    (ticks, y_min, y_max)
}

/// Format an auto-ranged Y-axis tick cleanly (`2.1K`, `2.4K`, or `2,320` when zoomed in `< 100` step).
pub fn format_auto_y_tick(v: f64, step: f64) -> String {
    if v.abs() >= 1000.0 && step < 100.0 - 1e-6 {
        fmt_comma_int(v.round() as i64)
    } else {
        fmt_axis_div(v)
    }
}

/// Fritsch-Carlson monotone cubic tangents (zero overshoot/undershoot on plateaus or steps).
pub fn monotone_cubic_tangents(pts: &[(f32, f32)]) -> Vec<f32> {
    let n = pts.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![0.0];
    }
    let mut d = vec![0.0f32; n - 1];
    for i in 0..(n - 1) {
        let dx = (pts[i + 1].0 - pts[i].0).max(1e-4);
        d[i] = (pts[i + 1].1 - pts[i].1) / dx;
    }
    let mut m = vec![0.0f32; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for i in 1..(n - 1) {
        if d[i - 1] * d[i] <= 0.0 {
            m[i] = 0.0;
        } else {
            m[i] = 0.5 * (d[i - 1] + d[i]);
        }
    }
    for i in 0..(n - 1) {
        if d[i].abs() < 1e-6 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let a = m[i] / d[i];
            let b = m[i + 1] / d[i];
            let s = a * a + b * b;
            if s > 9.0 {
                let t = 3.0 / s.sqrt();
                m[i] = t * a * d[i];
                m[i + 1] = t * b * d[i];
            }
        }
    }
    m
}

fn shape_axis_label(window: &mut Window, text: &str, color: u32, size_px: f32) -> gpui::ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: Font {
            family: SharedString::from(FONT_UI),
            features: FontFeatures::default(),
            fallbacks: None,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        },
        color: rgb(color).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(SharedString::from(text.to_string()), px(size_px), &[run], None)
}

fn build_circle_path(cx: f32, cy: f32, r: f32, segs: usize) -> Option<gpui::Path<Pixels>> {
    let mut b = PathBuilder::fill();
    for i in 0..segs {
        let a = TAU * (i as f32 / segs as f32);
        let p = point(px(cx + r * a.cos()), px(cy + r * a.sin()));
        if i == 0 {
            b.move_to(p);
        } else {
            b.line_to(p);
        }
    }
    b.close();
    b.build().ok()
}

// ----------------------------------------------------------------------------- Spline Area Chart

#[derive(Debug, Clone)]
pub struct SplinePoint {
    pub x_norm: f32,
    pub value: f64,
    pub label: String,
}

/// Build up to 5 evenly time-spaced X-axis tick `(x_norm, label)` pairs (never colliding by cluster).
pub fn build_uniform_x_ticks(
    t0_ms: i64,
    t1_ms: i64,
    fmt: &str,
    count: usize,
) -> Vec<(f32, String)> {
    use chrono::{Local, TimeZone};
    let n = count.max(2);
    if t1_ms <= t0_ms {
        let lbl = chrono::Utc
            .timestamp_millis_opt(t0_ms)
            .single()
            .map(|dt| dt.with_timezone(&Local).format(fmt).to_string())
            .unwrap_or_default();
        return vec![(0.5, lbl)];
    }
    let span = (t1_ms - t0_ms) as f64;
    (0..n)
        .map(|i| {
            let frac = i as f32 / (n - 1) as f32;
            let ts = t0_ms + (span * frac as f64).round() as i64;
            let lbl = chrono::Utc
                .timestamp_millis_opt(ts)
                .single()
                .map(|dt| dt.with_timezone(&Local).format(fmt).to_string())
                .unwrap_or_default();
            (frac, lbl)
        })
        .collect()
}

/// Resolve nearest spline point index from a mouse X position inside the chart bounds.
pub fn spline_hit_index(mouse_x: Pixels, bounds: Bounds<Pixels>, pts: &[SplinePoint]) -> Option<usize> {
    if pts.is_empty() || pf(bounds.size.width) <= 60.0 {
        return None;
    }
    let pad_l = 48.0f32;
    let pad_r = 14.0f32;
    let plot_w = (pf(bounds.size.width) - pad_l - pad_r).max(1.0);
    let rel_x = ((pf(mouse_x) - pf(bounds.origin.x) - pad_l) / plot_w).clamp(0.0, 1.0);

    let mut best_i = 0usize;
    let mut best_dist = f32::INFINITY;
    for (i, pt) in pts.iter().enumerate() {
        let dist = (pt.x_norm - rel_x).abs();
        if dist < best_dist {
            best_dist = dist;
            best_i = i;
        }
    }
    Some(best_i)
}

/// GPU-accelerated monotone cubic spline + vertical gold gradient area chart.
#[allow(dead_code)]
pub fn render_spline_area_chart(
    points: Vec<SplinePoint>,
    x_ticks: Vec<(f32, String)>,
    hover_idx: Option<usize>,
    bounds_out: Rc<Cell<Bounds<Pixels>>>,
) -> AnyElement {
    render_spline_area_chart_with_height(points, x_ticks, hover_idx, bounds_out, 222.0)
}

/// GPU-accelerated monotone cubic spline + vertical gold gradient area chart with custom height.
pub fn render_spline_area_chart_with_height(
    points: Vec<SplinePoint>,
    x_ticks: Vec<(f32, String)>,
    hover_idx: Option<usize>,
    bounds_out: Rc<Cell<Bounds<Pixels>>>,
    height_px: f32,
) -> AnyElement {
    canvas(
        move |bounds, _window, _cx| {
            bounds_out.set(bounds);
            bounds
        },
        move |bounds, _, window, cx| {
            if points.is_empty() || pf(bounds.size.width) < 80.0 || pf(bounds.size.height) < 60.0 {
                return;
            }
            let pad_l = 48.0f32;
            let pad_r = 12.0f32;
            let (pad_t, pad_b) = if pf(bounds.size.height) <= 112.0 {
                (8.0f32, 20.0f32)
            } else {
                (12.0f32, 26.0f32)
            };
            let left = pf(bounds.origin.x) + pad_l;
            let right = pf(bounds.origin.x) + pf(bounds.size.width) - pad_r;
            let top = pf(bounds.origin.y) + pad_t;
            let bottom = pf(bounds.origin.y) + pf(bounds.size.height) - pad_b;
            let plot_w = (right - left).max(1.0);
            let plot_h = (bottom - top).max(1.0);

            let min_v = points
                .iter()
                .map(|p| p.value)
                .fold(f64::INFINITY, f64::min);
            let max_v = points
                .iter()
                .map(|p| p.value)
                .fold(0.0f64, f64::max)
                .max(1.0);
            let (y_ticks, y_min, y_max) = compute_auto_y_ticks(min_v, max_v);
            let y_span = (y_max - y_min).max(1e-6);
            let tick_step = y_ticks
                .windows(2)
                .next()
                .map(|w| (w[1] - w[0]).abs())
                .unwrap_or(y_span);

            // 1. Horizontal dashed gridlines & Y-axis labels
            for &tv in &y_ticks {
                let frac = ((tv - y_min) / y_span).clamp(0.0, 1.0) as f32;
                let y = bottom - frac * plot_h;
                let is_base = (tv - y_min).abs() < 1e-6;
                let mut line = if is_base {
                    PathBuilder::stroke(px(1.0))
                } else {
                    PathBuilder::stroke(px(1.0)).dash_array(&[px(3.0), px(4.0)])
                };
                line.move_to(point(px(left), px(y)));
                line.line_to(point(px(right), px(y)));
                if let Ok(path) = line.build() {
                    let col = if is_base {
                        rgba(0xffffff12)
                    } else {
                        rgba(0xffffff09)
                    };
                    window.paint_path(path, col);
                }

                let lbl = format_auto_y_tick(tv, tick_step);
                let shaped = shape_axis_label(window, &lbl, MUTED, 10.0);
                let lx = (left - 7.0 - pf(shaped.width)).max(pf(bounds.origin.x) + 2.0);
                let _ = shaped.paint(point(px(lx), px(y - 6.0)), px(12.0), window, cx);
            }

            // 2. X-axis time labels (uniformly spaced in time + strict anti-collision guard)
            let mut prev_right = f32::NEG_INFINITY;
            for (x_norm, lbl) in &x_ticks {
                if lbl.is_empty() {
                    continue;
                }
                let x = left + x_norm.clamp(0.0, 1.0) * plot_w;
                let shaped = shape_axis_label(window, lbl, MUTED, 10.0);
                let w = pf(shaped.width);
                let lx = (x - w * 0.5).clamp(left, (right - w).max(left));
                if lx < prev_right + 14.0 {
                    continue;
                }
                let _ = shaped.paint(point(px(lx), px(bottom + 5.0)), px(12.0), window, cx);
                prev_right = lx + w;
            }

            // 3. Map points to screen coords
            let coords: Vec<(f32, f32)> = points
                .iter()
                .map(|p| {
                    let x = left + p.x_norm * plot_w;
                    let y = bottom - (((p.value - y_min) / y_span).clamp(0.0, 1.0) as f32) * plot_h;
                    (x, y)
                })
                .collect();

            if coords.len() == 1 {
                if let Some(dot) = build_circle_path(coords[0].0, coords[0].1, 4.5, 16) {
                    window.paint_path(dot, rgb(GOLD_HI));
                }
                return;
            }

            // 4. Fritsch-Carlson monotone cubic segments
            let tangents = monotone_cubic_tangents(&coords);
            let mut area = PathBuilder::fill();
            let mut stroke = PathBuilder::stroke(px(2.2));

            area.move_to(point(px(coords[0].0), px(bottom)));
            area.line_to(point(px(coords[0].0), px(coords[0].1)));
            stroke.move_to(point(px(coords[0].0), px(coords[0].1)));

            for i in 0..(coords.len() - 1) {
                let (x0, y0) = coords[i];
                let (x1, y1) = coords[i + 1];
                let dx = x1 - x0;
                let ca = point(px(x0 + dx / 3.0), px((y0 + tangents[i] * dx / 3.0).clamp(top, bottom)));
                let cb = point(
                    px(x1 - dx / 3.0),
                    px((y1 - tangents[i + 1] * dx / 3.0).clamp(top, bottom)),
                );
                let to = point(px(x1), px(y1));
                area.cubic_bezier_to(to, ca, cb);
                stroke.cubic_bezier_to(to, ca, cb);
            }
            if let Some(&(last_x, _)) = coords.last() {
                area.line_to(point(px(last_x), px(bottom)));
            }
            area.close();

            // Paint vertical gold gradient fill under spline
            if let Ok(area_path) = area.build() {
                window.paint_path(
                    area_path,
                    linear_gradient(
                        180.0,
                        linear_color_stop(rgba(0xc8aa6e57), 0.0),
                        linear_color_stop(rgba(0xc8aa6e03), 1.0),
                    ),
                );
            }
            // Paint crisp gold spline curve
            if let Ok(stroke_path) = stroke.build() {
                window.paint_path(stroke_path, rgb(GOLD));
            }

            // 5. Highlight latest point or hovered point
            let focus_i = hover_idx.filter(|&i| i < coords.len()).unwrap_or(coords.len() - 1);
            let (fx, fy) = coords[focus_i];
            if hover_idx.is_some() {
                let mut guide = PathBuilder::stroke(px(1.0)).dash_array(&[px(3.0), px(3.0)]);
                guide.move_to(point(px(fx), px(top)));
                guide.line_to(point(px(fx), px(bottom)));
                if let Ok(gp) = guide.build() {
                    window.paint_path(gp, rgba(0xf0d79e55));
                }
            }
            if let Some(halo) = build_circle_path(fx, fy, 7.5, 18) {
                window.paint_path(halo, rgba(0xc8aa6e38));
            }
            if let Some(dot) = build_circle_path(fx, fy, 3.8, 16) {
                window.paint_path(dot, rgb(GOLD_HI));
            }

            // 6. Floating GPU tooltip anchored near hovered point (zero header layout jump!)
            if let Some(h_idx) = hover_idx
                && let Some(pt) = points.get(h_idx)
            {
                let tt_text = format!("{}  ·  {} d", pt.label, fmt_div(pt.value));
                let shaped = shape_axis_label(window, &tt_text, GOLD_HI, 11.5);
                let bw = pf(shaped.width) + 18.0;
                let bh = 24.0f32;
                let tx = (fx - bw * 0.5).clamp(left, (right - bw).max(left));
                let ty = if fy - bh - 10.0 >= top {
                    fy - bh - 10.0
                } else {
                    (fy + 12.0).min(bottom - bh)
                };
                // Outer gold hairline border + dark obsidian fill
                window.paint_quad(fill(
                    Bounds {
                        origin: point(px(tx - 1.0), px(ty - 1.0)),
                        size: size(px(bw + 2.0), px(bh + 2.0)),
                    },
                    rgba(0x665236ee),
                ));
                window.paint_quad(fill(
                    Bounds {
                        origin: point(px(tx), px(ty)),
                        size: size(px(bw), px(bh)),
                    },
                    rgba(0x0f0d0af5),
                ));
                let _ = shaped.paint(point(px(tx + 9.0), px(ty + 5.0)), px(14.0), window, cx);
            }
        },
    )
    .w_full()
    .h(px(height_px))
    .into_any_element()
}

// ----------------------------------------------------------------------------- Donut Ring Chart

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct DonutSlice {
    pub name: String,
    pub value: f64,
    pub pct: f64,
    pub color: u32,
    pub start_rad: f32,
    pub end_rad: f32,
}

/// Build `2π`-exact clockwise slices starting at 12 o'clock (`-π/2`), filtering out `<= 0` tabs.
#[allow(dead_code)]
pub fn build_donut_slices(entries: &[(String, f64, u32)]) -> Vec<DonutSlice> {
    let positive: Vec<&(String, f64, u32)> = entries.iter().filter(|(_, v, _)| *v > 1e-6).collect();
    let total: f64 = positive.iter().map(|(_, v, _)| *v).sum();
    if total <= 0.0 {
        return Vec::new();
    }
    let mut angle = -FRAC_PI_2;
    let mut out = Vec::with_capacity(positive.len());
    for (idx, (name, val, col)) in positive.iter().enumerate() {
        let frac = (*val / total) as f32;
        let end = if idx + 1 == positive.len() {
            -FRAC_PI_2 + TAU
        } else {
            angle + frac * TAU
        };
        out.push(DonutSlice {
            name: name.clone(),
            value: *val,
            pct: (*val / total) * 100.0,
            color: *col,
            start_rad: angle,
            end_rad: end,
        });
        angle = end;
    }
    out
}

/// Hit-test a mouse position against the Donut ring (`r_in = 52`, `r_out = 102`).
#[allow(dead_code)]
pub fn donut_hit_slice(
    mouse_pos: Point<Pixels>,
    bounds: Bounds<Pixels>,
    slices: &[DonutSlice],
) -> Option<String> {
    if slices.is_empty() {
        return None;
    }
    let cx = pf(bounds.origin.x) + pf(bounds.size.width) * 0.5;
    let cy = pf(bounds.origin.y) + pf(bounds.size.height) * 0.5;
    let dx = pf(mouse_pos.x) - cx;
    let dy = pf(mouse_pos.y) - cy;
    let dist = (dx * dx + dy * dy).sqrt();
    let max_r = (pf(bounds.size.width).min(pf(bounds.size.height)) * 0.5 - 6.0).max(20.0);
    let r_in = max_r * 0.54;
    if dist < r_in || dist > max_r + 6.0 {
        return None;
    }
    let mut ang = dy.atan2(dx);
    if ang < -FRAC_PI_2 {
        ang += TAU;
    }
    for s in slices {
        if ang >= s.start_rad && ang <= s.end_rad {
            return Some(s.name.clone());
        }
    }
    slices.last().map(|s| s.name.clone())
}

fn build_annulus_path(
    cx: f32,
    cy: f32,
    r_in: f32,
    r_out: f32,
    a0: f32,
    a1: f32,
) -> Option<gpui::Path<Pixels>> {
    let sweep = (a1 - a0).max(0.0);
    if sweep < 1e-4 {
        return None;
    }
    let steps = ((sweep / (PI / 36.0)).ceil() as usize).clamp(4, 96);
    let mut b = PathBuilder::fill();
    for i in 0..=steps {
        let a = a0 + sweep * (i as f32 / steps as f32);
        let p = point(px(cx + r_out * a.cos()), px(cy + r_out * a.sin()));
        if i == 0 {
            b.move_to(p);
        } else {
            b.line_to(p);
        }
    }
    for i in (0..=steps).rev() {
        let a = a0 + sweep * (i as f32 / steps as f32);
        let p = point(px(cx + r_in * a.cos()), px(cy + r_in * a.sin()));
        b.line_to(p);
    }
    b.close();
    b.build().ok()
}

/// GPU-accelerated annular Donut ring chart with hover lift and dim-unselected states.
#[allow(dead_code)]
pub fn render_donut_ring_chart(
    slices: Vec<DonutSlice>,
    selected_tab: Option<String>,
    hovered_tab: Option<String>,
    bounds_out: Rc<Cell<Bounds<Pixels>>>,
) -> AnyElement {
    canvas(
        move |bounds, _window, _cx| {
            bounds_out.set(bounds);
            bounds
        },
        move |bounds, _, window, _cx| {
            let cx = pf(bounds.origin.x) + pf(bounds.size.width) * 0.5;
            let cy = pf(bounds.origin.y) + pf(bounds.size.height) * 0.5;
            let r_outer_base =
                (pf(bounds.size.width).min(pf(bounds.size.height)) * 0.5 - 8.0).max(24.0);
            let r_in = r_outer_base * 0.55;

            if slices.is_empty() {
                // Empty recessed ring
                if let Some(p1) = build_annulus_path(cx, cy, r_in, r_outer_base, -FRAC_PI_2, FRAC_PI_2) {
                    window.paint_path(p1, rgb(0x1e1914));
                }
                if let Some(p2) = build_annulus_path(cx, cy, r_in, r_outer_base, FRAC_PI_2, -FRAC_PI_2 + TAU) {
                    window.paint_path(p2, rgb(0x1e1914));
                }
                return;
            }

            let multi = slices.len() > 1;
            let gap_rad = if multi { 2.4 / r_outer_base } else { 0.0 };

            for s in &slices {
                let is_active = selected_tab.as_deref() == Some(s.name.as_str())
                    || hovered_tab.as_deref() == Some(s.name.as_str());
                let is_dimmed = selected_tab.is_some() && !is_active;
                let r_out = if is_active {
                    r_outer_base + 4.5
                } else {
                    r_outer_base
                };

                let col_rgba = if is_dimmed {
                    rgba((s.color << 8) | 0x5c)
                } else {
                    rgba((s.color << 8) | 0xff)
                };

                if !multi {
                    // Single 100% slice split into two π-radian halves to avoid self-intersection
                    if let Some(p1) = build_annulus_path(cx, cy, r_in, r_out, -FRAC_PI_2, FRAC_PI_2) {
                        window.paint_path(p1, col_rgba);
                    }
                    if let Some(p2) =
                        build_annulus_path(cx, cy, r_in, r_out, FRAC_PI_2, -FRAC_PI_2 + TAU)
                    {
                        window.paint_path(p2, col_rgba);
                    }
                } else {
                    let half_gap = (gap_rad * 0.5).min((s.end_rad - s.start_rad) * 0.25);
                    if let Some(p) = build_annulus_path(
                        cx,
                        cy,
                        r_in,
                        r_out,
                        s.start_rad + half_gap,
                        s.end_rad - half_gap,
                    ) {
                        window.paint_path(p, col_rgba);
                    }
                }
            }

            // Crisp dark inner rim for depth
            if let Some(inner_rim) = build_circle_path(cx, cy, r_in - 0.5, 48) {
                window.paint_path(inner_rim, rgb(DONUT_SEP));
            }

            // Inline % labels on slices >= 7%
            let r_mid = (r_in + r_outer_base) * 0.5;
            for s in &slices {
                if s.pct < 7.0 {
                    continue;
                }
                let mid_a = (s.start_rad + s.end_rad) * 0.5;
                let lx = cx + r_mid * mid_a.cos();
                let ly = cy + r_mid * mid_a.sin();
                let lbl = format!("{:.0}%", s.pct);
                let shadow = shape_axis_label(window, &lbl, 0x090806, 10.5);
                let fg = shape_axis_label(window, &lbl, 0xf6f0e3, 10.5);
                let w = pf(fg.width);
                let _ = shadow.paint(point(px(lx - w * 0.5 + 1.0), px(ly - 6.0 + 1.0)), px(13.0), window, _cx);
                let _ = fg.paint(point(px(lx - w * 0.5), px(ly - 6.0)), px(13.0), window, _cx);
            }
        },
    )
    .w(px(216.0))
    .h(px(216.0))
    .into_any_element()
}

// ----------------------------------------------------------------------------- Baroque Corner Filigree

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub enum CornerPos {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// GPU-vector Baroque double-scrollwork gold filigree for the 4 corners of the PoE2 Hero Frame.
#[allow(dead_code)]
pub fn render_baroque_corner(pos: CornerPos) -> AnyElement {
    let (flip_x, flip_y) = match pos {
        CornerPos::TopLeft => (false, false),
        CornerPos::TopRight => (true, false),
        CornerPos::BottomLeft => (false, true),
        CornerPos::BottomRight => (true, true),
    };

    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window, _| {
            let sx = pf(bounds.size.width) / 40.0;
            let sy = pf(bounds.size.height) / 40.0;
            let ox = pf(bounds.origin.x);
            let oy = pf(bounds.origin.y);
            let pt = |x: f32, y: f32| -> Point<Pixels> {
                let lx = if flip_x { 40.0 - x } else { x };
                let ly = if flip_y { 40.0 - y } else { y };
                point(px(ox + lx * sx), px(oy + ly * sy))
            };

            // Outer gilded elbow
            let mut outer = PathBuilder::stroke(px(1.4));
            outer.move_to(pt(2.0, 29.0));
            outer.line_to(pt(2.0, 8.0));
            outer.curve_to(pt(8.0, 2.0), pt(2.0, 2.0));
            outer.line_to(pt(29.0, 2.0));
            if let Ok(p) = outer.build() {
                window.paint_path(p, rgb(FILIGREE_GOLD));
            }

            // Inner parallel elbow
            let mut inner = PathBuilder::stroke(px(1.1));
            inner.move_to(pt(6.0, 22.0));
            inner.line_to(pt(6.0, 11.0));
            inner.curve_to(pt(11.0, 6.0), pt(6.0, 6.0));
            inner.line_to(pt(22.0, 6.0));
            if let Ok(p) = inner.build() {
                window.paint_path(p, rgba(0xc6a566bb));
            }

            // Upper scroll curl
            let mut curl1 = PathBuilder::stroke(px(1.2));
            curl1.move_to(pt(2.0, 16.0));
            curl1.cubic_bezier_to(pt(11.0, 7.0), pt(7.5, 16.0), pt(11.0, 12.5));
            curl1.cubic_bezier_to(pt(7.0, 4.4), pt(11.0, 4.5), pt(9.0, 3.2));
            curl1.cubic_bezier_to(pt(7.5, 9.8), pt(5.0, 5.6), pt(5.0, 8.6));
            if let Ok(p) = curl1.build() {
                window.paint_path(p, rgb(FILIGREE_GOLD));
            }

            // Lower symmetric scroll curl
            let mut curl2 = PathBuilder::stroke(px(1.2));
            curl2.move_to(pt(16.0, 2.0));
            curl2.cubic_bezier_to(pt(7.0, 11.0), pt(16.0, 7.5), pt(12.5, 11.0));
            curl2.cubic_bezier_to(pt(4.4, 7.0), pt(4.5, 11.0), pt(3.2, 9.0));
            if let Ok(p) = curl2.build() {
                window.paint_path(p, rgb(FILIGREE_GOLD));
            }

            // Three gilded accent rivets
            for (rx, ry, rad) in [(14.5, 14.5, 1.6), (24.5, 6.0, 1.15), (6.0, 24.5, 1.15)] {
                let c = pt(rx, ry);
                if let Some(dot) = build_circle_path(pf(c.x), pf(c.y), rad * sx, 12) {
                    window.paint_path(dot, rgb(GOLD_HI));
                }
            }
        },
    )
    .w(px(36.0))
    .h(px(36.0))
    .into_any_element()
}

// ----------------------------------------------------------------------------- Split-Compare Canvas

/// GPU-clipped interactive Split-Compare canvas (`Clean Game` on left, `With HUD` on right).
pub fn render_split_compare_canvas(
    hud_img: Arc<Image>,
    raw_img: Arc<Image>,
    split_pct: f32,
    fit_bounds_out: Rc<Cell<Bounds<Pixels>>>,
) -> AnyElement {
    let pct = split_pct.clamp(0.02, 0.98);
    canvas(
        move |bounds, window, cx| {
            let hud_ri = Arc::clone(&hud_img).use_render_image(window, cx);
            let raw_ri = Arc::clone(&raw_img).use_render_image(window, cx);
            if let Some(ref ri) = hud_ri {
                let fit = ObjectFit::Contain.get_bounds(bounds, ri.size(0));
                fit_bounds_out.set(fit);
                (Some(Arc::clone(ri)), raw_ri, fit)
            } else {
                fit_bounds_out.set(bounds);
                (hud_ri, raw_ri, bounds)
            }
        },
        move |_bounds, (hud_ri, raw_ri, fit), window, cx| {
            let Some(hud) = hud_ri else {
                return;
            };
            let _ = window.paint_image(fit, Corners::default(), hud, 0, false);

            let split_x = pf(fit.origin.x) + pf(fit.size.width) * pct;
            if let Some(raw) = raw_ri {
                let left_clip = Bounds {
                    origin: fit.origin,
                    size: size(px((split_x - pf(fit.origin.x)).max(0.0)), fit.size.height),
                };
                window.with_content_mask(Some(ContentMask { bounds: left_clip }), |window| {
                    let _ = window.paint_image(fit, Corners::default(), raw, 0, false);
                });
            }

            // Gold vertical divider line
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(split_x - 1.0), fit.origin.y),
                    size: size(px(2.0), fit.size.height),
                },
                rgb(GOLD),
            ));

            // Circular bronze-gold handle at mid-height
            let mid_y = pf(fit.origin.y) + pf(fit.size.height) * 0.5;
            if let Some(ring) = build_circle_path(split_x, mid_y, 15.0, 24) {
                window.paint_path(ring, rgb(GOLD));
            }
            if let Some(inner) = build_circle_path(split_x, mid_y, 13.0, 24) {
                window.paint_path(inner, rgb(0x1a1510));
            }
            let arrows = shape_axis_label(window, "◂▸", GOLD_HI, 11.0);
            let _ = arrows.paint(
                point(px(split_x - pf(arrows.width) * 0.5), px(mid_y - 7.0)),
                px(14.0),
                window,
                cx,
            );

            // Corner badges ("Clean Game" left, "With HUD" mathematically right-aligned)
            let paint_badge =
                |window: &mut Window,
                 cx: &mut gpui::App,
                 text: &str,
                 right_align: bool,
                 anchor_x: f32,
                 y: f32| {
                    let shaped = shape_axis_label(window, text, GOLD_HI, 11.0);
                    let bw = pf(shaped.width) + 16.0;
                    let x = if right_align { anchor_x - bw } else { anchor_x };
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(px(x), px(y)),
                            size: size(px(bw), px(22.0)),
                        },
                        rgba(0x0c0a08d8),
                    ));
                    let _ = shaped.paint(point(px(x + 8.0), px(y + 4.5)), px(13.0), window, cx);
                };
            paint_badge(
                window,
                cx,
                "Clean Game",
                false,
                pf(fit.origin.x) + 10.0,
                pf(fit.origin.y) + 10.0,
            );
            paint_badge(
                window,
                cx,
                "With HUD",
                true,
                pf(fit.origin.x) + pf(fit.size.width) - 10.0,
                pf(fit.origin.y) + 10.0,
            );
        },
    )
    .w_full()
    .h_full()
    .into_any_element()
}

// ----------------------------------------------------------------------------- Crisp Vector Eye Icon

/// 15×15 GPU-vector eye / slashed-eye icon for the Snapshot Details Mute column.
pub fn render_eye_icon(muted: bool, color: u32) -> AnyElement {
    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window, _| {
            let ox = pf(bounds.origin.x);
            let oy = pf(bounds.origin.y);
            let w = pf(bounds.size.width);
            let h = pf(bounds.size.height);
            let cy = oy + h * 0.5;
            let cx = ox + w * 0.5;

            // Upper & lower almond eyelid arcs
            let mut lid = PathBuilder::stroke(px(1.25));
            lid.move_to(point(px(ox + 1.5), px(cy)));
            lid.curve_to(point(px(ox + w - 1.5), px(cy)), point(px(cx), px(oy + 1.0)));
            lid.curve_to(point(px(ox + 1.5), px(cy)), point(px(cx), px(oy + h - 1.0)));
            if let Ok(p) = lid.build() {
                window.paint_path(p, rgb(color));
            }
            if let Some(pupil) = build_circle_path(cx, cy, 2.2, 12) {
                window.paint_path(pupil, rgb(color));
            }
            if muted {
                let mut slash = PathBuilder::stroke(px(1.4));
                slash.move_to(point(px(ox + 2.0), px(oy + h - 2.0)));
                slash.line_to(point(px(ox + w - 2.0), px(oy + 2.0)));
                if let Ok(p) = slash.build() {
                    window.paint_path(p, rgb(color));
                }
            }
        },
    )
    .w(px(15.0))
    .h(px(15.0))
    .into_any_element()
}

/// Render a lightweight GPU-accelerated passive tree minimap (all unallocated nodes as faint
/// constellation dots, allocated path edges in warm gold, allocated nodes/notables/keystones lit).
pub fn render_passive_tree_canvas(tree: poe2_core::pob2_bridge::BuildTreePreview) -> AnyElement {
    canvas(
        |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, (), window: &mut Window, _cx| {
            let w = pf(bounds.size.width);
            let h = pf(bounds.size.height);
            if w < 24.0 || h < 24.0 || tree.nodes.is_empty() {
                return;
            }
            let pad = 14.0f32;
            let span_x = (tree.max_x - tree.min_x).max(1.0);
            let span_y = (tree.max_y - tree.min_y).max(1.0);
            let scale = ((w - pad * 2.0) / span_x).min((h - pad * 2.0) / span_y);
            let draw_w = span_x * scale;
            let draw_h = span_y * scale;
            let off_x = pf(bounds.origin.x) + (w - draw_w) * 0.5;
            let off_y = pf(bounds.origin.y) + (h - draw_h) * 0.5;

            let map_pt = |x: f32, y: f32| -> (f32, f32) {
                (off_x + (x - tree.min_x) * scale, off_y + (y - tree.min_y) * scale)
            };

            // 1. Subtle unallocated tree constellation
            for n in &tree.nodes {
                if n.allocated {
                    continue;
                }
                let (sx, sy) = map_pt(n.x, n.y);
                let sz = match n.kind {
                    2 => 3.4,
                    1 => 2.6,
                    _ => 1.6,
                };
                let col = match n.kind {
                    2 => rgba(0x8a755055),
                    1 => rgba(0x6e5e4644),
                    _ => rgba(0x4a403338),
                };
                window.paint_quad(
                    fill(
                        Bounds {
                            origin: point(px(sx - sz * 0.5), px(sy - sz * 0.5)),
                            size: size(px(sz), px(sz)),
                        },
                        col,
                    )
                    .corner_radii(Corners::all(px(sz * 0.5))),
                );
            }

            // 2. Allocated passive path edges (single batched stroke path)
            if !tree.allocated_edges.is_empty() {
                let mut stroke = PathBuilder::stroke(px(1.6));
                for &(ia, ib) in &tree.allocated_edges {
                    if let (Some(na), Some(nb)) = (tree.nodes.get(ia), tree.nodes.get(ib)) {
                        let (ax, ay) = map_pt(na.x, na.y);
                        let (bx, by) = map_pt(nb.x, nb.y);
                        stroke.move_to(point(px(ax), px(ay)));
                        stroke.line_to(point(px(bx), px(by)));
                    }
                }
                if let Ok(path) = stroke.build() {
                    window.paint_path(path, rgb(GOLD));
                }
            }

            // 3. Allocated nodes (normal -> notable -> jewel -> keystone/start)
            for n in &tree.nodes {
                if !n.allocated {
                    continue;
                }
                let (sx, sy) = map_pt(n.x, n.y);
                let (r, col, halo) = match n.kind {
                    2 => (5.2, 0xffd66b, true),  // Keystone
                    4 => (4.8, 0x4df273, true),  // Class / Ascendancy start
                    3 => (4.0, 0x66d9ff, false), // Jewel socket
                    1 => (3.5, GOLD_HI, false),  // Notable
                    _ => (2.3, GOLD, false),     // Normal
                };
                if halo && let Some(hp) = build_circle_path(sx, sy, r + 3.5, 14) {
                    window.paint_path(hp, rgba(0xf0d79e33));
                }
                if let Some(cp) = build_circle_path(sx, sy, r, 12) {
                    window.paint_path(cp, rgb(col));
                }
            }
        },
    )
    .w_full()
    .h_full()
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nice_tick_step_produces_clean_zero_anchored_ticks() {
        let (ticks, top) = compute_y_ticks(2253.0);
        assert_eq!(ticks[0], 0.0);
        assert!(top >= 2253.0);
        assert!(ticks.len() >= 3 && ticks.len() <= 6);
        // 2253 / 3 = 751 -> nice step 1000 -> ticks [0, 1000, 2000, 3000]
        assert!((ticks[1] - 1000.0).abs() < 1e-6);
    }

    #[test]
    fn auto_y_ticks_zooms_around_high_baseline_swings_and_falls_back_near_zero() {
        // Real stash swing: 2,320 div -> 2,528 div (-208 div swing) must auto-range tightly, not start at 0!
        let (ticks, y_min, y_max) = compute_auto_y_ticks(2320.0, 2528.0);
        assert!(y_min >= 2000.0, "expected auto-ranged floor >= 2000, got {y_min}");
        assert!(y_min < 2320.0, "floor must include breathing room below min_val");
        assert!(y_max > 2528.0, "ceiling must include breathing room above max_val");
        assert!(ticks.len() >= 3 && ticks.len() <= 5, "got ticks: {ticks:?}");
        let step = ticks[1] - ticks[0];
        let labels: Vec<String> = ticks.iter().map(|&v| format_auto_y_tick(v, step)).collect();
        assert_eq!(labels, vec!["2.2K", "2.4K", "2.6K"]);

        // Tight high-value range (< 100 step) formats with exact commas so ticks stay distinct
        let (tight_ticks, tight_min, tight_max) = compute_auto_y_ticks(2310.0, 2330.0);
        assert!(tight_min < 2310.0 && tight_max > 2330.0);
        let tight_step = tight_ticks[1] - tight_ticks[0];
        let tight_labels: Vec<String> = tight_ticks
            .iter()
            .map(|&v| format_auto_y_tick(v, tight_step))
            .collect();
        assert!(tight_labels.iter().all(|l| !l.ends_with('K')));
        assert_ne!(tight_labels[0], tight_labels[1]);

        // Near-zero min_val (< max * 0.25) falls back cleanly to 0-anchored range
        let (zero_ticks, z_min, z_max) = compute_auto_y_ticks(100.0, 2500.0);
        assert_eq!(z_min, 0.0);
        assert_eq!(zero_ticks[0], 0.0);
        assert!(z_max >= 2500.0);

        // Flat constant series falls back cleanly to 0-anchored range
        let (flat_ticks, f_min, f_max) = compute_auto_y_ticks(2320.0, 2320.0);
        assert_eq!(f_min, 0.0);
        assert_eq!(flat_ticks[0], 0.0);
        assert!(f_max >= 2320.0);
    }

    #[test]
    fn fritsch_carlson_tangents_never_overshoot_flat_plateaus() {
        let pts = vec![(0.0, 100.0), (10.0, 100.0), (20.0, 20.0), (30.0, 20.0), (40.0, 90.0)];
        let m = monotone_cubic_tangents(&pts);
        assert_eq!(m.len(), pts.len());
        // Flat segments force zero slope at both ends so curve stays strictly monotonic
        assert_eq!(m[0], 0.0);
        assert_eq!(m[1], 0.0);
        assert_eq!(m[2], 0.0);
        assert_eq!(m[3], 0.0);
    }

    #[test]
    fn donut_slices_sum_to_full_circle_and_filter_zero_tabs() {
        let input = vec![
            ("Orbs".to_string(), 1658.0, 0x9c8865),
            ("Breach".to_string(), 122.0, 0x9d5b49),
            ("Empty".to_string(), 0.0, 0x5d8567),
        ];
        let slices = build_donut_slices(&input);
        assert_eq!(slices.len(), 2);
        let total_sweep: f32 = slices.iter().map(|s| s.end_rad - s.start_rad).sum();
        assert!((total_sweep - TAU).abs() < 1e-4);
        assert!(slices[0].pct > 93.0);
    }

    #[test]
    fn donut_hit_test_matches_ring_and_rejects_center_hole() {
        let slices = build_donut_slices(&[
            ("Orbs".to_string(), 75.0, 0x9c8865),
            ("Ritual".to_string(), 25.0, 0x9d5b49),
        ]);
        let bounds = Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(200.0), px(200.0)),
        };
        // Center hole -> None
        assert_eq!(donut_hit_slice(point(px(100.0), px(100.0)), bounds, &slices), None);
        // Right side (3 o'clock, inside Orbs' 0..270° sweep) -> Orbs
        assert_eq!(
            donut_hit_slice(point(px(180.0), px(100.0)), bounds, &slices).as_deref(),
            Some("Orbs")
        );
        // Top-left (10:30, inside Ritual's final 270..360° quadrant) -> Ritual
        assert_eq!(
            donut_hit_slice(point(px(45.0), px(45.0)), bounds, &slices).as_deref(),
            Some("Ritual")
        );
    }

    #[test]
    fn uniform_x_ticks_are_strictly_increasing_and_evenly_spaced() {
        let ticks = build_uniform_x_ticks(1_700_000_000_000, 1_700_036_000_000, "%H:%M", 5);
        assert_eq!(ticks.len(), 5);
        assert_eq!(ticks[0].0, 0.0);
        assert_eq!(ticks[4].0, 1.0);
        for w in ticks.windows(2) {
            assert!((w[1].0 - w[0].0 - 0.25).abs() < 1e-4);
            assert!(!w[0].1.is_empty());
        }
    }
}
