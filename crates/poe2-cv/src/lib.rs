#![forbid(unsafe_code)]
// allow: nightly/MSRV compatibility across rustc versions
#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]

pub mod color;
pub mod components;
pub mod extra;
pub mod filter;
pub mod hdr;
pub mod resize;
pub mod template;

use std::path::Path;
use thiserror::Error;

pub use color::{cvt_bgr_to_gray, cvt_bgr_to_hsv, cvt_bgr_to_lab, cvt_bgra_to_bgr, cvt_rgba_to_bgr};
pub use components::{
    ComponentStat, Connectivity, bounding_rect, connected_components,
    connected_components_with_stats,
};
pub use extra::{
    ImageBgra, bgr_to_gray_f32, blit_bgr, gaussian_blur_f32, gray_to_bgr, imread_bgra,
    match_template_bgr_masked, resize_bgr_cubic, resize_bgra_area, resize_gray_cubic,
    threshold_otsu, warp_affine_bgra,
};
pub use filter::{
    StructuringElement, box_blur_gray, dilate_gray, erode_gray, gaussian_blur_gray, integral_gray,
    sobel_x_gray, sobel_y_gray,
};
pub use hdr::{
    DEFAULT_NAVY_REF_BGR, HDR_GAIN_EPSILON, HdrGainEstimate, apply_gain, apply_gain_gray,
    build_gain_lut, estimate_hdr_gain, estimate_hdr_gain_with_ref, is_navy_cell_pixel_linear,
    linear_to_srgb, srgb_to_linear, srgb_to_linear_lut, undo_gain, undo_gain_gray,
};
pub use resize::{Interpolation, resize_bgr, resize_gray, warp_affine_gray};
pub use template::{
    MatchMethod, MinMaxLoc, match_template_bgr, match_template_gray, match_template_gray_masked,
    min_max_loc,
};

