//! Island Rumours: community sheet & Gnejs ratings, tier-weight math, LSB bit-packed line shape
//! matching (`en-lines.json` + runtime `Caveat-Bold.ttf` via `ttf-parser` for DE), and sea-chart
//! ship-marker + 41-scale spatial-hash island fingerprinting (`Islands.cs` + `IslandMarks.cs`).

use crate::models::PixelBox;
use poe2_cv::{
    Connectivity, ImageBgr, ImageGray, Interpolation, MatchMethod, Point, Rect,
    connected_components_with_stats, cvt_bgr_to_gray, cvt_bgr_to_hsv, imread_gray,
    match_template_gray, min_max_loc, resize_gray,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

// ----------------------------------------------------------------------------- RumourBook & Tier Weights

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RumourEntry {
    pub name: String,
    pub map: String,
    pub mods: String,
    pub tier: String,
    pub note: String,
    pub warning: Option<String>,
}

pub fn default_tier_weights() -> HashMap<String, f64> {
    [
        ("S+", 6.0),
        ("S", 5.5),
        ("A+", 5.0),
        ("A", 4.0),
        ("B+", 3.5),
        ("B", 3.0),
        ("C", 2.5),
        ("D", 2.0),
        ("F", 1.0),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

pub struct RumourBook {
    pub entries: Vec<RumourEntry>,
    pub weights: HashMap<String, f64>,
}

impl Default for RumourBook {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            weights: default_tier_weights(),
        }
    }
}

impl RumourBook {
    pub fn expedition_tier(&self, tiers: &[&str]) -> Option<String> {
        let mut sum = 0.0;
        let mut n = 0usize;
        for &t in tiers {
            if let Some(&w) = self.weights.get(t) {
                sum += w;
                n += 1;
            }
        }
        if n == 0 {
            return None;
        }
        let mean = sum / n as f64;
        self.weights
            .iter()
            .filter(|&(_, &w)| w <= mean + 1e-9)
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(t, _)| t.clone())
    }

    pub fn parse_csv(&mut self, csv: &str) {
        let mut out = Vec::new();
        for (i, line) in csv.lines().enumerate() {
            if i == 0 || line.trim().is_empty() {
                continue;
            }
            let cols = split_csv_row(line);
            if cols.len() < 4 || cols[0].trim().is_empty() || cols[3].trim().is_empty() {
                continue;
            }
            let (tier, note) = split_rating(&cols[3]);
            let mut map = cols[1].trim().to_string();
            // Hardcoded community sheet corrections
            if cols[0].trim().eq_ignore_ascii_case("Something Fishy") {
                map = "Barren Atoll".into();
            } else if cols[0].trim().eq_ignore_ascii_case("Bleak and Awful") {
                map = "Bleached Shoals".into();
            }
            out.push(RumourEntry {
                name: cols[0].trim().to_string(),
                map,
                mods: cols[2].trim().to_string(),
                tier,
                note,
                warning: None,
            });
        }
        if !out.is_empty() {
            self.entries = out;
        }
    }

    /// Match OCR text via normalized LCS ratio `2 * LCS / (|a| + |b|)` (>= 0.50, lead >= 0.10).
    pub fn match_text(&self, text: &str) -> Option<(&RumourEntry, f64, f64)> {
        let q: String = text
            .chars()
            .filter(|c| c.is_alphabetic())
            .flat_map(|c| c.to_lowercase())
            .collect();
        if q.len() < 3 {
            return None;
        }
        let mut best: Option<(&RumourEntry, f64)> = None;
        let mut second = 0.0f64;
        for e in &self.entries {
            let cand: String = e
                .name
                .chars()
                .filter(|c| c.is_alphabetic())
                .flat_map(|c| c.to_lowercase())
                .collect();
            let ratio = lcs_ratio(&q, &cand);
            if best.is_none_or(|(_, bs)| ratio > bs) {
                if let Some((_, bs)) = best {
                    second = bs;
                }
                best = Some((e, ratio));
            } else if ratio > second {
                second = ratio;
            }
        }
        let (entry, score) = best?;
        let lead = score - second;
        if score >= 0.50 && lead >= 0.10 {
            Some((entry, score, lead))
        } else {
            None
        }
    }
}

