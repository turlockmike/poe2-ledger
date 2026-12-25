//! Windows HDR linear-gain normalization for PoE2 1440p captures and templates.
//!
//! When Windows Auto-HDR / HDR SDR-content brightness scales the desktop composition buffer,
//! pixel radiances undergo a multiplicative linear-light gain `g` before sRGB encoding
//! (`srgb_out = linear_to_srgb(srgb_to_linear(srgb_in) * g)`). That non-linear shift in
//! 8-bit sRGB space degrades normalized cross-correlation (NCC) icon matching and fixed
//! white/gold luminance thresholds in `StackDigitReader`.
//!
//! This module provides:
//! - Exact IEC 61966-2-1 sRGB ↔ linear-light conversion backed by a 256-entry LUT.
//! - Gain-invariant detection of PoE2's navy item-cell background to estimate `g`.
//! - Fast 256-entry LUT `apply_gain` / `undo_gain` transforms for BGR and grayscale images.

use crate::{ImageBgr, ImageGray, Rect};
use std::sync::OnceLock;

/// Reference SDR BGR color for PoE2's navy item-cell background (`[B, G, R]`).
pub const DEFAULT_NAVY_REF_BGR: [u8; 3] = [38, 22, 14];

/// Minimum gain difference from `1.0` before a frame is classified as HDR-shifted.
pub const HDR_GAIN_EPSILON: f32 = 0.05;

/// Minimum number of navy item-cell background pixels required for a reliable gain estimate.
pub const MIN_NAVY_SAMPLES: usize = 32;

/// Sane lower/upper bounds for estimated linear-light HDR gain.
pub const MIN_HDR_GAIN: f32 = 0.15;
pub const MAX_HDR_GAIN: f32 = 6.0;

/// Result of estimating Windows HDR linear-light gain from a captured frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HdrGainEstimate {
    /// Estimated multiplicative linear-light gain (`1.0` = standard SDR).
    pub gain: f32,
    /// Number of navy item-cell background pixels sampled.
    pub sample_count: usize,
    /// Median observed linear blue radiance across sampled navy pixels.
    pub median_linear_blue: f32,
    /// True when `|gain - 1.0| >= HDR_GAIN_EPSILON`.
    pub is_hdr: bool,
}

static SRGB_TO_LINEAR_LUT: OnceLock<[f32; 256]> = OnceLock::new();

/// Exact 256-entry IEC 61966-2-1 sRGB byte (`0..=255`) → linear light (`0.0..=1.0`) table.
pub fn srgb_to_linear_lut() -> &'static [f32; 256] {
    SRGB_TO_LINEAR_LUT.get_or_init(|| {
        let mut lut = [0.0f32; 256];
        for (i, slot) in lut.iter_mut().enumerate() {
            let c = i as f32 / 255.0;
            *slot = if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
        }
        lut
    })
}

/// Convert an 8-bit sRGB channel value to linear light in `[0.0, 1.0]`.
#[inline]
pub fn srgb_to_linear(v: u8) -> f32 {
    srgb_to_linear_lut()[v as usize]
}

