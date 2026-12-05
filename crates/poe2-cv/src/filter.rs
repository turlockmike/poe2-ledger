use crate::{ImageF32, ImageGray};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuringElement {
    Rect,
    Ellipse,
}

/// Integral image with size (width + 1) x (height + 1), matching OpenCV `Cv2.Integral`.
pub fn integral_gray(img: &ImageGray) -> Vec<u64> {
    let iw = img.width + 1;
    let ih = img.height + 1;
    let mut sum = vec![0u64; iw * ih];
    for y in 0..img.height {
        let mut row_sum = 0u64;
        for x in 0..img.width {
            row_sum += img.data[y * img.width + x] as u64;
            sum[(y + 1) * iw + (x + 1)] = sum[y * iw + (x + 1)] + row_sum;
        }
    }
    sum
}

/// Fast O(1)-per-pixel box blur via integral image (border clamped).
pub fn box_blur_gray(img: &ImageGray, ksize: usize) -> ImageGray {
    if ksize <= 1 || img.is_empty() {
        return img.clone();
    }
    let r = (ksize / 2) as isize;
    let integ = integral_gray(img);
    let iw = img.width + 1;
    let mut out = vec![0u8; img.width * img.height];
    for y in 0..img.height {
        let y0 = (y as isize - r).max(0) as usize;
        let y1 = (y as isize + r + 1).min(img.height as isize) as usize;
        for x in 0..img.width {
            let x0 = (x as isize - r).max(0) as usize;
            let x1 = (x as isize + r + 1).min(img.width as isize) as usize;
            let s = integ[y1 * iw + x1] + integ[y0 * iw + x0]
                - integ[y0 * iw + x1]
                - integ[y1 * iw + x0];
            let area = ((y1 - y0) * (x1 - x0)) as u64;
            out[y * img.width + x] = ((s + area / 2) / area).min(255) as u8;
        }
    }
    ImageGray {
        width: img.width,
        height: img.height,
        data: out,
    }
}

/// Separable Gaussian blur matching OpenCV sigma rule when sigma <= 0.
pub fn gaussian_blur_gray(img: &ImageGray, ksize: usize, sigma: f64) -> ImageGray {
    if ksize <= 1 || img.is_empty() {
        return img.clone();
    }
    let k = if ksize.is_multiple_of(2) { ksize + 1 } else { ksize };
    let r = (k / 2) as isize;
    let s = if sigma <= 0.0 {
        0.3 * ((k as f64 - 1.0) * 0.5 - 1.0) + 0.8
    } else {
        sigma
    };
    let mut kernel = vec![0.0f64; k];
    let mut ksum = 0.0;
    for (i, slot) in kernel.iter_mut().enumerate().take(k) {
        let d = i as f64 - r as f64;
        let v = (-d * d / (2.0 * s * s)).exp();
        *slot = v;
        ksum += v;
    }
    for v in &mut kernel {
        *v /= ksum;
    }

    let mut tmp = vec![0.0f64; img.width * img.height];
    for y in 0..img.height {
        let row = y * img.width;
        for x in 0..img.width {
            let mut acc = 0.0;
            for (ki, &kv) in kernel.iter().enumerate() {
                let sx = (x as isize + ki as isize - r).clamp(0, img.width as isize - 1) as usize;
                acc += img.data[row + sx] as f64 * kv;
            }
            tmp[row + x] = acc;
        }
    }

    let mut out = vec![0u8; img.width * img.height];
    for y in 0..img.height {
        let row = y * img.width;
        for x in 0..img.width {
            let mut acc = 0.0;
            for (ki, &kv) in kernel.iter().enumerate() {
                let sy = (y as isize + ki as isize - r).clamp(0, img.height as isize - 1) as usize;
                acc += tmp[sy * img.width + x] * kv;
            }
            out[row + x] = acc.round().clamp(0.0, 255.0) as u8;
        }
    }
    ImageGray {
        width: img.width,
        height: img.height,
        data: out,
    }
}