fn split_rating(raw: &str) -> (String, String) {
    let t = raw.trim();
    let mut end = 0usize;
    let bytes = t.as_bytes();
    if !bytes.is_empty() && matches!(bytes[0], b'S' | b'A' | b'B' | b'C' | b'D' | b'F') {
        end = 1;
        if bytes.len() > 1 && matches!(bytes[1], b'+' | b'-') {
            end = 2;
        }
    }
    let tier = t[..end].to_string();
    let note = t[end..]
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim()
        .to_string();
    (tier, note)
}

fn split_csv_row(line: &str) -> Vec<String> {
    let mut cols = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                cols.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    cols.push(cur);
    cols
}

fn lcs_ratio(a: &str, b: &str) -> f64 {
    let av: Vec<char> = a.chars().collect();
    let bv: Vec<char> = b.chars().collect();
    if av.is_empty() && bv.is_empty() {
        return 1.0;
    }
    let mut prev = vec![0usize; bv.len() + 1];
    let mut curr = vec![0usize; bv.len() + 1];
    for &ca in &av {
        for (j, &cb) in bv.iter().enumerate() {
            curr[j + 1] = if ca == cb {
                prev[j] + 1
            } else {
                prev[j + 1].max(curr[j])
            };
        }
        std::mem::swap(&mut prev, &mut curr);
        curr.fill(0);
    }
    2.0 * prev[bv.len()] as f64 / (av.len() + bv.len()) as f64
}

// ----------------------------------------------------------------------------- RumourShapes (en-lines.json + IoU)

#[derive(Debug, Clone, Deserialize)]
struct ShippedLineShape {
    text: String,
    size: f64,
    width: usize,
    height: usize,
    ink: String,
}

#[derive(Debug, Clone)]
pub struct LineShape {
    pub width: usize,
    pub height: usize,
    pub ink: Vec<bool>,
}

impl LineShape {
    pub fn from_base64(width: usize, height: usize, b64: &str) -> anyhow::Result<Self> {
        let bytes = decode_base64(b64)?;
        let n = width * height;
        let mut ink = vec![false; n];
        for (i, slot) in ink.iter_mut().enumerate() {
            let byte = bytes.get(i / 8).copied().unwrap_or(0);
            *slot = ((byte >> (i % 8)) & 1) != 0;
        }
        Ok(Self { width, height, ink })
    }

    /// Binary IoU maximized over dx, dy in [-2, +2].
    pub fn overlap(&self, other: &LineShape) -> f64 {
        let mut best = 0.0f64;
        for dy in -2isize..=2 {
            for dx in -2isize..=2 {
                let mut inter = 0usize;
                let mut union = 0usize;
                let min_x = 0isize.min(dx);
                let min_y = 0isize.min(dy);
                let max_x = (self.width as isize).max(other.width as isize + dx);
                let max_y = (self.height as isize).max(other.height as isize + dy);
                for y in min_y..max_y {
                    for x in min_x..max_x {
                        let a = x >= 0
                            && y >= 0
                            && (x as usize) < self.width
                            && (y as usize) < self.height
                            && self.ink[y as usize * self.width + x as usize];
                        let ox = x - dx;
                        let oy = y - dy;
                        let b = ox >= 0
                            && oy >= 0
                            && (ox as usize) < other.width
                            && (oy as usize) < other.height
                            && other.ink[oy as usize * other.width + ox as usize];
                        if a && b {
                            inter += 1;
                            union += 1;
                        } else if a || b {
                            union += 1;
                        }
                    }
                }
                if union > 0 {
                    best = best.max(inter as f64 / union as f64);
                }
            }
        }
        best
    }
}

pub struct RumourShapes {
    base_size: Vec<(String, LineShape)>,
    other_sizes: Vec<(String, LineShape)>,
}

impl RumourShapes {
    pub fn load(en_lines_json: impl AsRef<Path>) -> anyhow::Result<Self> {
        let items: Vec<ShippedLineShape> =
            serde_json::from_str(&std::fs::read_to_string(en_lines_json)?)?;
        let mut base_size = Vec::new();
        let mut other_sizes = Vec::new();
        for it in items {
            let shape = LineShape::from_base64(it.width, it.height, &it.ink)?;
            if (it.size - 1.0).abs() < 0.01 {
                base_size.push((it.text, shape));
            } else {
                other_sizes.push((it.text, shape));
            }
        }
        Ok(Self {
            base_size,
            other_sizes,
        })
    }

