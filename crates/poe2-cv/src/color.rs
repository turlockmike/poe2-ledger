use crate::{ImageBgr, ImageGray};

/// Exact OpenCV BGR2GRAY (BT.601): Y = 0.114*B + 0.587*G + 0.299*R, rounded.
pub fn cvt_bgr_to_gray(img: &ImageBgr) -> ImageGray {
    let mut data = Vec::with_capacity(img.width * img.height);
    for p in img.data.chunks_exact(3) {
        let y = (p[0] as u32 * 1868 + p[1] as u32 * 9617 + p[2] as u32 * 4899 + 8192) >> 14;
        data.push(y.min(255) as u8);
    }
    ImageGray {
        width: img.width,
        height: img.height,
        data,
    }
}

/// Strip alpha from BGRA (DXGI_FORMAT_B8G8R8A8_UNORM) to BGR.
pub fn cvt_bgra_to_bgr(width: usize, height: usize, bgra: &[u8]) -> ImageBgr {
    assert_eq!(bgra.len(), width * height * 4);
    let mut data = Vec::with_capacity(width * height * 3);
    for p in bgra.chunks_exact(4) {
        data.push(p[0]);
        data.push(p[1]);
        data.push(p[2]);
    }
    ImageBgr {
        width,
        height,
        data,
    }
}

/// Convert RGBA to BGR.
pub fn cvt_rgba_to_bgr(width: usize, height: usize, rgba: &[u8]) -> ImageBgr {
    assert_eq!(rgba.len(), width * height * 4);
    let mut data = Vec::with_capacity(width * height * 3);
    for p in rgba.chunks_exact(4) {
        data.push(p[2]);
        data.push(p[1]);
        data.push(p[0]);
    }
    ImageBgr {
        width,
        height,
        data,
    }
}

/// Exact OpenCV BGR2HSV (8-bit): H in [0, 179], S in [0, 255], V in [0, 255].
/// Returned in an ImageBgr container with channels [H, S, V].
pub fn cvt_bgr_to_hsv(img: &ImageBgr) -> ImageBgr {
    let mut data = Vec::with_capacity(img.data.len());
    for p in img.data.chunks_exact(3) {
        let b = p[0] as f32;
        let g = p[1] as f32;
        let r = p[2] as f32;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;

        let v = max;
        let s = if max > 0.0 { 255.0 * delta / max } else { 0.0 };
        let mut h = if delta == 0.0 {
            0.0
        } else if max == r {
            60.0 * ((g - b) / delta)
        } else if max == g {
            120.0 + 60.0 * ((b - r) / delta)
        } else {
            240.0 + 60.0 * ((r - g) / delta)
        };
        if h < 0.0 {
            h += 360.0;
        }
        let h8 = ((h * 0.5).round() as i32).rem_euclid(180) as u8;
        let s8 = s.round().clamp(0.0, 255.0) as u8;
        let v8 = v.round().clamp(0.0, 255.0) as u8;
        data.push(h8);
        data.push(s8);
        data.push(v8);
    }
    ImageBgr {
        width: img.width,
        height: img.height,
        data,
    }
}

/// OpenCV BGR2Lab (8-bit): L in [0, 255] (= L*255/100), a in [0, 255] (= a+128), b in [0, 255] (= b+128).
pub fn cvt_bgr_to_lab(img: &ImageBgr) -> ImageBgr {
    let mut data = Vec::with_capacity(img.data.len());
    #[inline]
    fn srgb_to_linear(u: u8) -> f32 {
        let c = u as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    #[inline]
    fn f_lab(t: f32) -> f32 {
        if t > 0.008856 {
            t.cbrt()
        } else {
            7.787 * t + 16.0 / 116.0
        }
    }
    for p in img.data.chunks_exact(3) {
        let b = srgb_to_linear(p[0]);
        let g = srgb_to_linear(p[1]);
        let r = srgb_to_linear(p[2]);

        let x = (0.412453 * r + 0.357580 * g + 0.180423 * b) / 0.950456;
        let y = 0.212671 * r + 0.715160 * g + 0.072169 * b;
        let z = (0.019334 * r + 0.119193 * g + 0.950227 * b) / 1.088754;

        let fx = f_lab(x);
        let fy = f_lab(y);
        let fz = f_lab(z);

        let l = if y > 0.008856 {
            116.0 * fy - 16.0
        } else {
            903.3 * y
        };
        let a = 500.0 * (fx - fy);
        let bb = 200.0 * (fy - fz);

        data.push((l * 2.55).round().clamp(0.0, 255.0) as u8);
        data.push((a + 128.0).round().clamp(0.0, 255.0) as u8);
        data.push((bb + 128.0).round().clamp(0.0, 255.0) as u8);
    }
    ImageBgr {
        width: img.width,
        height: img.height,
        data,
    }
}
