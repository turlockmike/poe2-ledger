use crate::{ImageBgr, ImageGray};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interpolation {
    Nearest,
    Linear,
    Area,
}

pub fn resize_gray(src: &ImageGray, dst_w: usize, dst_h: usize, interp: Interpolation) -> ImageGray {
    if dst_w == 0 || dst_h == 0 || src.is_empty() {
        return ImageGray::new(dst_w, dst_h, 0);
    }
    if src.width == dst_w && src.height == dst_h {
        return src.clone();
    }
    let mut out = vec![0u8; dst_w * dst_h];
    match interp {
        Interpolation::Nearest => {
            let sx = src.width as f64 / dst_w as f64;
            let sy = src.height as f64 / dst_h as f64;
            for y in 0..dst_h {
                let src_y = ((y as f64 * sy) as usize).min(src.height - 1);
                let src_row = src_y * src.width;
                let dst_row = y * dst_w;
                for x in 0..dst_w {
                    let src_x = ((x as f64 * sx) as usize).min(src.width - 1);
                    out[dst_row + x] = src.data[src_row + src_x];
                }
            }
        }
        Interpolation::Linear => {
            let sx = src.width as f64 / dst_w as f64;
            let sy = src.height as f64 / dst_h as f64;
            for y in 0..dst_h {
                let fy = (y as f64 + 0.5) * sy - 0.5;
                let y0 = (fy.floor() as isize).clamp(0, src.height as isize - 1) as usize;
                let y1 = (y0 + 1).min(src.height - 1);
                let wy = (fy - fy.floor()).clamp(0.0, 1.0);
                let dst_row = y * dst_w;
                for x in 0..dst_w {
                    let fx = (x as f64 + 0.5) * sx - 0.5;
                    let x0 = (fx.floor() as isize).clamp(0, src.width as isize - 1) as usize;
                    let x1 = (x0 + 1).min(src.width - 1);
                    let wx = (fx - fx.floor()).clamp(0.0, 1.0);

                    let v00 = src.data[y0 * src.width + x0] as f64;
                    let v10 = src.data[y0 * src.width + x1] as f64;
                    let v01 = src.data[y1 * src.width + x0] as f64;
                    let v11 = src.data[y1 * src.width + x1] as f64;

                    let top = v00 + (v10 - v00) * wx;
                    let bot = v01 + (v11 - v01) * wx;
                    let val = top + (bot - top) * wy;
                    out[dst_row + x] = val.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        Interpolation::Area => {
            if dst_w > src.width || dst_h > src.height {
                return resize_gray(src, dst_w, dst_h, Interpolation::Linear);
            }
            let sx = src.width as f64 / dst_w as f64;
            let sy = src.height as f64 / dst_h as f64;
            for y in 0..dst_h {
                let y0_f = y as f64 * sy;
                let y1_f = (y + 1) as f64 * sy;
                let iy0 = y0_f.floor() as usize;
                let iy1 = (y1_f.ceil() as usize).min(src.height);
                let dst_row = y * dst_w;
                for x in 0..dst_w {
                    let x0_f = x as f64 * sx;
                    let x1_f = (x + 1) as f64 * sx;
                    let ix0 = x0_f.floor() as usize;
                    let ix1 = (x1_f.ceil() as usize).min(src.width);

                    let mut sum = 0.0f64;
                    let mut wsum = 0.0f64;
                    for py in iy0..iy1 {
                        let wy = ((py + 1) as f64).min(y1_f) - (py as f64).max(y0_f);
                        let row = py * src.width;
                        for px in ix0..ix1 {
                            let wx = ((px + 1) as f64).min(x1_f) - (px as f64).max(x0_f);
                            let w = wx * wy;
                            sum += src.data[row + px] as f64 * w;
                            wsum += w;
                        }
                    }
                    out[dst_row + x] = if wsum > 0.0 {
                        (sum / wsum).round().clamp(0.0, 255.0) as u8
                    } else {
                        0
                    };
                }
            }
        }
    }
    ImageGray {
        width: dst_w,
        height: dst_h,
        data: out,
    }
}

pub fn resize_bgr(src: &ImageBgr, dst_w: usize, dst_h: usize, interp: Interpolation) -> ImageBgr {
    if dst_w == 0 || dst_h == 0 || src.is_empty() {
        return ImageBgr::new(dst_w, dst_h, [0, 0, 0]);
    }
    if src.width == dst_w && src.height == dst_h {
        return src.clone();
    }
    let mut out = vec![0u8; dst_w * dst_h * 3];
    match interp {
        Interpolation::Nearest => {
            let sx = src.width as f64 / dst_w as f64;
            let sy = src.height as f64 / dst_h as f64;
            for y in 0..dst_h {
                let src_y = ((y as f64 * sy) as usize).min(src.height - 1);
                for x in 0..dst_w {
                    let src_x = ((x as f64 * sx) as usize).min(src.width - 1);
                    let si = (src_y * src.width + src_x) * 3;
                    let di = (y * dst_w + x) * 3;
                    out[di..di + 3].copy_from_slice(&src.data[si..si + 3]);
                }
            }
        }
        Interpolation::Linear => {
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
                    let di = (y * dst_w + x) * 3;
                    for c in 0..3 {
                        let v00 = src.data[(y0 * src.width + x0) * 3 + c] as f64;
                        let v10 = src.data[(y0 * src.width + x1) * 3 + c] as f64;
                        let v01 = src.data[(y1 * src.width + x0) * 3 + c] as f64;
                        let v11 = src.data[(y1 * src.width + x1) * 3 + c] as f64;
                        let top = v00 + (v10 - v00) * wx;
                        let bot = v01 + (v11 - v01) * wx;
                        out[di + c] = (top + (bot - top) * wy).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
        Interpolation::Area => {
            if dst_w > src.width || dst_h > src.height {
                return resize_bgr(src, dst_w, dst_h, Interpolation::Linear);
            }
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
                    let mut sum = [0.0f64; 3];
                    let mut wsum = 0.0f64;
                    for py in iy0..iy1 {
                        let wy = ((py + 1) as f64).min(y1_f) - (py as f64).max(y0_f);
                        for px in ix0..ix1 {
                            let wx = ((px + 1) as f64).min(x1_f) - (px as f64).max(x0_f);
                            let w = wx * wy;
                            let si = (py * src.width + px) * 3;
                            sum[0] += src.data[si] as f64 * w;
                            sum[1] += src.data[si + 1] as f64 * w;
                            sum[2] += src.data[si + 2] as f64 * w;
                            wsum += w;
                        }
                    }
                    let di = (y * dst_w + x) * 3;
                    if wsum > 0.0 {
                        for c in 0..3 {
                            out[di + c] = (sum[c] / wsum).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
        }
    }
    ImageBgr {
        width: dst_w,
        height: dst_h,
        data: out,
    }
}

/// 2x3 affine warp (matches OpenCV `warpAffine` forward matrix M: dst(M*p) = src(p),
/// implemented via inverse mapping with bilinear interpolation).
pub fn warp_affine_gray(
    src: &ImageGray,
    m: [[f64; 3]; 2],
    dst_w: usize,
    dst_h: usize,
    border: u8,
) -> ImageGray {
    let mut out = vec![border; dst_w * dst_h];
    let det = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    if det.abs() < 1e-12 || src.is_empty() {
        return ImageGray {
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
            let v00 = src.data[y0 * src.width + x0] as f64;
            let v10 = src.data[y0 * src.width + x1] as f64;
            let v01 = src.data[y1 * src.width + x0] as f64;
            let v11 = src.data[y1 * src.width + x1] as f64;
            let val = (v00 * (1.0 - wx) + v10 * wx) * (1.0 - wy)
                + (v01 * (1.0 - wx) + v11 * wx) * wy;
            out[y * dst_w + x] = val.round().clamp(0.0, 255.0) as u8;
        }
    }
    ImageGray {
        width: dst_w,
        height: dst_h,
        data: out,
    }
}
