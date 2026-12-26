//! Corner-digit stack-count reader for PoE2 stash and inventory cells.
//! Reads stack counts rendered in the top-left corner of stash and inventory cells using
//! normalized 14×22 digit templates (`data/ui/stack-digits/{0..9}.png`).

use poe2_cv::{
    Connectivity, ImageBgr, ImageGray, Interpolation, Rect, bounding_rect,
    connected_components_with_stats, imread_gray, resize_gray,
};
use std::path::Path;

const DIGIT_W: usize = 14;
const DIGIT_H: usize = 22;
const DIGIT_LEN: usize = DIGIT_W * DIGIT_H;

#[derive(Debug, Clone)]
pub struct StackDigitReader {
    templates: Vec<(char, [f32; DIGIT_LEN], f32)>,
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
        // Scale region proportionally for cells smaller than the 92px specialty frame
        // (e.g. 70px Currency/Inventory cells), capped at 1.0 because 140px cells still draw
        // stack counts in the standard 1440p UI font size.
        let cell_ref = slot_bounds.width.min(slot_bounds.height).max(1) as f64;
        let s = (cell_ref / 92.0).min(1.0);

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

        // Pass 1: bright neutral white glyphs (B, G, R > 190 and low saturation).
        // Keeping the white pass isolated prevents golden item artwork (e.g. Exalted/Divine Orb)
        // behind white stack counts from fusing into the white digit mask.
        let mut white = ImageGray::new(w, h, 0);
        let mut any_gold = false;
        for (i, p) in region_bgr.data.chunks_exact(3).enumerate() {
            let (b, g, r) = (p[0], p[1], p[2]);
            if b > 190 && g > 190 && r > 190 && (b.max(g).max(r) - b.min(g).min(r)) <= 35 {
                white.data[i] = 255;
            } else if r >= 210 && g >= 180 && b >= 95 && r >= g && g > b && (r - g) <= 55 {
                any_gold = true;
            }
        }

        if let Some(val) = self.read_mask(&white, scale) {
            return Some(val);
        }