#[derive(Debug, Error)]
pub enum CvError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Image decode/encode error: {0}")]
    Image(#[from] image::ImageError),
    #[error("Invalid dimensions or ROI: {0}")]
    InvalidDim(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Size {
    pub width: usize,
    pub height: usize,
}

impl Size {
    pub const fn new(width: usize, height: usize) -> Self {
        Self { width, height }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn right(self) -> i32 {
        self.x + self.width
    }

    pub const fn bottom(self) -> i32 {
        self.y + self.height
    }

    pub const fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub fn intersect(self, other: Rect) -> Rect {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }

    pub const fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
}

/// 8-bit single-channel grayscale image (row-major).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageGray {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl ImageGray {
    pub fn new(width: usize, height: usize, fill: u8) -> Self {
        Self {
            width,
            height,
            data: vec![fill; width * height],
        }
    }

    pub fn from_vec(width: usize, height: usize, data: Vec<u8>) -> Result<Self, CvError> {
        if data.len() != width * height {
            return Err(CvError::InvalidDim(format!(
                "expected {} bytes for {}x{}, got {}",
                width * height,
                width,
                height,
                data.len()
            )));
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width as i32, self.height as i32)
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> u8 {
        self.data[y * self.width + x]
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, val: u8) {
        self.data[y * self.width + x] = val;
    }

    pub fn crop(&self, roi: Rect) -> ImageGray {
        let r = roi.intersect(self.bounds());
        if r.is_empty() {
            return ImageGray::new(0, 0, 0);
        }
        let rw = r.width as usize;
        let rh = r.height as usize;
        let rx = r.x as usize;
        let ry = r.y as usize;
        let mut out = vec![0u8; rw * rh];
        for y in 0..rh {
            let src_start = (ry + y) * self.width + rx;
            let dst_start = y * rw;
            out[dst_start..dst_start + rw].copy_from_slice(&self.data[src_start..src_start + rw]);
        }
        ImageGray {
            width: rw,
            height: rh,
            data: out,
        }
    }
}

/// 8-bit 3-channel image in BGR byte order (matches OpenCV channel layout 1:1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageBgr {
    pub width: usize,
    pub height: usize,
    /// Interleaved [B, G, R, B, G, R, ...]
    pub data: Vec<u8>,
}

impl ImageBgr {
    pub fn new(width: usize, height: usize, bgr: [u8; 3]) -> Self {
        let mut data = Vec::with_capacity(width * height * 3);
        for _ in 0..(width * height) {
            data.extend_from_slice(&bgr);
        }
        Self {
            width,
            height,
            data,
        }
    }

    pub fn from_vec(width: usize, height: usize, data: Vec<u8>) -> Result<Self, CvError> {
        if data.len() != width * height * 3 {
            return Err(CvError::InvalidDim(format!(
                "expected {} bytes for {}x{}x3, got {}",
                width * height * 3,
                width,
                height,
                data.len()
            )));
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width as i32, self.height as i32)
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.width + x) * 3;
        [self.data[i], self.data[i + 1], self.data[i + 2]]
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, bgr: [u8; 3]) {
        let i = (y * self.width + x) * 3;
        self.data[i] = bgr[0];
        self.data[i + 1] = bgr[1];
        self.data[i + 2] = bgr[2];
    }

    pub fn crop(&self, roi: Rect) -> ImageBgr {
        let r = roi.intersect(self.bounds());
        if r.is_empty() {
            return ImageBgr::new(0, 0, [0, 0, 0]);
        }
        let rw = r.width as usize;
        let rh = r.height as usize;
        let rx = r.x as usize;
        let ry = r.y as usize;
        let mut out = vec![0u8; rw * rh * 3];
        for y in 0..rh {
            let src_start = ((ry + y) * self.width + rx) * 3;
            let dst_start = y * rw * 3;
            out[dst_start..dst_start + rw * 3]
                .copy_from_slice(&self.data[src_start..src_start + rw * 3]);
        }
        ImageBgr {
            width: rw,
            height: rh,
            data: out,
        }
    }
}

/// 32-bit float single-channel image (used for template match response maps, Sobel, high-pass).
#[derive(Debug, Clone)]
pub struct ImageF32 {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

impl ImageF32 {
    pub fn new(width: usize, height: usize, fill: f32) -> Self {
        Self {
            width,
            height,
            data: vec![fill; width * height],
        }
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> f32 {
        self.data[y * self.width + x]
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, val: f32) {
        self.data[y * self.width + x] = val;
    }
}

// ----------------------------------------------------------------------------- I/O

pub fn imread_bgr(path: impl AsRef<Path>) -> Result<ImageBgr, CvError> {
    let img = image::open(path)?.to_rgb8();
    let (w, h) = img.dimensions();
    let rgb = img.into_raw();
    let mut bgr = vec![0u8; rgb.len()];
    for (dst, src) in bgr.chunks_exact_mut(3).zip(rgb.chunks_exact(3)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
    }
    Ok(ImageBgr {
        width: w as usize,
        height: h as usize,
        data: bgr,
    })
}

pub fn imread_gray(path: impl AsRef<Path>) -> Result<ImageGray, CvError> {
    let img = image::open(path)?;
    match img {
        image::DynamicImage::ImageLuma8(g) => {
            let (w, h) = g.dimensions();
            Ok(ImageGray {
                width: w as usize,
                height: h as usize,
                data: g.into_raw(),
            })
        }
        other => {
            let rgb = other.to_rgb8();
            let (w, h) = rgb.dimensions();
            let mut bgr = vec![0u8; (w * h * 3) as usize];
            for (dst, src) in bgr.chunks_exact_mut(3).zip(rgb.as_raw().chunks_exact(3)) {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
            }
            Ok(cvt_bgr_to_gray(&ImageBgr {
                width: w as usize,
                height: h as usize,
                data: bgr,
            }))
        }
    }
}

pub fn imwrite_gray_png(path: impl AsRef<Path>, img: &ImageGray) -> Result<(), CvError> {
    let buf = image::GrayImage::from_raw(img.width as u32, img.height as u32, img.data.clone())
        .ok_or_else(|| CvError::InvalidDim("invalid grayscale buffer".into()))?;
    buf.save(path)?;
    Ok(())
}

pub fn imwrite_bgr_png(path: impl AsRef<Path>, img: &ImageBgr) -> Result<(), CvError> {
    let mut rgb = vec![0u8; img.data.len()];
    for (dst, src) in rgb.chunks_exact_mut(3).zip(img.data.chunks_exact(3)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
    }
    let buf = image::RgbImage::from_raw(img.width as u32, img.height as u32, rgb)
        .ok_or_else(|| CvError::InvalidDim("invalid bgr buffer".into()))?;
    buf.save(path)?;
    Ok(())
}

pub fn imencode_bgr_png(img: &ImageBgr) -> Result<Vec<u8>, CvError> {
    let mut rgb = vec![0u8; img.data.len()];
    for (dst, src) in rgb.chunks_exact_mut(3).zip(img.data.chunks_exact(3)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
    }
    let buf = image::RgbImage::from_raw(img.width as u32, img.height as u32, rgb)
        .ok_or_else(|| CvError::InvalidDim("invalid bgr buffer".into()))?;
    let mut out = std::io::Cursor::new(Vec::new());
    buf.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

// ----------------------------------------------------------------------------- Elementwise ops

pub fn extract_channel(img: &ImageBgr, channel: usize) -> ImageGray {
    assert!(channel < 3);
    let data = img.data.chunks_exact(3).map(|p| p[channel]).collect();
    ImageGray {
        width: img.width,
        height: img.height,
        data,
    }
}

pub fn in_range_3ch(img: &ImageBgr, low: [u8; 3], high: [u8; 3]) -> ImageGray {
    let data = img
        .data
        .chunks_exact(3)
        .map(|p| {
            if p[0] >= low[0]
                && p[0] <= high[0]
                && p[1] >= low[1]
                && p[1] <= high[1]
                && p[2] >= low[2]
                && p[2] <= high[2]
            {
                255
            } else {
                0
            }
        })
        .collect();
    ImageGray {
        width: img.width,
        height: img.height,
        data,
    }
}

pub fn threshold_binary(img: &ImageGray, thresh: u8, max_val: u8) -> ImageGray {
    let data = img
        .data
        .iter()
        .map(|&v| if v > thresh { max_val } else { 0 })
        .collect();
    ImageGray {
        width: img.width,
        height: img.height,
        data,
    }
}

pub fn threshold_binary_inv(img: &ImageGray, thresh: u8, max_val: u8) -> ImageGray {
    let data = img
        .data
        .iter()
        .map(|&v| if v > thresh { 0 } else { max_val })
        .collect();
    ImageGray {
        width: img.width,
        height: img.height,
        data,
    }
}

pub fn bitwise_and(a: &ImageGray, b: &ImageGray) -> ImageGray {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let data = a
        .data
        .iter()
        .zip(&b.data)
        .map(|(&x, &y)| x & y)
        .collect();
    ImageGray {
        width: a.width,
        height: a.height,
        data,
    }
}

pub fn bitwise_not(a: &ImageGray) -> ImageGray {
    let data = a.data.iter().map(|&x| !x).collect();
    ImageGray {
        width: a.width,
        height: a.height,
        data,
    }
}

pub fn absdiff_gray(a: &ImageGray, b: &ImageGray) -> ImageGray {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let data = a
        .data
        .iter()
        .zip(&b.data)
        .map(|(&x, &y)| x.abs_diff(y))
        .collect();
    ImageGray {
        width: a.width,
        height: a.height,
        data,
    }
}

pub fn subtract_sat_gray(a: &ImageGray, b: &ImageGray) -> ImageGray {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let data = a
        .data
        .iter()
        .zip(&b.data)
        .map(|(&x, &y)| x.saturating_sub(y))
        .collect();
    ImageGray {
        width: a.width,
        height: a.height,
        data,
    }
}

pub fn add_sat_gray(a: &ImageGray, b: &ImageGray) -> ImageGray {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let data = a
        .data
        .iter()
        .zip(&b.data)
        .map(|(&x, &y)| x.saturating_add(y))
        .collect();
    ImageGray {
        width: a.width,
        height: a.height,
        data,
    }
}

pub fn min_gray(a: &ImageGray, b: &ImageGray) -> ImageGray {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let data = a
        .data
        .iter()
        .zip(&b.data)
        .map(|(&x, &y)| x.min(y))
        .collect();
    ImageGray {
        width: a.width,
        height: a.height,
        data,
    }
}

pub fn max_gray(a: &ImageGray, b: &ImageGray) -> ImageGray {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let data = a
        .data
        .iter()
        .zip(&b.data)
        .map(|(&x, &y)| x.max(y))
        .collect();
    ImageGray {
        width: a.width,
        height: a.height,
        data,
    }
}

pub fn count_non_zero(img: &ImageGray) -> usize {
    img.data.iter().filter(|&&v| v != 0).count()
}

pub fn mean_gray(img: &ImageGray, mask: Option<&ImageGray>) -> f64 {
    let mut sum = 0u64;
    let mut count = 0usize;
    match mask {
        Some(m) => {
            for (&v, &mv) in img.data.iter().zip(&m.data) {
                if mv != 0 {
                    sum += v as u64;
                    count += 1;
                }
            }
        }
        None => {
            for &v in &img.data {
                sum += v as u64;
            }
            count = img.data.len();
        }
    }
    if count == 0 {
        0.0
    } else {
        sum as f64 / count as f64
    }
}

pub fn mean_bgr(img: &ImageBgr, mask: Option<&ImageGray>) -> [f64; 3] {
    let mut sum = [0u64; 3];
    let mut count = 0usize;
    match mask {
        Some(m) => {
            for (p, &mv) in img.data.chunks_exact(3).zip(&m.data) {
                if mv != 0 {
                    sum[0] += p[0] as u64;
                    sum[1] += p[1] as u64;
                    sum[2] += p[2] as u64;
                    count += 1;
                }
            }
        }
        None => {
            for p in img.data.chunks_exact(3) {
                sum[0] += p[0] as u64;
                sum[1] += p[1] as u64;
                sum[2] += p[2] as u64;
            }
            count = img.width * img.height;
        }
    }
    if count == 0 {
        [0.0; 3]
    } else {
        let c = count as f64;
        [sum[0] as f64 / c, sum[1] as f64 / c, sum[2] as f64 / c]
    }
}

pub fn draw_rect_filled_gray(img: &mut ImageGray, rect: Rect, val: u8) {
    let r = rect.intersect(img.bounds());
    if r.is_empty() {
        return;
    }
    for y in r.y..r.bottom() {
        let row = y as usize * img.width;
        for x in r.x..r.right() {
            img.data[row + x as usize] = val;
        }
    }
}

pub fn draw_circle_filled_gray(img: &mut ImageGray, cx: i32, cy: i32, radius: i32, val: u8) {
    let r2 = radius * radius;
    let x0 = (cx - radius).max(0);
    let y0 = (cy - radius).max(0);
    let x1 = (cx + radius + 1).min(img.width as i32);
    let y1 = (cy + radius + 1).min(img.height as i32);
    for y in y0..y1 {
        let dy = y - cy;
        let row = y as usize * img.width;
        for x in x0..x1 {
            let dx = x - cx;
            if dx * dx + dy * dy <= r2 {
                img.data[row + x as usize] = val;
            }
        }
    }
}