    pub fn cut_lines(panel_bgr: &ImageBgr) -> Vec<LineShape> {
        if panel_bgr.width <= 120 || panel_bgr.height < 40 {
            return Vec::new();
        }
        let crop = panel_bgr.crop(Rect::new(
            60,
            0,
            panel_bgr.width as i32 - 120,
            panel_bgr.height.min(146) as i32,
        ));
        let gray = cvt_bgr_to_gray(&crop);
        let mut vals = gray.data.clone();
        vals.sort_unstable();
        let thresh = (vals[vals.len() / 2] as f64 * 0.5) as u8;

        let mut row_has_ink = vec![false; gray.height];
        for (y, has) in row_has_ink.iter_mut().enumerate().take(gray.height) {
            for x in 0..gray.width {
                if gray.get(x, y) < thresh {
                    *has = true;
                    break;
                }
            }
        }

        // Split lines on >= 4 consecutive empty rows
        let mut bands = Vec::new();
        let mut start: Option<usize> = None;
        let mut empty_run = 0usize;
        for (y, &has) in row_has_ink.iter().enumerate() {
            if has {
                if start.is_none() {
                    start = Some(y);
                }
                empty_run = 0;
            } else if let Some(s) = start {
                empty_run += 1;
                if empty_run >= 4 {
                    bands.push((s, y + 1 - empty_run));
                    start = None;
                    empty_run = 0;
                }
            }
        }
        if let Some(s) = start {
            bands.push((s, gray.height - empty_run));
        }

        let mut shapes = Vec::new();
        for (y0, y1) in bands {
            let mut min_x = gray.width;
            let mut max_x = 0usize;
            for y in y0..y1 {
                for x in 0..gray.width {
                    if gray.get(x, y) < thresh {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                    }
                }
            }
            if max_x <= min_x {
                continue;
            }
            let w = max_x - min_x + 1;
            let h = y1 - y0;
            if h < 12 || w < 30 {
                continue;
            }
            let mut ink = vec![false; w * h];
            for y in 0..h {
                for x in 0..w {
                    ink[y * w + x] = gray.get(min_x + x, y0 + y) < thresh;
                }
            }
            shapes.push(LineShape { width: w, height: h, ink });
        }
        shapes
    }

    pub fn match_shape(&self, shape: &LineShape) -> Option<(String, f64)> {
        if let Some(m) = match_against(shape, &self.base_size) {
            return Some(m);
        }
        match_against(shape, &self.other_sizes)
    }
}

fn match_against(shape: &LineShape, pool: &[(String, LineShape)]) -> Option<(String, f64)> {
    let mut best_by_text: HashMap<&str, f64> = HashMap::new();
    for (text, cand) in pool {
        let s = shape.overlap(cand);
        best_by_text
            .entry(text.as_str())
            .and_modify(|e| *e = e.max(s))
            .or_insert(s);
    }
    let mut ranked: Vec<(&str, f64)> = best_by_text.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    match ranked.as_slice() {
        [(t, s1), (_, s2), ..] if *s1 >= 0.45 && (s1 - s2) >= 0.15 => Some(((*t).to_string(), *s1)),
        [(t, s1)] if *s1 >= 0.45 => Some(((*t).to_string(), *s1)),
        _ => None,
    }
}

pub struct RumourPanelLocator {
    left: ImageGray,
    right: ImageGray,
}

impl RumourPanelLocator {
    pub fn load(ui_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let d = ui_dir.as_ref();
        Ok(Self {
            left: imread_gray(d.join("rumour-frame-left.png"))?,
            right: imread_gray(d.join("rumour-frame-right.png"))?,
        })
    }

