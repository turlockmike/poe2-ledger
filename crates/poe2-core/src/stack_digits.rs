//! Corner-digit stack-count reader ported from poe2-stash-reader (`stash_reader.py`).
//! Reads stack counts rendered in the top-left corner of stash and inventory cells using
//! normalized 14×22 digit templates (`data/ui/stack-digits/{0..9}.png`).

use poe2_cv::{
    Connectivity, ImageBgr, ImageGray, Interpolation, Rect, connected_components_with_stats,
    imread_gray, resize_gray,
};
use std::path::Path;

const DIGIT_W: usize = 14;
const DIGIT_H: usize = 22;

#[derive(Debug, Clone)]
pub struct StackDigitReader {
    templates: Vec<(char, Vec<f32>, f32)>,
}

impl StackDigitReader {
    /// Load `0.png`..`9.png` from `dir` (e.g. `data/ui/stack-digits`).
    pub fn load(dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let mut templates = Vec::with_capacity(10);
        for d in '0'..='9' {
            let path = dir.as_ref().join(format!("{d}.png"));
            let img = imread_gray(&path)?;
            let norm = if img.width == DIGIT_W && img.height == DIGIT_H {
                img
            } else {
                resize_gray(&img, DIGIT_W, DIGIT_H, Interpolation::Area)
            };
            let (vec, l2) = normalize_vec(&norm.data);
            templates.push((d, vec, l2));
        }
        Ok(Self { templates })
    }

    /// Read stack count from a slot crop (1440p reference coordinates).
    /// Returns `None` if no stack count is drawn (single item, or unreadable).
    pub fn read_slot(&self, frame_bgr: &ImageBgr, slot_bounds: Rect) -> Option<u32> {
        // Scale region proportionally if cell differs from 92px specialty frame (e.g. 70px inventory cell)
        let cell_ref = slot_bounds.width.min(slot_bounds.height).max(1) as f64;
        let s = cell_ref / 92.0;

        // Top-left count region: [x + 4*s .. x + 76*s, y + 4*s .. y + 44*s]
        let rx = slot_bounds.x + (4.0 * s).round() as i32;
        let ry = slot_bounds.y + (4.0 * s).round() as i32;
        let rw = ((72.0 * s).round() as i32).min(slot_bounds.width - (4.0 * s).round() as i32);
        let rh = ((40.0 * s).round() as i32).min(slot_bounds.height - (4.0 * s).round() as i32);
        if rw < 10 || rh < 10 {
            return None;
        }
        let region = frame_bgr.crop(Rect::new(rx, ry, rw, rh));
        self.read_region(&region, s)
    }

    /// Read stack count directly from a top-left corner BGR crop.
    pub fn read_region(&self, region_bgr: &ImageBgr, scale: f64) -> Option<u32> {
        let w = region_bgr.width;
        let h = region_bgr.height;
        if w == 0 || h == 0 {
            return None;
        }

        // Segment bright neutral white glyphs (B, G, R > 190 and low saturation)
        let mut white = ImageGray::new(w, h, 0);
        for (i, p) in region_bgr.data.chunks_exact(3).enumerate() {
            let (b, g, r) = (p[0], p[1], p[2]);
            if b > 190 && g > 190 && r > 190 {
                let spread = b.max(g).max(r) - b.min(g).min(r);
                if spread <= 35 {
                    white.data[i] = 255;
                }
            }
        }

        let (_, _, stats) = connected_components_with_stats(&white, Connectivity::Eight);

        let min_h = (11.0 * scale).round().max(8.0) as usize;
        let max_h = (34.0 * scale).round().max(16.0) as usize;
        let min_area = (18.0 * scale * scale).round().max(10.0) as usize;
        let max_left = (26.0 * scale).round() as usize;
        let max_gap = (7.0 * scale).round().max(4.0) as usize;

        let mut boxes: Vec<_> = stats
            .into_iter()
            .filter(|st| {
                st.height >= min_h
                    && st.height <= max_h
                    && st.area >= min_area
                    && st.width <= (28.0 * scale).round().max(14.0) as usize
            })
            .collect();
        boxes.sort_by_key(|st| st.x);

        // Keep contiguous left-aligned run of digits; stop at first horizontal gap
        let mut run = Vec::new();
        for b in boxes {
            if run.is_empty() {
                if b.x > max_left {
                    break;
                }
                run.push(b);
            } else {
                let prev = run.last().unwrap();
                if b.x <= prev.x + prev.width + max_gap {
                    // Reject vertical outliers (not on the same text baseline)
                    if b.y.abs_diff(prev.y) <= (6.0 * scale).round().max(4.0) as usize {
                        run.push(b);
                    }
                } else {
                    break;
                }
            }
        }

        if run.is_empty() || run.len() > 6 {
            return None;
        }

        let mut digits = String::with_capacity(run.len());
        for b in run {
            let crop = white.crop(b.rect());
            let aspect = crop.width as f32 / crop.height.max(1) as f32;
            let (ch, score) = if aspect <= 0.42 {
                // In PoE2's UI font, '1' is the only narrow glyph (aspect ~0.28–0.36; all
                // other digits are >= 0.50). Stretching '1' to 14x22 skews correlation toward '3'.
                ('1', 0.99)
            } else {
                let resized = resize_gray(&crop, DIGIT_W, DIGIT_H, Interpolation::Area);
                self.match_digit(&resized, aspect >= 0.48)?
            };
            if score < 0.45 {
                return None;
            }
            digits.push(ch);
        }
        digits.parse::<u32>().ok().filter(|&v| v > 0)
    }

    fn match_digit(&self, glyph: &ImageGray, exclude_one: bool) -> Option<(char, f32)> {
        let (vec, l2) = normalize_vec(&glyph.data);
        if l2 < 1e-5 {
            return None;
        }
        let mut best_ch = '0';
        let mut best_score = -1.0f32;
        for (ch, tv, tl2) in &self.templates {
            if exclude_one && *ch == '1' {
                continue;
            }
            if *tl2 < 1e-5 {
                continue;
            }
            let dot: f32 = vec.iter().zip(tv.iter()).map(|(&a, &b)| a * b).sum();
            let score = dot / (l2 * tl2);
            if score > best_score {
                best_score = score;
                best_ch = *ch;
            }
        }
        Some((best_ch, best_score))
    }
}

fn normalize_vec(bytes: &[u8]) -> (Vec<f32>, f32) {
    let n = bytes.len() as f32;
    let mean = bytes.iter().map(|&b| b as f32).sum::<f32>() / n.max(1.0);
    let mut out = Vec::with_capacity(bytes.len());
    let mut sum2 = 0.0f32;
    for &b in bytes {
        let v = b as f32 - mean;
        sum2 += v * v;
        out.push(v);
    }
    (out, sum2.sqrt())
}