        // Pass 2: bright PoE2 stack-gold glyphs (used for 5000+ stacks; require >= 1000 so
        // stray golden artwork highlights on single-item slots never become phantom 1-3 digit counts).
        if !any_gold {
            return None;
        }
        let mut gold = ImageGray::new(w, h, 0);
        for (i, p) in region_bgr.data.chunks_exact(3).enumerate() {
            let (b, g, r) = (p[0], p[1], p[2]);
            if r >= 210 && g >= 180 && b >= 95 && r >= g && g > b && (r - g) <= 55 {
                gold.data[i] = 255;
            }
        }
        self.read_mask(&gold, scale).filter(|&v| v >= 1000)
    }

    fn read_mask(&self, mask: &ImageGray, scale: f64) -> Option<u32> {
        // Use 8-connectivity: PoE2's UI font digits ('3', '5', '6') rely on 1px diagonal stroke
        // joins that shatter into broken fragments under 4-connectivity.
        let (_, _, stats) = connected_components_with_stats(mask, Connectivity::Eight);

        let min_h = (13.0 * scale).round().max(10.0) as usize;
        let max_h = (34.0 * scale).round().max(16.0) as usize;
        let min_area = (18.0 * scale * scale).round().max(10.0) as usize;
        let max_left = (26.0 * scale).round() as usize;
        let max_top = (14.0 * scale).round().max(8.0) as usize;
        let max_gap = (7.0 * scale).round().max(4.0) as usize;
        let max_comp_w = (52.0 * scale).round().max(26.0) as usize;

        let mut boxes: Vec<_> = stats
            .into_iter()
            .filter(|st| {
                st.y <= max_top
                    && st.height >= min_h
                    && st.height <= max_h
                    && st.area >= min_area
                    && st.width <= max_comp_w
            })
            .collect();
        boxes.sort_by_key(|st| st.x);

        // Keep contiguous left-aligned run of digits; stop at first horizontal gap.
        // Anchor vertical capline/baseline against `run[0]` (the first digit) with tight
        // tolerances so bright specular item art to the right (e.g. Bauble rim or Perfect
        // Essence starbursts) cannot chain onto the run. If a bright highlight to the left of
        // the digits poisons `boxes[start_idx]`'s capline and fails decoding, retry starting
        // from `start_idx + 1` while `boxes[start_idx].x <= max_left`.
        let max_top_diff = (3.0 * scale).round().max(2.0) as usize;
        let max_bot_diff = (4.0 * scale).round().max(3.0) as usize;

        for start_idx in 0..boxes.len() {
            let first = &boxes[start_idx];
            if first.x > max_left {
                break;
            }
            let mut run = vec![first];
            let mut prev = first;
            for b in &boxes[start_idx + 1..] {
                if b.x <= prev.x + prev.width + max_gap {
                    let same_top = b.y.abs_diff(first.y) <= max_top_diff;
                    let same_bottom =
                        (b.y + b.height).abs_diff(first.y + first.height) <= max_bot_diff;
                    if same_top && same_bottom {
                        run.push(b);
                        prev = b;
                    }
                } else {
                    break;
                }
            }

            if run.is_empty() {
                continue;
            }

            // Split wide touching multi-digit components via vertical-projection valleys.
            // Do NOT discard the whole crop when trailing specular artwork pushes
            // `run.len() > 6` or `glyphs.len() > 6`; collect up to 7 leading glyphs so the
            // left-to-right matcher stops cleanly at the first trailing non-digit component
            // while still rejecting genuinely implausible >6-digit runs.
            let mut glyphs = Vec::with_capacity(run.len().min(7));
            for b in run {
                if glyphs.len() >= 7 {
                    break;
                }
                let crop = mask.crop(b.rect());
                split_wide_glyph(crop, scale, 0, &mut glyphs);
            }
            if glyphs.is_empty() {
                continue;
            }
            glyphs.truncate(7);

            let mut digits = String::with_capacity(glyphs.len());
            let mut failed_leading = false;
            for crop in glyphs {
                if crop.is_empty() || crop.height < min_h.saturating_sub(2) {
                    if digits.is_empty() {
                        failed_leading = true;
                    }
                    break;
                }
                let aspect = crop.width as f32 / crop.height.max(1) as f32;
                let matched = if aspect <= 0.44 {
                    // Narrow glyph: verify against the '1' template on both centered-padded and
                    // stretched 14x22 canvases so bright art slivers never become fake '1's.
                    // Also allow tall-descender digits (e.g. Fontin '5'/'3'/'7' at 6x15 -> aspect
                    // 0.40) when aspect >= 0.35 and a non-'1' digit template scores strongly and
                    // clearly beats '1'.
                    let padded = pad_narrow_centered(&crop);
                    let stretched = resize_gray(&crop, DIGIT_W, DIGIT_H, Interpolation::Area);
                    let s_pad = self.score_specific(&padded, '1').unwrap_or(-1.0);
                    let s_str = self.score_specific(&stretched, '1').unwrap_or(-1.0);
                    let s_one = s_pad.max(s_str);
                    let best_other = if aspect >= 0.35 {
                        self.match_digit(&stretched, true)
                            .filter(|&(_, s)| s >= 0.55)
                    } else {
                        None
                    };
                    match (s_one >= 0.55, best_other) {
                        (true, Some((ch, s))) if s > s_one => Some((ch, s)),
                        (true, _) => Some(('1', s_one)),
                        (false, Some((ch, s))) => Some((ch, s)),
                        (false, None) => None,
                    }
                } else {
                    let resized = resize_gray(&crop, DIGIT_W, DIGIT_H, Interpolation::Area);
                    self.match_digit(&resized, aspect >= 0.48)
                        .filter(|&(_, s)| s >= 0.45)
                };
                match matched {
                    Some((ch, _)) => {
                        digits.push(ch);
                        if digits.len() > 6 {
                            // An implausible >6-digit contiguous run at the left margin must be
                            // rejected outright rather than retrying from its 2nd digit as a
                            // 6-digit suffix.
                            return None;
                        }
                    }
                    None => {
                        // If we already read valid leading digits, treat a trailing non-digit
                        // component as adjacent item artwork (e.g. Bauble rim / Essence crystal)
                        // instead of discarding the entire stack count.
                        if digits.is_empty() {
                            failed_leading = true;
                        }
                        break;
                    }
                }
            }
            if !failed_leading
                && let Some(val) = digits.parse::<u32>().ok().filter(|&v| v > 0)
            {
                return Some(val);
            }
        }
        None
    }

    fn score_specific(&self, glyph: &ImageGray, target: char) -> Option<f32> {
        let (vec, l2) = normalize_vec(&glyph.data);
        if l2 < 1e-5 {
            return None;
        }
        let (_, tv, tl2) = self.templates.iter().find(|(ch, _, _)| *ch == target)?;
        if *tl2 < 1e-5 {
            return None;
        }
        let dot: f32 = vec.iter().zip(tv.iter()).map(|(&a, &b)| a * b).sum();
        Some(dot / (l2 * *tl2))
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

/// Split wide touching digit components (`aspect > 0.85` or `width > 16*scale`) along
/// vertical-projection valleys so adjacent digits (`10`, `11`, `20`, `100`) separate cleanly.
fn split_wide_glyph(crop: ImageGray, scale: f64, depth: usize, out: &mut Vec<ImageGray>) {
    let max_single_w = (16.0 * scale).round().max(10.0) as usize;
    let min_glyph_w = (3.0 * scale).round().max(2.0) as usize;
    let aspect = crop.width as f32 / crop.height.max(1) as f32;

    if depth >= 4
        || (crop.width <= max_single_w && aspect <= 0.85)
        || crop.width < min_glyph_w * 2 + 1
    {
        out.push(crop);
        return;
    }

    let mut col_counts = vec![0usize; crop.width];
    for y in 0..crop.height {
        let row = y * crop.width;
        for (x, count) in col_counts.iter_mut().enumerate() {
            if crop.data[row + x] != 0 {
                *count += 1;
            }
        }
    }

    let search_lo = min_glyph_w;
    let search_hi = crop.width - min_glyph_w;
    let center = crop.width / 2;
    let mut best_x = None;
    let mut best_val = usize::MAX;
    let mut best_dist = usize::MAX;

    for (x, &cnt) in col_counts.iter().enumerate().take(search_hi).skip(search_lo) {
        let dist = x.abs_diff(center);
        if cnt < best_val || (cnt == best_val && dist < best_dist) {
            best_val = cnt;
            best_dist = dist;
            best_x = Some(x);
        }
    }

    if let Some(sx) = best_x {
        let left_peak = col_counts[..sx].iter().copied().max().unwrap_or(0);
        let right_peak = col_counts[sx + 1..].iter().copied().max().unwrap_or(0);
        let is_valley = best_val < left_peak.min(right_peak) && best_val * 2 <= crop.height;
        if is_valley {
            let right_start = if best_val == 0 || sx + 1 + min_glyph_w <= crop.width {
                sx + 1
            } else {
                sx
            };
            let left_raw = crop.crop(Rect::new(0, 0, sx as i32, crop.height as i32));
            let right_raw = crop.crop(Rect::new(
                right_start as i32,
                0,
                (crop.width - right_start) as i32,
                crop.height as i32,
            ));
            let left_bb = bounding_rect(&left_raw);
            let right_bb = bounding_rect(&right_raw);
            if !left_bb.is_empty() && !right_bb.is_empty() {
                split_wide_glyph(left_raw.crop(left_bb), scale, depth + 1, out);
                split_wide_glyph(right_raw.crop(right_bb), scale, depth + 1, out);
                return;
            }
        }
    }

    out.push(crop);
}

/// Resize a narrow glyph preserving aspect ratio to height `DIGIT_H`, centered horizontally
/// on a zero-padded `DIGIT_W x DIGIT_H` canvas.
fn pad_narrow_centered(crop: &ImageGray) -> ImageGray {
    let target_w = ((crop.width as f32 * DIGIT_H as f32) / crop.height.max(1) as f32)
        .round()
        .clamp(1.0, DIGIT_W as f32) as usize;
    let resized = resize_gray(crop, target_w, DIGIT_H, Interpolation::Area);
    let mut canvas = ImageGray::new(DIGIT_W, DIGIT_H, 0);
    let x_off = (DIGIT_W - target_w) / 2;
    for y in 0..DIGIT_H {
        let src_row = y * target_w;
        let dst_row = y * DIGIT_W + x_off;
        canvas.data[dst_row..dst_row + target_w]
            .copy_from_slice(&resized.data[src_row..src_row + target_w]);
    }
    canvas
}

fn normalize_vec(bytes: &[u8]) -> ([f32; DIGIT_LEN], f32) {
    let len = bytes.len().min(DIGIT_LEN);
    let n = len as f32;
    let mean = bytes[..len].iter().map(|&b| b as f32).sum::<f32>() / n.max(1.0);
    let mut out = [0.0f32; DIGIT_LEN];
    let mut sum2 = 0.0f32;
    for (dst, &b) in out.iter_mut().zip(&bytes[..len]) {
        let v = b as f32 - mean;
        sum2 += v * v;
        *dst = v;
    }
    (out, sum2.sqrt())
}
