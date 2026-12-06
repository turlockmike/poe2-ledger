//! Extra OpenCV-parity helpers: BGRA images, Cubic resize, f32 Gaussian blur, Otsu threshold,
//! and masked BGR template matching.

use crate::{ImageBgr, ImageF32, ImageGray, MatchMethod, Rect, cvt_bgr_to_gray};
use std::path::Path;

/// 8-bit 4-channel image in BGRA byte order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageBgra {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl ImageBgra {
    pub fn new(width: usize, height: usize, bgra: [u8; 4]) -> Self {
        let mut data = Vec::with_capacity(width * height * 4);
        for _ in 0..(width * height) {
            data.extend_from_slice(&bgra);
        }
        Self {
            width,
            height,
            data,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> [u8; 4] {
        let i = (y * self.width + x) * 4;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, bgra: [u8; 4]) {
        let i = (y * self.width + x) * 4;
        self.data[i..i + 4].copy_from_slice(&bgra);
    }

    pub fn alpha_channel(&self) -> ImageGray {
        let data = self.data.chunks_exact(4).map(|p| p[3]).collect();
        ImageGray {
            width: self.width,
            height: self.height,
            data,
        }
    }

    pub fn to_bgr_premultiplied(&self) -> ImageBgr {
        let mut data = Vec::with_capacity(self.width * self.height * 3);
        for p in self.data.chunks_exact(4) {
            let a = p[3] as f32 / 255.0;
            data.push((p[0] as f32 * a).round().clamp(0.0, 255.0) as u8);
            data.push((p[1] as f32 * a).round().clamp(0.0, 255.0) as u8);
            data.push((p[2] as f32 * a).round().clamp(0.0, 255.0) as u8);
        }
        ImageBgr {
            width: self.width,
            height: self.height,
            data,
        }
    }

    pub fn composite_over(&self, bg_bgr: [u8; 3]) -> ImageBgr {
        let mut data = Vec::with_capacity(self.width * self.height * 3);
        for p in self.data.chunks_exact(4) {
            let a = p[3] as f32 / 255.0;
            let inv = 1.0 - a;
            data.push((p[0] as f32 * a + bg_bgr[0] as f32 * inv).round().clamp(0.0, 255.0) as u8);
            data.push((p[1] as f32 * a + bg_bgr[1] as f32 * inv).round().clamp(0.0, 255.0) as u8);
            data.push((p[2] as f32 * a + bg_bgr[2] as f32 * inv).round().clamp(0.0, 255.0) as u8);
        }
        ImageBgr {
            width: self.width,
            height: self.height,
            data,
        }
    }

    pub fn to_gray(&self) -> ImageGray {
        let mut data = Vec::with_capacity(self.width * self.height);
        for p in self.data.chunks_exact(4) {
            let y = (p[0] as u32 * 1868 + p[1] as u32 * 9617 + p[2] as u32 * 4899 + 8192) >> 14;
            data.push(y.min(255) as u8);
        }
        ImageGray {
            width: self.width,
            height: self.height,
            data,
        }
    }
}

pub fn imread_bgra(path: impl AsRef<Path>) -> Result<(ImageBgra, usize), crate::CvError> {
    let dyn_img = image::open(path)?;
    let orig_channels = match dyn_img.color() {
        image::ColorType::L8 | image::ColorType::L16 => 1,
        image::ColorType::La8 | image::ColorType::La16 => 2,
        image::ColorType::Rgb8 | image::ColorType::Rgb16 | image::ColorType::Rgb32F => 3,
        _ => 4,
    };
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let raw = rgba.into_raw();
    let mut bgra = vec![0u8; raw.len()];
    for (dst, src) in bgra.chunks_exact_mut(4).zip(raw.chunks_exact(4)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = src[3];
    }
    Ok((
        ImageBgra {
            width: w as usize,
            height: h as usize,
            data: bgra,
        },
        orig_channels,
    ))
}

pub fn resize_bgra_area(src: &ImageBgra, dst_w: usize, dst_h: usize) -> ImageBgra {
    if dst_w == 0 || dst_h == 0 || src.is_empty() {
        return ImageBgra::new(dst_w, dst_h, [0, 0, 0, 0]);
    }
    if src.width == dst_w && src.height == dst_h {
        return src.clone();
    }
    let mut out = vec![0u8; dst_w * dst_h * 4];
    if dst_w > src.width || dst_h > src.height {
        // Bilinear fallback for upscaling
        let sx = src.width as f64 / dst_w as f64;
        let sy = src.height as f64 / dst_h as f64;
        for y in 0..dst_h {
            let fy = (y as f64 + 0.5) * sy - 0.5;
            let y0 = (fy.floor() as isize).clamp(0, src.height as isize - 1) as usize;
            let y1 = (y0 + 1).min(src.height - 1);
            let wy = (fy - fy.floor()).clamp(0.0, 1.0);
            for x in 0..dst_w {
                let fx = (x as f64 + 0.5) * sx - 0.5;
                let x0 = (fx.floor() as isize).clamp(0, src.width as isize - 1) as usize;
                let x1 = (x0 + 1).min(src.width - 1);
                let wx = (fx - fx.floor()).clamp(0.0, 1.0);
                let di = (y * dst_w + x) * 4;
                for c in 0..4 {
                    let v00 = src.data[(y0 * src.width + x0) * 4 + c] as f64;
                    let v10 = src.data[(y0 * src.width + x1) * 4 + c] as f64;
                    let v01 = src.data[(y1 * src.width + x0) * 4 + c] as f64;
                    let v11 = src.data[(y1 * src.width + x1) * 4 + c] as f64;
                    let val = (v00 + (v10 - v00) * wx) * (1.0 - wy)
                        + (v01 + (v11 - v01) * wx) * wy;
                    out[di + c] = val.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    } else {
        let sx = src.width as f64 / dst_w as f64;
        let sy = src.height as f64 / dst_h as f64;
        for y in 0..dst_h {
            let y0_f = y as f64 * sy;
            let y1_f = (y + 1) as f64 * sy;
            let iy0 = y0_f.floor() as usize;
            let iy1 = (y1_f.ceil() as usize).min(src.height);
            for x in 0..dst_w {
                let x0_f = x as f64 * sx;
                let x1_f = (x + 1) as f64 * sx;
                let ix0 = x0_f.floor() as usize;
                let ix1 = (x1_f.ceil() as usize).min(src.width);
                let mut sum = [0.0f64; 4];
                let mut wsum = 0.0f64;
                for py in iy0..iy1 {
                    let wy = ((py + 1) as f64).min(y1_f) - (py as f64).max(y0_f);
                    for px in ix0..ix1 {
                        let wx = ((px + 1) as f64).min(x1_f) - (px as f64).max(x0_f);
                        let w = wx * wy;
                        let si = (py * src.width + px) * 4;
                        for (c, s) in sum.iter_mut().enumerate() {
                            *s += src.data[si + c] as f64 * w;
                        }
                        wsum += w;
                    }
                }
                let di = (y * dst_w + x) * 4;
                if wsum > 0.0 {
                    for c in 0..4 {
                        out[di + c] = (sum[c] / wsum).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
    ImageBgra {
        width: dst_w,
        height: dst_h,
        data: out,
    }
}

pub fn warp_affine_bgra(
    src: &ImageBgra,
    m: [[f64; 3]; 2],
    dst_w: usize,
    dst_h: usize,
) -> ImageBgra {
    let mut out = vec![0u8; dst_w * dst_h * 4];
    let det = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    if det.abs() < 1e-12 || src.is_empty() {
        return ImageBgra {
            width: dst_w,
            height: dst_h,
            data: out,
        };
    }
    let inv_det = 1.0 / det;
    let ia = m[1][1] * inv_det;
    let ib = -m[0][1] * inv_det;
    let ic = -m[1][0] * inv_det;
    let id = m[0][0] * inv_det;

    for y in 0..dst_h {
        let dy = y as f64 - m[1][2];
        for x in 0..dst_w {
            let dx = x as f64 - m[0][2];
            let sx = ia * dx + ib * dy;
            let sy = ic * dx + id * dy;
            if sx < 0.0
                || sy < 0.0
                || sx > (src.width - 1) as f64
                || sy > (src.height - 1) as f64
            {
                continue;
            }
            let x0 = sx.floor() as usize;
            let y0 = sy.floor() as usize;
            let x1 = (x0 + 1).min(src.width - 1);
            let y1 = (y0 + 1).min(src.height - 1);
            let wx = sx - x0 as f64;
            let wy = sy - y0 as f64;
            let di = (y * dst_w + x) * 4;
            for c in 0..4 {
                let v00 = src.data[(y0 * src.width + x0) * 4 + c] as f64;
                let v10 = src.data[(y0 * src.width + x1) * 4 + c] as f64;
                let v01 = src.data[(y1 * src.width + x0) * 4 + c] as f64;
                let v11 = src.data[(y1 * src.width + x1) * 4 + c] as f64;
                let val = (v00 * (1.0 - wx) + v10 * wx) * (1.0 - wy)
                    + (v01 * (1.0 - wx) + v11 * wx) * wy;
                out[di + c] = val.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    ImageBgra {
        width: dst_w,
        height: dst_h,
        data: out,
    }
}

/// OpenCV bicubic kernel (a = -0.75).
#[inline]
fn cubic_weights(t: f64) -> [f64; 4] {
    const A: f64 = -0.75;
    let w0 = ((A * (t + 1.0) - 5.0 * A) * (t + 1.0) + 8.0 * A) * (t + 1.0) - 4.0 * A;
    let w1 = ((A + 2.0) * t - (A + 3.0)) * t * t + 1.0;
    let w2 = ((A + 2.0) * (1.0 - t) - (A + 3.0)) * (1.0 - t) * (1.0 - t) + 1.0;
    let w3 = 1.0 - w0 - w1 - w2;
    [w0, w1, w2, w3]
}

pub fn resize_gray_cubic(src: &ImageGray, dst_w: usize, dst_h: usize) -> ImageGray {
    if dst_w == 0 || dst_h == 0 || src.is_empty() {
        return ImageGray::new(dst_w, dst_h, 0);
    }
    let sx = src.width as f64 / dst_w as f64;
    let sy = src.height as f64 / dst_h as f64;
    let mut out = vec![0u8; dst_w * dst_h];
    for y in 0..dst_h {
        let fy = (y as f64 + 0.5) * sy - 0.5;
        let iy = fy.floor() as isize;
        let wy = cubic_weights(fy - iy as f64);
        for x in 0..dst_w {
            let fx = (x as f64 + 0.5) * sx - 0.5;
            let ix = fx.floor() as isize;
            let wx = cubic_weights(fx - ix as f64);
            let mut acc = 0.0;
            for (ky, &wky) in wy.iter().enumerate() {
                let py = (iy + ky as isize - 1).clamp(0, src.height as isize - 1) as usize;
                let row = py * src.width;
                let mut row_acc = 0.0;
                for (kx, &wkx) in wx.iter().enumerate() {
                    let px = (ix + kx as isize - 1).clamp(0, src.width as isize - 1) as usize;
                    row_acc += src.data[row + px] as f64 * wkx;
                }
                acc += row_acc * wky;
            }
            out[y * dst_w + x] = acc.round().clamp(0.0, 255.0) as u8;
        }
    }
    ImageGray {
        width: dst_w,
        height: dst_h,
        data: out,
    }
}

pub fn resize_bgr_cubic(src: &ImageBgr, dst_w: usize, dst_h: usize) -> ImageBgr {
    if dst_w == 0 || dst_h == 0 || src.is_empty() {
        return ImageBgr::new(dst_w, dst_h, [0, 0, 0]);
    }
    let sx = src.width as f64 / dst_w as f64;
    let sy = src.height as f64 / dst_h as f64;
    let mut out = vec![0u8; dst_w * dst_h * 3];
    for y in 0..dst_h {
        let fy = (y as f64 + 0.5) * sy - 0.5;
        let iy = fy.floor() as isize;
        let wy = cubic_weights(fy - iy as f64);
        for x in 0..dst_w {
            let fx = (x as f64 + 0.5) * sx - 0.5;
            let ix = fx.floor() as isize;
            let wx = cubic_weights(fx - ix as f64);
            let mut acc = [0.0f64; 3];
            for (ky, &wky) in wy.iter().enumerate() {
                let py = (iy + ky as isize - 1).clamp(0, src.height as isize - 1) as usize;
                let mut row_acc = [0.0f64; 3];
                for (kx, &wkx) in wx.iter().enumerate() {
                    let px = (ix + kx as isize - 1).clamp(0, src.width as isize - 1) as usize;
                    let si = (py * src.width + px) * 3;
                    row_acc[0] += src.data[si] as f64 * wkx;
                    row_acc[1] += src.data[si + 1] as f64 * wkx;
                    row_acc[2] += src.data[si + 2] as f64 * wkx;
                }
                acc[0] += row_acc[0] * wky;
                acc[1] += row_acc[1] * wky;
                acc[2] += row_acc[2] * wky;
            }
            let di = (y * dst_w + x) * 3;
            out[di] = acc[0].round().clamp(0.0, 255.0) as u8;
            out[di + 1] = acc[1].round().clamp(0.0, 255.0) as u8;
            out[di + 2] = acc[2].round().clamp(0.0, 255.0) as u8;
        }
    }
    ImageBgr {
        width: dst_w,
        height: dst_h,
        data: out,
    }
}

/// Separable Gaussian blur on `ImageF32` matching OpenCV `GaussianBlur(CV_32FC1, Size(0,0), sigma)`.
/// Uses `Reflect101` border reflection and auto-ksize `round(sigma * 8 + 1) | 1` when `ksize == 0`.
pub fn gaussian_blur_f32(img: &ImageF32, ksize: usize, sigma: f64) -> ImageF32 {
    if img.width == 0 || img.height == 0 {
        return img.clone();
    }
    let k = if ksize == 0 {
        ((sigma * 8.0 + 1.0).round() as usize) | 1
    } else {
        ksize | 1
    };
    let r = (k / 2) as isize;
    let mut kernel = vec![0.0f64; k];
    let mut ksum = 0.0;
    for (i, slot) in kernel.iter_mut().enumerate().take(k) {
        let d = i as f64 - r as f64;
        let v = (-d * d / (2.0 * sigma * sigma)).exp();
        *slot = v;
        ksum += v;
    }
    for v in &mut kernel {
        *v /= ksum;
    }

    #[inline]
    fn reflect101(mut i: isize, len: isize) -> usize {
        if len <= 1 {
            return 0;
        }
        while i < 0 || i >= len {
            if i < 0 {
                i = -i;
            }
            if i >= len {
                i = 2 * len - 2 - i;
            }
        }
        i as usize
    }

    let mut tmp = vec![0.0f32; img.width * img.height];
    for y in 0..img.height {
        let row = y * img.width;
        for x in 0..img.width {
            let mut acc = 0.0;
            for (ki, &kv) in kernel.iter().enumerate() {
                let sx = reflect101(x as isize + ki as isize - r, img.width as isize);
                acc += img.data[row + sx] as f64 * kv;
            }
            tmp[row + x] = acc as f32;
        }
    }

    let mut out = vec![0.0f32; img.width * img.height];
    for y in 0..img.height {
        let row = y * img.width;
        for x in 0..img.width {
            let mut acc = 0.0;
            for (ki, &kv) in kernel.iter().enumerate() {
                let sy = reflect101(y as isize + ki as isize - r, img.height as isize);
                acc += tmp[sy * img.width + x] as f64 * kv;
            }
            out[row + x] = acc as f32;
        }
    }
    ImageF32 {
        width: img.width,
        height: img.height,
        data: out,
    }
}

/// Otsu binary threshold matching OpenCV `Threshold(gray, 0, 255, Binary | Otsu)`.
pub fn threshold_otsu(img: &ImageGray) -> (u8, ImageGray) {
    let mut hist = [0u64; 256];
    for &v in &img.data {
        hist[v as usize] += 1;
    }
    let total = img.data.len() as f64;
    if total == 0.0 {
        return (0, img.clone());
    }
    let mut sum_all = 0.0;
    for (i, &c) in hist.iter().enumerate() {
        sum_all += i as f64 * c as f64;
    }
    let mut sum_bg = 0.0;
    let mut w_bg = 0.0;
    let mut best_var = -1.0;
    let mut best_t = 0u8;
    for (t, &c) in hist.iter().enumerate() {
        w_bg += c as f64;
        if w_bg == 0.0 {
            continue;
        }
        let w_fg = total - w_bg;
        if w_fg == 0.0 {
            break;
        }
        sum_bg += t as f64 * c as f64;
        let m_bg = sum_bg / w_bg;
        let m_fg = (sum_all - sum_bg) / w_fg;
        let var_between = w_bg * w_fg * (m_bg - m_fg).powi(2);
        if var_between > best_var {
            best_var = var_between;
            best_t = t as u8;
        }
    }
    let out = crate::threshold_binary(img, best_t, 255);
    (best_t, out)
}

/// Masked 3-channel BGR template matching (`CCoeffNormed` / `CcorrNormed`), matching OpenCV.
pub fn match_template_bgr_masked(
    img: &ImageBgr,
    tmpl: &ImageBgr,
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
    let stride = img.width * 3;
    let active: Vec<(usize, f32, f32, f32)> = (0..tmpl.height)
        .flat_map(|ty| {
            (0..tmpl.width).filter_map(move |tx| {
                if mask.get(tx, ty) != 0 {
                    let p = tmpl.get(tx, ty);
                    Some((
                        ty * stride + tx * 3,
                        p[0] as f32,
                        p[1] as f32,
                        p[2] as f32,
                    ))
                } else {
                    None
                }
            })
        })
        .collect();
    if active.is_empty() {
        return ImageF32::new(ow, oh, 0.0);
    }
    let n = active.len() as f32;
    let mut t_mean = [0.0f32; 3];
    for &(_, t0, t1, t2) in &active {
        t_mean[0] += t0;
        t_mean[1] += t1;
        t_mean[2] += t2;
    }
    for tm in &mut t_mean {
        *tm /= n;
    }
    let mut t_energy = 0.0f32;
    for &(_, t0, t1, t2) in &active {
        let vals = [t0, t1, t2];
        for c in 0..3 {
            let v = match method {
                MatchMethod::CcoeffNormed => vals[c] - t_mean[c],
                _ => vals[c],
            };
            t_energy += v * v;
        }
    }

    let img_data = img.data.as_slice();
    let mut out = ImageF32::new(ow, oh, 0.0);
    for y in 0..oh {
        let row_base = y * stride;
        for x in 0..ow {
            let base = row_base + x * 3;
            let mut s0 = 0.0f32;
            let mut s1 = 0.0f32;
            let mut s2 = 0.0f32;
            let mut q0 = 0.0f32;
            let mut q1 = 0.0f32;
            let mut q2 = 0.0f32;
            let mut d0 = 0.0f32;
            let mut d1 = 0.0f32;
            let mut d2 = 0.0f32;
            for &(off, t0, t1, t2) in &active {
                let si = base + off;
                let i0 = img_data[si] as f32;
                let i1 = img_data[si + 1] as f32;
                let i2 = img_data[si + 2] as f32;
                s0 += i0;
                s1 += i1;
                s2 += i2;
                q0 += i0 * i0;
                q1 += i1 * i1;
                q2 += i2 * i2;
                d0 += i0 * t0;
                d1 += i1 * t1;
                d2 += i2 * t2;
            }
            let val = match method {
                MatchMethod::CcoeffNormed => {
                    let num = (d0 - s0 * t_mean[0])
                        + (d1 - s1 * t_mean[1])
                        + (d2 - s2 * t_mean[2]);
                    let var_i = (q0 - (s0 * s0) / n).max(0.0)
                        + (q1 - (s1 * s1) / n).max(0.0)
                        + (q2 - (s2 * s2) / n).max(0.0);
                    let denom = (var_i * t_energy).sqrt();
                    if denom > 1e-6 {
                        (num / denom).clamp(-1.0, 1.0)
                    } else {
                        0.0
                    }
                }
                MatchMethod::CcorrNormed => {
                    let num = d0 + d1 + d2;
                    let s2_tot = q0 + q1 + q2;
                    let denom = (s2_tot * t_energy).sqrt();
                    if denom > 1e-6 {
                        (num / denom).clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                }
                MatchMethod::SqdiffNormed => {
                    let num = d0 + d1 + d2;
                    let s2_tot = q0 + q1 + q2;
                    let denom = (s2_tot * t_energy).sqrt();
                    let sq = (s2_tot - 2.0 * num + t_energy).max(0.0);
                    if denom > 1e-6 { sq / denom } else { 0.0 }
                }
            };
            out.set(x, y, val);
        }
    }
    out
}

/// Convenience helper: copy `src` onto `dst` at `(dx, dy)` clipped to bounds.
pub fn blit_bgr(dst: &mut ImageBgr, src: &ImageBgr, dx: i32, dy: i32) {
    let dst_rect = Rect::new(dx, dy, src.width as i32, src.height as i32).intersect(dst.bounds());
    if dst_rect.is_empty() {
        return;
    }
    for y in dst_rect.y..dst_rect.bottom() {
        let sy = (y - dy) as usize;
        let sx = (dst_rect.x - dx) as usize;
        let count = dst_rect.width as usize * 3;
        let si = (sy * src.width + sx) * 3;
        let di = (y as usize * dst.width + dst_rect.x as usize) * 3;
        dst.data[di..di + count].copy_from_slice(&src.data[si..si + count]);
    }
}

pub fn gray_to_bgr(img: &ImageGray) -> ImageBgr {
    let mut data = Vec::with_capacity(img.width * img.height * 3);
    for &v in &img.data {
        data.push(v);
        data.push(v);
        data.push(v);
    }
    ImageBgr {
        width: img.width,
        height: img.height,
        data,
    }
}

pub fn bgr_to_gray_f32(img: &ImageBgr) -> ImageF32 {
    let g = cvt_bgr_to_gray(img);
    ImageF32 {
        width: g.width,
        height: g.height,
        data: g.data.into_iter().map(|v| v as f32).collect(),
    }
}