/// 3x3 Sobel X derivative (f32).
pub fn sobel_x_gray(img: &ImageGray) -> ImageF32 {
    let mut out = ImageF32::new(img.width, img.height, 0.0);
    if img.is_empty() {
        return out;
    }
    for y in 0..img.height {
        let ym = y.saturating_sub(1);
        let yp = (y + 1).min(img.height - 1);
        for x in 0..img.width {
            let xm = x.saturating_sub(1);
            let xp = (x + 1).min(img.width - 1);
            let gx = -(img.get(xm, ym) as f32) + (img.get(xp, ym) as f32)
                - 2.0 * (img.get(xm, y) as f32)
                + 2.0 * (img.get(xp, y) as f32)
                - (img.get(xm, yp) as f32)
                + (img.get(xp, yp) as f32);
            out.set(x, y, gx);
        }
    }
    out
}

/// 3x3 Sobel Y derivative (f32).
pub fn sobel_y_gray(img: &ImageGray) -> ImageF32 {
    let mut out = ImageF32::new(img.width, img.height, 0.0);
    if img.is_empty() {
        return out;
    }
    for y in 0..img.height {
        let ym = y.saturating_sub(1);
        let yp = (y + 1).min(img.height - 1);
        for x in 0..img.width {
            let xm = x.saturating_sub(1);
            let xp = (x + 1).min(img.width - 1);
            let gy = -(img.get(xm, ym) as f32) - 2.0 * (img.get(x, ym) as f32)
                - (img.get(xp, ym) as f32)
                + (img.get(xm, yp) as f32)
                + 2.0 * (img.get(x, yp) as f32)
                + (img.get(xp, yp) as f32);
            out.set(x, y, gy);
        }
    }
    out
}

fn make_offsets(shape: StructuringElement, kw: usize, kh: usize) -> Vec<(isize, isize)> {
    let rx = (kw / 2) as isize;
    let ry = (kh / 2) as isize;
    let mut offsets = Vec::new();
    for dy in -ry..=(kh as isize - 1 - ry) {
        for dx in -rx..=(kw as isize - 1 - rx) {
            let include = match shape {
                StructuringElement::Rect => true,
                StructuringElement::Ellipse => {
                    let ax = (kw as f64 * 0.5).max(0.5);
                    let ay = (kh as f64 * 0.5).max(0.5);
                    (dx as f64 / ax).powi(2) + (dy as f64 / ay).powi(2) <= 1.0
                }
            };
            if include {
                offsets.push((dx, dy));
            }
        }
    }
    offsets
}

pub fn dilate_gray(img: &ImageGray, shape: StructuringElement, kw: usize, kh: usize) -> ImageGray {
    if img.is_empty() || kw == 0 || kh == 0 {
        return img.clone();
    }
    let offsets = make_offsets(shape, kw, kh);
    let mut out = vec![0u8; img.width * img.height];
    for y in 0..img.height {
        for x in 0..img.width {
            let mut m = 0u8;
            for &(dx, dy) in &offsets {
                let sx = x as isize + dx;
                let sy = y as isize + dy;
                if sx >= 0 && sy >= 0 && sx < img.width as isize && sy < img.height as isize {
                    m = m.max(img.data[sy as usize * img.width + sx as usize]);
                }
            }
            out[y * img.width + x] = m;
        }
    }
    ImageGray {
        width: img.width,
        height: img.height,
        data: out,
    }
}

pub fn erode_gray(img: &ImageGray, shape: StructuringElement, kw: usize, kh: usize) -> ImageGray {
    if img.is_empty() || kw == 0 || kh == 0 {
        return img.clone();
    }
    let offsets = make_offsets(shape, kw, kh);
    let mut out = vec![255u8; img.width * img.height];
    for y in 0..img.height {
        for x in 0..img.width {
            let mut m = 255u8;
            for &(dx, dy) in &offsets {
                let sx = x as isize + dx;
                let sy = y as isize + dy;
                if sx >= 0 && sy >= 0 && sx < img.width as isize && sy < img.height as isize {
                    m = m.min(img.data[sy as usize * img.width + sx as usize]);
                }
            }
            out[y * img.width + x] = m;
        }
    }
    ImageGray {
        width: img.width,
        height: img.height,
        data: out,
    }
}
