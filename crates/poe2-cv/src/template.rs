use rustfft::{FftPlanner, num_complex::Complex};
use std::cell::RefCell;

use crate::{ImageBgr, ImageF32, ImageGray, Point};

thread_local! {
    static FFT_PLANNER_F32: RefCell<FftPlanner<f32>> = RefCell::new(FftPlanner::new());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchMethod {
    CcoeffNormed,
    CcorrNormed,
    SqdiffNormed,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinMaxLoc {
    pub min_val: f64,
    pub max_val: f64,
    pub min_loc: Point,
    pub max_loc: Point,
}

pub fn min_max_loc(map: &ImageF32) -> MinMaxLoc {
    let mut min_val = f64::INFINITY;
    let mut max_val = f64::NEG_INFINITY;
    let mut min_loc = Point::default();
    let mut max_loc = Point::default();
    for y in 0..map.height {
        let row = y * map.width;
        for x in 0..map.width {
            let v = map.data[row + x] as f64;
            if v < min_val {
                min_val = v;
                min_loc = Point::new(x as i32, y as i32);
            }
            if v > max_val {
                max_val = v;
                max_loc = Point::new(x as i32, y as i32);
            }
        }
    }
    MinMaxLoc {
        min_val,
        max_val,
        min_loc,
        max_loc,
    }
}

/// Cache-blocked 2D transpose (`w × h` -> `h × w`) so column FFTs stay L1-cache-friendly.
fn transpose_complex(src: &[Complex<f32>], dst: &mut [Complex<f32>], w: usize, h: usize) {
    const TILE: usize = 16;
    let mut y0 = 0;
    while y0 < h {
        let y1 = (y0 + TILE).min(h);
        let mut x0 = 0;
        while x0 < w {
            let x1 = (x0 + TILE).min(w);
            for y in y0..y1 {
                let srow = y * w;
                for x in x0..x1 {
                    dst[x * h + y] = src[srow + x];
                }
            }
            x0 += TILE;
        }
        y0 += TILE;
    }
}

/// Fast 2D cross-correlation via cached `Complex<f32>` separable 1D FFTs with zero-row skipping
/// and cache-blocked transposes: `out[y, x] = sum_{ty, tx} img[y+ty, x+tx] * tmpl[ty, tx]`.
fn correlate_2d_fft(
    img: &[f64],
    iw: usize,
    ih: usize,
    tmpl: &[f64],
    tw: usize,
    th: usize,
) -> Vec<f64> {
    let ow = iw - tw + 1;
    let oh = ih - th + 1;
    let fw = iw.next_power_of_two();
    let fh = ih.next_power_of_two();

    let (fft_row, fft_col, ifft_row, ifft_col) = FFT_PLANNER_F32.with(|cell| {
        let mut planner = cell.borrow_mut();
        (
            planner.plan_fft_forward(fw),
            planner.plan_fft_forward(fh),
            planner.plan_fft_inverse(fw),
            planner.plan_fft_inverse(fh),
        )
    });

    let scratch_len = fft_row
        .get_inplace_scratch_len()
        .max(fft_col.get_inplace_scratch_len())
        .max(ifft_row.get_inplace_scratch_len())
        .max(ifft_col.get_inplace_scratch_len());
    let mut scratch = vec![Complex::new(0.0f32, 0.0f32); scratch_len];

    let mut a = vec![Complex::new(0.0f32, 0.0f32); fw * fh];
    let mut b = vec![Complex::new(0.0f32, 0.0f32); fw * fh];

    for y in 0..ih {
        let dst = &mut a[y * fw..y * fw + iw];
        let src = &img[y * iw..(y + 1) * iw];
        for (d, &s) in dst.iter_mut().zip(src.iter()) {
            d.re = s as f32;
        }
        fft_row.process_with_scratch(&mut a[y * fw..(y + 1) * fw], &mut scratch);
    }
    // Only FFT the `th` nonzero template rows (skips up to 90% zero-padded rows!)
    for y in 0..th {
        let dst = &mut b[y * fw..y * fw + tw];
        let src = &tmpl[y * tw..(y + 1) * tw];
        for (d, &s) in dst.iter_mut().zip(src.iter()) {
            d.re = s as f32;
        }
        fft_row.process_with_scratch(&mut b[y * fw..(y + 1) * fw], &mut scratch);
    }

    // Transpose -> contiguous column FFT -> multiply A * conj(B) -> contiguous column IFFT
    let mut at = vec![Complex::new(0.0f32, 0.0f32); fw * fh];
    let mut bt = vec![Complex::new(0.0f32, 0.0f32); fw * fh];
    transpose_complex(&a, &mut at, fw, fh);
    transpose_complex(&b, &mut bt, fw, fh);
    drop(b);

    for x in 0..fw {
        let acol = &mut at[x * fh..(x + 1) * fh];
        let bcol = &mut bt[x * fh..(x + 1) * fh];
        fft_col.process_with_scratch(acol, &mut scratch);
        fft_col.process_with_scratch(bcol, &mut scratch);
        for (av, bv) in acol.iter_mut().zip(bcol.iter()) {
            *av *= bv.conj();
        }
        ifft_col.process_with_scratch(acol, &mut scratch);
    }
    drop(bt);

    // Transpose back only the `oh` output rows we actually need!
    let scale = 1.0f64 / (fw * fh) as f64;
    let mut out = vec![0.0f64; ow * oh];
    let mut row_buf = vec![Complex::new(0.0f32, 0.0f32); fw];
    for y in 0..oh {
        for x in 0..fw {
            row_buf[x] = at[x * fh + y];
        }
        ifft_row.process_with_scratch(&mut row_buf, &mut scratch);
        let dst = &mut out[y * ow..(y + 1) * ow];
        for (d, rv) in dst.iter_mut().zip(row_buf.iter()) {
            *d = rv.re as f64 * scale;
        }
    }
    out
}

fn integral_f64(data: &[f64], w: usize, h: usize) -> (Vec<f64>, Vec<f64>) {
    let iw = w + 1;
    let mut s1 = vec![0.0f64; iw * (h + 1)];
    let mut s2 = vec![0.0f64; iw * (h + 1)];
    for y in 0..h {
        let mut r1 = 0.0;
        let mut r2 = 0.0;
        for x in 0..w {
            let v = data[y * w + x];
            r1 += v;
            r2 += v * v;
            s1[(y + 1) * iw + (x + 1)] = s1[y * iw + (x + 1)] + r1;
            s2[(y + 1) * iw + (x + 1)] = s2[y * iw + (x + 1)] + r2;
        }
    }
    (s1, s2)
}

#[inline]
fn rect_sum(integ: &[f64], iw: usize, x: usize, y: usize, tw: usize, th: usize) -> f64 {
    integ[(y + th) * iw + (x + tw)] + integ[y * iw + x]
        - integ[y * iw + (x + tw)]
        - integ[(y + th) * iw + x]
}

/// Template matching on grayscale images matching OpenCV `Cv2.MatchTemplate`.
pub fn match_template_gray(
    img: &ImageGray,
    tmpl: &ImageGray,
    method: MatchMethod,
) -> ImageF32 {
    if tmpl.width == 0 || tmpl.height == 0 || tmpl.width > img.width || tmpl.height > img.height {
        return ImageF32::new(0, 0, 0.0);
    }
    let ow = img.width - tmpl.width + 1;
    let oh = img.height - tmpl.height + 1;
    let tw = tmpl.width;
    let th = tmpl.height;
    let n = (tw * th) as f64;

    let img_f: Vec<f64> = img.data.iter().map(|&v| v as f64).collect();
    let mut tmpl_f: Vec<f64> = tmpl.data.iter().map(|&v| v as f64).collect();

    let tmpl_mean = tmpl_f.iter().sum::<f64>() / n;
    let tmpl_energy = match method {
        MatchMethod::CcoeffNormed => {
            let mut e = 0.0;
            for v in &mut tmpl_f {
                *v -= tmpl_mean;
                e += *v * *v;
            }
            e
        }
        MatchMethod::CcorrNormed | MatchMethod::SqdiffNormed => {
            tmpl_f.iter().map(|&v| v * v).sum::<f64>()
        }
    };

    let (s1, s2) = integral_f64(&img_f, img.width, img.height);
    let iw_int = img.width + 1;

    // Use FFT when direct work exceeds threshold
    let use_fft = tw * th >= 128 && ow * oh >= 64;
    let corr = if use_fft {
        correlate_2d_fft(&img_f, img.width, img.height, &tmpl_f, tw, th)
    } else {
        let mut c = vec![0.0f64; ow * oh];
        for y in 0..oh {
            for x in 0..ow {
                let mut acc = 0.0;
                for ty in 0..th {
                    let irow = (y + ty) * img.width + x;
                    let trow = ty * tw;
                    for tx in 0..tw {
                        acc += img_f[irow + tx] * tmpl_f[trow + tx];
                    }
                }
                c[y * ow + x] = acc;
            }
        }
        c
    };

    let mut out = ImageF32::new(ow, oh, 0.0);
    for y in 0..oh {
        for x in 0..ow {
            let sum_i = rect_sum(&s1, iw_int, x, y, tw, th);
            let sum_i2 = rect_sum(&s2, iw_int, x, y, tw, th);
            let num = corr[y * ow + x];
            let val = match method {
                MatchMethod::CcoeffNormed => {
                    let var_i = (sum_i2 - (sum_i * sum_i) / n).max(0.0);
                    let denom = (var_i * tmpl_energy).sqrt();
                    if denom > 1e-9 {
                        (num / denom).clamp(-1.0, 1.0)
                    } else {
                        0.0
                    }
                }
                MatchMethod::CcorrNormed => {
                    let denom = (sum_i2.max(0.0) * tmpl_energy).sqrt();
                    if denom > 1e-9 {
                        (num / denom).clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                }
                MatchMethod::SqdiffNormed => {
                    let denom = (sum_i2.max(0.0) * tmpl_energy).sqrt();
                    let sq = (sum_i2 - 2.0 * num + tmpl_energy).max(0.0);
                    if denom > 1e-9 {
                        (sq / denom).clamp(0.0, 1e6)
                    } else {
                        0.0
                    }
                }
            };
            out.set(x, y, val as f32);
        }
    }
    out
}

/// Masked template matching (`CcorrNormed` or `CcoeffNormed`) where mask != 0 selects active pixels.
pub fn match_template_gray_masked(
    img: &ImageGray,
    tmpl: &ImageGray,
    mask: &ImageGray,
    method: MatchMethod,
) -> ImageF32 {
    if tmpl.width == 0
        || tmpl.height == 0
        || tmpl.width > img.width
        || tmpl.height > img.height
        || mask.width != tmpl.width
        || mask.height != tmpl.height
    {
        return ImageF32::new(0, 0, 0.0);
    }
    let ow = img.width - tmpl.width + 1;
    let oh = img.height - tmpl.height + 1;
    let active: Vec<(usize, usize, f64)> = (0..tmpl.height)
        .flat_map(|ty| {
            (0..tmpl.width).filter_map(move |tx| {
                if mask.get(tx, ty) != 0 {
                    Some((tx, ty, tmpl.get(tx, ty) as f64))
                } else {
                    None
                }
            })
        })
        .collect();
    if active.is_empty() {
        return ImageF32::new(ow, oh, 0.0);
    }
    let n = active.len() as f64;
    let t_mean = active.iter().map(|a| a.2).sum::<f64>() / n;
    let t_energy_ccorr: f64 = active.iter().map(|a| a.2 * a.2).sum();
    let t_energy_ccoeff: f64 = active.iter().map(|a| (a.2 - t_mean).powi(2)).sum();

    let mut out = ImageF32::new(ow, oh, 0.0);
    for y in 0..oh {
        for x in 0..ow {
            let mut sum_i = 0.0;
            let mut sum_i2 = 0.0;
            let mut dot = 0.0;
            for &(tx, ty, tv) in &active {
                let iv = img.data[(y + ty) * img.width + (x + tx)] as f64;
                sum_i += iv;
                sum_i2 += iv * iv;
                dot += iv * tv;
            }
            let val = match method {
                MatchMethod::CcorrNormed => {
                    let denom = (sum_i2 * t_energy_ccorr).sqrt();
                    if denom > 1e-9 {
                        (dot / denom).clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                }
                MatchMethod::CcoeffNormed => {
                    let num = dot - sum_i * t_mean;
                    let var_i = (sum_i2 - (sum_i * sum_i) / n).max(0.0);
                    let denom = (var_i * t_energy_ccoeff).sqrt();
                    if denom > 1e-9 {
                        (num / denom).clamp(-1.0, 1.0)
                    } else {
                        0.0
                    }
                }
                MatchMethod::SqdiffNormed => {
                    let denom = (sum_i2 * t_energy_ccorr).sqrt();
                    let sq = (sum_i2 - 2.0 * dot + t_energy_ccorr).max(0.0);
                    if denom > 1e-9 {
                        sq / denom
                    } else {
                        0.0
                    }
                }
            };
            out.set(x, y, val as f32);
        }
    }
    out
}

/// 3-channel BGR template matching matching OpenCV multi-channel `MatchTemplate`.
pub fn match_template_bgr(img: &ImageBgr, tmpl: &ImageBgr, method: MatchMethod) -> ImageF32 {
    if tmpl.width == 0 || tmpl.height == 0 || tmpl.width > img.width || tmpl.height > img.height {
        return ImageF32::new(0, 0, 0.0);
    }
    let ow = img.width - tmpl.width + 1;
    let oh = img.height - tmpl.height + 1;
    let tw = tmpl.width;
    let th = tmpl.height;
    let n = (tw * th) as f64;

    let mut num_total = vec![0.0f64; ow * oh];
    let mut denom_i_total = vec![0.0f64; ow * oh];
    let mut tmpl_energy_total = 0.0f64;

    for ch in 0..3 {
        let img_c: Vec<f64> = img.data.chunks_exact(3).map(|p| p[ch] as f64).collect();
        let mut tmpl_c: Vec<f64> = tmpl.data.chunks_exact(3).map(|p| p[ch] as f64).collect();
        let t_mean = tmpl_c.iter().sum::<f64>() / n;
        let t_e = match method {
            MatchMethod::CcoeffNormed => {
                let mut e = 0.0;
                for v in &mut tmpl_c {
                    *v -= t_mean;
                    e += *v * *v;
                }
                e
            }
            MatchMethod::CcorrNormed | MatchMethod::SqdiffNormed => {
                tmpl_c.iter().map(|&v| v * v).sum()
            }
        };
        tmpl_energy_total += t_e;

        let (s1, s2) = integral_f64(&img_c, img.width, img.height);
        let iw_int = img.width + 1;
        let use_fft = tw * th >= 128 && ow * oh >= 64;
        let corr = if use_fft {
            correlate_2d_fft(&img_c, img.width, img.height, &tmpl_c, tw, th)
        } else {
            let mut c = vec![0.0f64; ow * oh];
            for y in 0..oh {
                for x in 0..ow {
                    let mut acc = 0.0;
                    for ty in 0..th {
                        let irow = (y + ty) * img.width + x;
                        let trow = ty * tw;
                        for tx in 0..tw {
                            acc += img_c[irow + tx] * tmpl_c[trow + tx];
                        }
                    }
                    c[y * ow + x] = acc;
                }
            }
            c
        };

        for y in 0..oh {
            for x in 0..ow {
                let idx = y * ow + x;
                num_total[idx] += corr[idx];
                let sum_i = rect_sum(&s1, iw_int, x, y, tw, th);
                let sum_i2 = rect_sum(&s2, iw_int, x, y, tw, th);
                denom_i_total[idx] += match method {
                    MatchMethod::CcoeffNormed => (sum_i2 - (sum_i * sum_i) / n).max(0.0),
                    MatchMethod::CcorrNormed | MatchMethod::SqdiffNormed => sum_i2.max(0.0),
                };
            }
        }
    }

    let mut out = ImageF32::new(ow, oh, 0.0);
    for idx in 0..(ow * oh) {
        let denom = (denom_i_total[idx] * tmpl_energy_total).sqrt();
        let val = match method {
            MatchMethod::CcoeffNormed => {
                if denom > 1e-9 {
                    (num_total[idx] / denom).clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            }
            MatchMethod::CcorrNormed => {
                if denom > 1e-9 {
                    (num_total[idx] / denom).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }
            MatchMethod::SqdiffNormed => {
                let sq = (denom_i_total[idx] - 2.0 * num_total[idx] + tmpl_energy_total).max(0.0);
                if denom > 1e-9 {
                    sq / denom
                } else {
                    0.0
                }
            }
        };
        out.data[idx] = val as f32;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Connectivity, Interpolation, Rect, connected_components_with_stats, cvt_bgr_to_gray,
        cvt_bgr_to_hsv, draw_rect_filled_gray, resize_gray,
    };

    #[test]
    fn template_match_exact_peak_direct_and_fft() {
        // Test both small (direct) and large (FFT) template matching
        for (iw, ih, tw, th, px, py) in [(64, 48, 8, 8, 21, 13), (128, 96, 20, 20, 47, 31)] {
            let mut img = ImageGray::new(iw, ih, 30);
            let mut tmpl = ImageGray::new(tw, th, 30);
            for y in 0..th {
                for x in 0..tw {
                    let v = ((x * 17 + y * 31) % 200 + 20) as u8;
                    tmpl.set(x, y, v);
                    img.set(px + x, py + y, v);
                }
            }
            let map = match_template_gray(&img, &tmpl, MatchMethod::CcoeffNormed);
            let mm = min_max_loc(&map);
            assert_eq!(mm.max_loc, Point::new(px as i32, py as i32));
            assert!(
                mm.max_val > 0.999,
                "expected ~1.0 peak, got {}",
                mm.max_val
            );
        }
    }

    #[test]
    fn color_and_resize_and_cc_smoke() {
        let mut bgr = ImageBgr::new(20, 20, [0, 0, 255]); // pure red in BGR
        let hsv = cvt_bgr_to_hsv(&bgr);
        assert_eq!(hsv.get(5, 5), [0, 255, 255]);

        bgr.set(0, 0, [255, 255, 255]);
        let gray = cvt_bgr_to_gray(&bgr);
        assert_eq!(gray.get(0, 0), 255);
        assert_eq!(gray.get(5, 5), 76); // 0.299 * 255 ≈ 76

        let small = resize_gray(&gray, 10, 10, Interpolation::Area);
        assert_eq!((small.width, small.height), (10, 10));

        let mut bin = ImageGray::new(30, 30, 0);
        draw_rect_filled_gray(&mut bin, Rect::new(2, 3, 5, 6), 255);
        draw_rect_filled_gray(&mut bin, Rect::new(15, 10, 4, 4), 255);
        let (n, _labels, stats) = connected_components_with_stats(&bin, Connectivity::Eight);
        assert_eq!(n, 3);
        assert_eq!(stats.len(), 2);
        assert_eq!(stats[0].area, 30);
        assert_eq!(stats[1].area, 16);
    }
}