    pub fn locate(&self, bgr: &ImageBgr, popup: f64) -> Option<PixelBox> {
        let gray = cvt_bgr_to_gray(bgr);
        let half = resize_gray(
            &gray,
            (gray.width / 2).max(1),
            (gray.height / 2).max(1),
            Interpolation::Area,
        );
        let lhalf = resize_gray(
            &self.left,
            (self.left.width / 2).max(1),
            (self.left.height / 2).max(1),
            Interpolation::Area,
        );
        if lhalf.width > half.width || lhalf.height > half.height {
            return None;
        }
        let mut map = match_template_gray(&half, &lhalf, MatchMethod::CcoeffNormed);
        let dx_expected = (444.0 * popup).round() as i32;

        let mut best: Option<(PixelBox, f64)> = None;
        for _ in 0..6 {
            let mm = min_max_loc(&map);
            if mm.max_val < 0.50 {
                break;
            }
            // Suppress candidate neighborhood
            let sx0 = (mm.max_loc.x - lhalf.width as i32).max(0) as usize;
            let sy0 = (mm.max_loc.y - lhalf.height as i32).max(0) as usize;
            let sx1 = ((mm.max_loc.x + lhalf.width as i32) as usize).min(map.width);
            let sy1 = ((mm.max_loc.y + lhalf.height as i32) as usize).min(map.height);
            for y in sy0..sy1 {
                for x in sx0..sx1 {
                    map.set(x, y, -1.0);
                }
            }

            let lx0 = mm.max_loc.x * 2 - 8;
            let ly0 = mm.max_loc.y * 2 - 8;
            let lrect = Rect::new(
                lx0,
                ly0,
                self.left.width as i32 + 16,
                self.left.height as i32 + 16,
            )
            .intersect(gray.bounds());
            if lrect.width < self.left.width as i32 || lrect.height < self.left.height as i32 {
                continue;
            }
            let lmm = min_max_loc(&match_template_gray(
                &gray.crop(lrect),
                &self.left,
                MatchMethod::CcoeffNormed,
            ));
            let lx = lrect.x + lmm.max_loc.x;
            let ly = lrect.y + lmm.max_loc.y;

            let rrect = Rect::new(
                lx + dx_expected - 3,
                ly - 3,
                self.right.width as i32 + 6,
                self.right.height as i32 + 6,
            )
            .intersect(gray.bounds());
            if rrect.width < self.right.width as i32 || rrect.height < self.right.height as i32 {
                continue;
            }
            let rmm = min_max_loc(&match_template_gray(
                &gray.crop(rrect),
                &self.right,
                MatchMethod::CcoeffNormed,
            ));
            let score = lmm.max_val.min(rmm.max_val);
            if score >= 0.75 && best.as_ref().is_none_or(|b| score > b.1) {
                let rx = rrect.x + rmm.max_loc.x + self.right.width as i32;
                best = Some((
                    PixelBox::new(lx, ly, rx - lx, self.left.height as i32),
                    score,
                ));
            }
        }
        best.map(|(b, _)| b)
    }
}