/// Convert a linear-light radiance value in `[0.0, 1.0]` back to an 8-bit sRGB byte.
#[inline]
pub fn linear_to_srgb(linear: f32) -> u8 {
    let l = linear.clamp(0.0, 1.0);
    let s = if l <= 0.003_130_8 {
        12.92 * l
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Precompute a 256-entry `u8 -> u8` sRGB transfer LUT for multiplicative linear `gain`.
pub fn build_gain_lut(gain: f32) -> [u8; 256] {
    let g = if gain.is_finite() && gain > 0.0 {
        gain
    } else {
        1.0
    };
    let s2l = srgb_to_linear_lut();
    let mut lut = [0u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        *slot = linear_to_srgb(s2l[i] * g);
    }
    lut
}

/// Classify whether a pixel belongs to PoE2's navy item-cell background in gain-invariant linear light.
///
/// Multiplying `(l_b, l_g, l_r)` by any positive linear HDR gain `g` cancels out of channel
/// ratios (`l_b / l_r` and `l_b / l_g`), so navy background detection remains accurate across
/// both dim and bright Windows HDR brightness settings.
#[inline]
pub fn is_navy_cell_pixel_linear(bgr: [u8; 3]) -> bool {
    let s2l = srgb_to_linear_lut();
    let l_b = s2l[bgr[0] as usize];
    let l_g = s2l[bgr[1] as usize];
    let l_r = s2l[bgr[2] as usize];
    // Exclude near-black noise and near-white highlights; enforce PoE2 navy blue dominance.
    (0.0015..=0.80).contains(&l_b)
        && l_b >= l_r * 2.4
        && l_b >= l_g * 1.45
        && l_g >= l_r * 1.1
}

/// Estimate linear-light HDR gain from PoE2's navy item-cell background pixels in `frame`.
///
/// Pass `sample_rect = Some(roi)` to restrict sampling to a known stash/inventory/grid area,
/// or `None` to scan the entire frame. Returns `None` when fewer than [`MIN_NAVY_SAMPLES`] navy
/// background pixels are found.
pub fn estimate_hdr_gain(frame: &ImageBgr, sample_rect: Option<Rect>) -> Option<HdrGainEstimate> {
    estimate_hdr_gain_with_ref(frame, sample_rect, DEFAULT_NAVY_REF_BGR)
}

/// Estimate linear-light HDR gain against an explicit SDR navy reference color (`[B, G, R]`).
pub fn estimate_hdr_gain_with_ref(
    frame: &ImageBgr,
    sample_rect: Option<Rect>,
    ref_navy_bgr: [u8; 3],
) -> Option<HdrGainEstimate> {
    if frame.is_empty() {
        return None;
    }
    let roi = sample_rect
        .unwrap_or_else(|| frame.bounds())
        .intersect(frame.bounds());
    if roi.is_empty() {
        return None;
    }
    let ref_l_b = srgb_to_linear(ref_navy_bgr[0]);
    if ref_l_b <= 1e-6 {
        return None;
    }

    let s2l = srgb_to_linear_lut();
    let mut blue_samples: Vec<f32> = Vec::new();
    for y in roi.y..roi.bottom() {
        let row = y as usize * frame.width;
        for x in roi.x..roi.right() {
            let idx = (row + x as usize) * 3;
            let p = [frame.data[idx], frame.data[idx + 1], frame.data[idx + 2]];
            if is_navy_cell_pixel_linear(p) {
                blue_samples.push(s2l[p[0] as usize]);
            }
        }
    }

    if blue_samples.len() < MIN_NAVY_SAMPLES {
        return None;
    }
    blue_samples.sort_by(|a, b| a.total_cmp(b));
    let median_linear_blue = blue_samples[blue_samples.len() / 2];
    let gain = (median_linear_blue / ref_l_b).clamp(MIN_HDR_GAIN, MAX_HDR_GAIN);
    let is_hdr = (gain - 1.0).abs() >= HDR_GAIN_EPSILON;
    Some(HdrGainEstimate {
        gain,
        sample_count: blue_samples.len(),
        median_linear_blue,
        is_hdr,
    })
}

/// Apply multiplicative linear-light `gain` to a BGR image (e.g. adapting SDR icon templates
/// to match an HDR capture, or simulating HDR exposure in offline tests).
pub fn apply_gain(img: &ImageBgr, gain: f32) -> ImageBgr {
    if !gain.is_finite() || gain <= 0.0 || (gain - 1.0).abs() < 1e-4 {
        return img.clone();
    }
    let lut = build_gain_lut(gain);
    let data = img.data.iter().map(|&v| lut[v as usize]).collect();
    ImageBgr {
        width: img.width,
        height: img.height,
        data,
    }
}

/// Undo multiplicative linear-light `gain` (`1.0 / gain`) on an HDR BGR frame, normalizing it
/// back to SDR space for NCC icon matching and `StackDigitReader`.
pub fn undo_gain(img: &ImageBgr, gain: f32) -> ImageBgr {
    if !gain.is_finite() || gain <= 0.0 || (gain - 1.0).abs() < 1e-4 {
        return img.clone();
    }
    apply_gain(img, 1.0 / gain)
}

/// Apply multiplicative linear-light `gain` to an 8-bit grayscale image via the 256-entry LUT.
pub fn apply_gain_gray(img: &ImageGray, gain: f32) -> ImageGray {
    if !gain.is_finite() || gain <= 0.0 || (gain - 1.0).abs() < 1e-4 {
        return img.clone();
    }
    let lut = build_gain_lut(gain);
    let data = img.data.iter().map(|&v| lut[v as usize]).collect();
    ImageGray {
        width: img.width,
        height: img.height,
        data,
    }
}

/// Undo multiplicative linear-light `gain` (`1.0 / gain`) on an 8-bit grayscale image.
pub fn undo_gain_gray(img: &ImageGray, gain: f32) -> ImageGray {
    if !gain.is_finite() || gain <= 0.0 || (gain - 1.0).abs() < 1e-4 {
        return img.clone();
    }
    apply_gain_gray(img, 1.0 / gain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MatchMethod, match_template_bgr, min_max_loc};

    #[test]
    fn srgb_linear_roundtrip_is_exact_across_all_256_bytes() {
        for v in 0u8..=255 {
            let lin = srgb_to_linear(v);
            assert!((0.0..=1.0).contains(&lin));
            let back = linear_to_srgb(lin);
            assert_eq!(back, v, "roundtrip mismatch at {v}: linear={lin}");
        }
        // Strictly monotonic
        let lut = srgb_to_linear_lut();
        for i in 1..256 {
            assert!(lut[i] > lut[i - 1], "LUT must be strictly increasing at {i}");
        }
    }

    #[test]
    fn estimate_hdr_gain_recovers_sdr_bright_hdr_and_dim_hdr() {
        // Build a synthetic PoE2 cell canvas with navy background + bright gold item patch
        let mut sdr = ImageBgr::new(64, 64, DEFAULT_NAVY_REF_BGR);
        for y in 20..44 {
            for x in 20..44 {
                sdr.set(x, y, [70, 175, 225]); // gold icon art (must be ignored by navy classifier)
            }
        }

        // SDR baseline -> gain ~ 1.0, is_hdr == false
        let est_sdr = estimate_hdr_gain(&sdr, None).expect("SDR navy estimate");
        assert!((est_sdr.gain - 1.0).abs() < 0.03, "got {:?}", est_sdr);
        assert!(!est_sdr.is_hdr);

        // Bright HDR (2.4x linear radiance)
        let hdr_bright = apply_gain(&sdr, 2.4);
        let est_bright = estimate_hdr_gain(&hdr_bright, None).expect("bright HDR estimate");
        assert!(est_bright.is_hdr);
        assert!(
            (est_bright.gain - 2.4).abs() < 0.12,
            "expected ~2.4x gain, got {:?}",
            est_bright
        );

        // Dim HDR (0.5x linear radiance)
        let hdr_dim = apply_gain(&sdr, 0.5);
        let est_dim = estimate_hdr_gain(&hdr_dim, None).expect("dim HDR estimate");
        assert!(est_dim.is_hdr);
        assert!(
            (est_dim.gain - 0.5).abs() < 0.06,
            "expected ~0.5x gain, got {:?}",
            est_dim
        );
    }

    #[test]
    fn undo_gain_restores_sdr_pixels_and_ncc_template_match() {
        let mut tmpl = ImageBgr::new(24, 24, DEFAULT_NAVY_REF_BGR);
        for y in 4..20 {
            for x in 4..20 {
                let d = (x as i32 - 12).abs() + (y as i32 - 12).abs();
                if d <= 8 {
                    tmpl.set(x, y, [40 + (d * 10) as u8, 120, 180 - (d * 8) as u8]);
                }
            }
        }
        let mut canvas = ImageBgr::new(64, 64, DEFAULT_NAVY_REF_BGR);
        for y in 0..24 {
            for x in 0..24 {
                canvas.set(x + 18, y + 20, tmpl.get(x, y));
            }
        }

        let hdr_canvas = apply_gain(&canvas, 2.5);
        let est = estimate_hdr_gain(&hdr_canvas, None).expect("estimate gain");
        let restored = undo_gain(&hdr_canvas, est.gain);

        let score_map = match_template_bgr(&restored, &tmpl, MatchMethod::CcoeffNormed);
        let mm = min_max_loc(&score_map);
        assert_eq!((mm.max_loc.x, mm.max_loc.y), (18, 20));
        assert!(
            mm.max_val > 0.99,
            "restored HDR frame must match SDR template cleanly, got {:.4}",
            mm.max_val
        );

        // Grayscale roundtrip check
        let g = ImageGray::from_vec(4, 1, vec![40, 100, 180, 210]).unwrap();
        let g_hdr = apply_gain_gray(&g, 1.8);
        let g_back = undo_gain_gray(&g_hdr, 1.8);
        for (orig, back) in g.data.iter().zip(&g_back.data) {
            if *orig <= 180 {
                assert!(
                    orig.abs_diff(*back) <= 2,
                    "gray roundtrip drift: {orig} -> {back}"
                );
            }
        }
    }

    #[test]
    fn estimate_hdr_gain_returns_none_on_non_navy_frames() {
        let solid_grey = ImageBgr::new(64, 64, [90, 90, 90]);
        assert!(estimate_hdr_gain(&solid_grey, None).is_none());
        let solid_red = ImageBgr::new(64, 64, [15, 20, 180]);
        assert!(estimate_hdr_gain(&solid_red, None).is_none());
    }
}