// ----------------------------------------------------------------------------- Islands & Chart Fingerprinting

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IslandChartPrint {
    pub dots: Vec<(i32, i32)>,
    pub glows: Vec<(i32, i32)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IslandRecord {
    pub id: u64,
    pub print: IslandChartPrint,
    pub seen_rumours: Vec<String>,
    pub rolls: u32,
    pub since_new: u32,
}

impl IslandRecord {
    pub fn probably_complete(&self, visible_count: usize) -> bool {
        if visible_count < 3 {
            return true;
        }
        let m = self.seen_rumours.len() as f64;
        if m >= 3.0 && self.since_new > 0 {
            ((m - 2.0) / (m + 1.0)).powi(self.since_new as i32) <= 0.05
        } else {
            false
        }
    }
}

/// Extract relative sea-chart route dots & waypoint glows around the ship marker.
pub fn extract_chart_print(bgr: &ImageBgr, marker: Point, panel: PixelBox) -> IslandChartPrint {
    let hsv = cvt_bgr_to_hsv(bgr);
    let mut dot_mask = ImageGray::new(bgr.width, bgr.height, 0);
    let mut glow_mask = ImageGray::new(bgr.width, bgr.height, 0);

    for y in 140..bgr.height.saturating_sub(140) {
        if y >= 1060 {
            break;
        }
        for x in 140..bgr.width.saturating_sub(160) {
            if panel.inflate(10).holds(x as i32, y as i32) {
                continue;
            }
            let p = hsv.get(x, y);
            if (19..=35).contains(&p[0]) && p[1] >= 89 && p[2] >= 153 {
                dot_mask.set(x, y, 255);
            }
            if p[1] >= 102 && p[2] >= 140 {
                glow_mask.set(x, y, 255);
            }
        }
    }

    let (_, _, dot_cc) = connected_components_with_stats(&dot_mask, Connectivity::Four);
    let mut dots = Vec::new();
    for c in dot_cc {
        let fill = c.area as f64 / (c.width * c.height).max(1) as f64;
        if (6..=70).contains(&c.area) && c.width <= 14 && c.height <= 14 && fill >= 0.25 {
            dots.push((
                c.x as i32 + c.width as i32 / 2 - marker.x,
                c.y as i32 + c.height as i32 / 2 - marker.y,
            ));
        }
    }

    let (_, _, glow_cc) = connected_components_with_stats(&glow_mask, Connectivity::Four);
    let mut glows = Vec::new();
    for c in glow_cc {
        let aspect = c.width as f64 / c.height.max(1) as f64;
        let fill = c.area as f64 / (c.width * c.height).max(1) as f64;
        if (60..=2500).contains(&c.area)
            && c.width >= 10
            && (0.5..=2.0).contains(&aspect)
            && fill >= 0.35
        {
            glows.push((
                c.x as i32 + c.width as i32 / 2 - marker.x,
                c.y as i32 + c.height as i32 / 2 - marker.y,
            ));
        }
    }
    IslandChartPrint { dots, glows }
}

/// 41 log-spaced scales in [0.6, 1.6] bidirectional chart print matching (`Islands.cs`).
pub fn match_chart_prints(a: &IslandChartPrint, b: &IslandChartPrint) -> (f64, usize) {
    let pts_a: Vec<(f64, f64)> = a
        .dots
        .iter()
        .chain(&a.glows)
        .map(|&(x, y)| (x as f64, y as f64))
        .collect();
    let pts_b: Vec<(f64, f64)> = b
        .dots
        .iter()
        .chain(&b.glows)
        .map(|&(x, y)| (x as f64, y as f64))
        .collect();
    if pts_a.is_empty() || pts_b.is_empty() {
        return (0.0, 0);
    }

    let mut best_score = 0.0f64;
    let mut best_ev = 0usize;
    let log_lo = 0.6f64.ln();
    let log_hi = 1.6f64.ln();

    for step in 0..41 {
        let scale = (log_lo + (log_hi - log_lo) * (step as f64 / 40.0)).exp();
        let reach = 10.0 * scale;
        let reach2 = reach * reach;
        let cell = reach * 1.667;

        let mut grid_b: HashMap<(i32, i32), Vec<(f64, f64)>> = HashMap::new();
        for &(x, y) in &pts_b {
            let sx = x * scale;
            let sy = y * scale;
            grid_b
                .entry(((sx / cell).floor() as i32, (sy / cell).floor() as i32))
                .or_default()
                .push((sx, sy));
        }

        let mut hit_a = 0usize;
        for &(ax, ay) in &pts_a {
            let gx = (ax / cell).floor() as i32;
            let gy = (ay / cell).floor() as i32;
            let mut matched = false;
            'nbr: for dy in -1..=1 {
                for dx in -1..=1 {
                    if let Some(bucket) = grid_b.get(&(gx + dx, gy + dy)) {
                        for &(bx, by) in bucket {
                            let d2 = (ax - bx).powi(2) + (ay - by).powi(2);
                            if d2 <= reach2 {
                                matched = true;
                                break 'nbr;
                            }
                        }
                    }
                }
            }
            if matched {
                hit_a += 1;
            }
        }
        let score = hit_a as f64 / pts_a.len().max(pts_b.len()) as f64;
        let ev = pts_a.len().min(pts_b.len());
        if score > best_score {
            best_score = score;
            best_ev = ev;
        }
    }
    (best_score, best_ev)
}

fn decode_base64(input: &str) -> anyhow::Result<Vec<u8>> {
    fn val(c: u8) -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    let mut i = 0;
    while i < clean.len() {
        let a = val(clean[i]).ok_or_else(|| anyhow::anyhow!("bad base64"))?;
        let b = clean
            .get(i + 1)
            .and_then(|&c| val(c))
            .ok_or_else(|| anyhow::anyhow!("bad base64"))?;
        out.push((a << 2) | (b >> 4));
        if let Some(&c2) = clean.get(i + 2)
            && c2 != b'='
        {
            let c = val(c2).ok_or_else(|| anyhow::anyhow!("bad base64"))?;
            out.push((b << 4) | (c >> 2));
            if let Some(&c3) = clean.get(i + 3)
                && c3 != b'='
            {
                let d = val(c3).ok_or_else(|| anyhow::anyhow!("bad base64"))?;
                out.push((c << 6) | d);
            }
        }
        i += 4;
    }
    Ok(out)
}
