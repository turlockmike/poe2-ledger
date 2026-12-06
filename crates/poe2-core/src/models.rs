use poe2_cv::{
    ImageBgr, ImageGray, Interpolation, Rect, StructuringElement, bitwise_and, cvt_bgr_to_gray,
    dilate_gray, in_range_3ch, resize_bgr, resize_bgr_cubic, threshold_binary_inv,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

pub const REFERENCE_HEIGHT: i32 = 1440;
pub const REFERENCE_WIDTH: i32 = 2560;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UiMode {
    KeyboardMouse,
    Controller,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct PixelBox {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl PixelBox {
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

    pub const fn center_x(self) -> i32 {
        self.x + self.width / 2
    }

    pub const fn center_y(self) -> i32 {
        self.y + self.height / 2
    }

    pub const fn holds(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    pub fn overlaps(self, other: PixelBox, margin: i32) -> bool {
        let ox = self.right().min(other.right()) - self.x.max(other.x);
        let oy = self.bottom().min(other.bottom()) - self.y.max(other.y);
        ox >= margin && oy >= margin
    }

    pub const fn inflate(self, pad: i32) -> Self {
        Self {
            x: self.x - pad,
            y: self.y - pad,
            width: self.width + pad * 2,
            height: self.height + pad * 2,
        }
    }

    pub const fn to_rect(self) -> Rect {
        Rect::new(self.x, self.y, self.width, self.height)
    }

    pub const fn from_rect(r: Rect) -> Self {
        Self::new(r.x, r.y, r.width, r.height)
    }
}

/// Resolution normalization to 1440p reference coordinates (exact port of GameView.cs).
#[derive(Debug, Clone, Copy)]
pub struct GameView {
    pub screen_w: i32,
    pub screen_h: i32,
    pub crop_left: i32,
    pub crop_w: i32,
    pub ref_w: i32,
    pub ref_h: i32,
    pub up: i32,
    pub down: i32,
    pub scale: f64,
}

fn gcd(mut a: i32, mut b: i32) -> i32 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.abs().max(1)
}

impl GameView {
    pub fn new(w: i32, h: i32) -> Self {
        let mut shown = w.min(((h as f64) * 2.4).round() as i32);
        let left = (w - shown) / 2;
        let (up, down) = if ((h as f64 / REFERENCE_HEIGHT as f64) - 1.0).abs() < 0.02 {
            (1, 1)
        } else {
            let g = gcd(h, REFERENCE_HEIGHT);
            (h / g, REFERENCE_HEIGHT / g)
        };
        let (ref_w, ref_h) = if down <= 64 {
            shown -= shown % up;
            (shown / up * down, if up == down { h } else { REFERENCE_HEIGHT })
        } else {
            (
                ((shown as f64) * down as f64 / up as f64).round() as i32,
                if up == down { h } else { REFERENCE_HEIGHT },
            )
        };
        let scale = up as f64 / down as f64;
        Self {
            screen_w: w,
            screen_h: h,
            crop_left: left,
            crop_w: shown,
            ref_w,
            ref_h,
            up,
            down,
            scale,
        }
    }

    /// Normalize a full captured BGR frame to 1440p reference resolution.
    /// Returns `Cow::Borrowed(frame)` with zero copy when already at 1440p with `crop_left == 0`.
    pub fn normalize<'a>(&self, frame: &'a ImageBgr) -> std::borrow::Cow<'a, ImageBgr> {
        let needs_crop = self.crop_left > 0 || self.crop_w != frame.width as i32;
        if !needs_crop
            && self.up == self.down
            && frame.width as i32 == self.ref_w
            && frame.height as i32 == self.ref_h
        {
            return std::borrow::Cow::Borrowed(frame);
        }
        let cropped = if needs_crop {
            std::borrow::Cow::Owned(frame.crop(Rect::new(
                self.crop_left,
                0,
                self.crop_w,
                frame.height as i32,
            )))
        } else {
            std::borrow::Cow::Borrowed(frame)
        };
        if self.up == self.down
            && cropped.width as i32 == self.ref_w
            && cropped.height as i32 == self.ref_h
        {
            return cropped;
        }
        let resized = if self.up > self.down {
            resize_bgr(
                &cropped,
                self.ref_w as usize,
                self.ref_h as usize,
                Interpolation::Area,
            )
        } else {
            resize_bgr_cubic(&cropped, self.ref_w as usize, self.ref_h as usize)
        };
        std::borrow::Cow::Owned(resized)
    }
}

/// PoE2 client popup/text scale config (GameConfig.cs).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct GameConfig {
    pub popup_scale: f64,
    pub text_scale: f64,
}

impl Default for GameConfig {
    fn default() -> Self {
        Self {
            popup_scale: 1.0,
            text_scale: 1.0,
        }
    }
}

impl GameConfig {
    pub fn scaled(&self, std_px: i32) -> i32 {
        if (self.popup_scale - 1.0).abs() < 1e-6 {
            std_px
        } else {
            (std_px as f64 * self.popup_scale).round() as i32
        }
    }

    pub fn text_scale_from_name(name: &str) -> f64 {
        match name.to_ascii_lowercase().as_str() {
            "large" => 1.15,
            "extra_large" => 1.30,
            _ => 1.0,
        }
    }
}

/// BGR pixel ground classifier (ItemGround.cs).
pub struct ItemGround;

impl ItemGround {
    #[inline]
    pub fn is_blue(bgr: [u8; 3]) -> bool {
        let (b, g, r) = (bgr[0] as f32, bgr[1] as f32, bgr[2] as f32);
        b > r * 1.3 + 4.0 && b > g * 1.15 + 3.0
    }

    #[inline]
    pub fn is_red(bgr: [u8; 3]) -> bool {
        let (b, g, r) = (bgr[0] as f32, bgr[1] as f32, bgr[2] as f32);
        r > b * 1.3 + 4.0 && r > g * 1.3 + 4.0
    }

    #[inline]
    pub fn is_green(bgr: [u8; 3]) -> bool {
        let (b, g, r) = (bgr[0] as f32, bgr[1] as f32, bgr[2] as f32);
        g > b * 1.3 + 4.0 && g > r * 1.3 + 4.0
    }

    #[inline]
    pub fn is_any(bgr: [u8; 3]) -> bool {
        Self::is_blue(bgr) || Self::is_red(bgr) || Self::is_green(bgr)
    }
}

/// Masks bright white stack numbers & tier lettering in stash slots (GameText.cs).
pub fn slot_lettering_mask(slot_bgr: &ImageBgr, surround: usize) -> ImageGray {
    let w = slot_bgr.width;
    let h = slot_bgr.height;
    let mut white = in_range_3ch(slot_bgr, [200, 200, 200], [255, 255, 255]);
    let black = in_range_3ch(slot_bgr, [0, 0, 0], [45, 45, 45]);

    // neutral = (max(B,G,R) - min(B,G,R)) <= 30
    let mut spread = ImageGray::new(w, h, 0);
    for (i, p) in slot_bgr.data.chunks_exact(3).enumerate() {
        let mx = p[0].max(p[1]).max(p[2]);
        let mn = p[0].min(p[1]).min(p[2]);
        spread.data[i] = mx - mn;
    }
    let neutral = threshold_binary_inv(&spread, 30, 255);
    white = bitwise_and(&white, &neutral);

    // Restrict to top-left [0..0.62w, 0..0.50h] and bottom-right [0.30w..w, 0.50h..h]
    let tl_x = (w as f64 * 0.62) as usize;
    let tl_y = (h as f64 * 0.50) as usize;
    let br_x = (w as f64 * 0.30) as usize;
    let br_y = (h as f64 * 0.50) as usize;
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let in_tl = x < tl_x && y < tl_y;
            let in_br = x >= br_x && y >= br_y;
            if !in_tl && !in_br {
                white.data[row + x] = 0;
            }
        }
    }

    let near_black = dilate_gray(&black, StructuringElement::Ellipse, 5, 5);
    let glyphs = bitwise_and(&white, &near_black);
    let k = surround * 2 + 1;
    dilate_gray(&glyphs, StructuringElement::Rect, k, k)
}

/// Undimmed filter: zero out pixels where max(B, G, R) < threshold (TitleReader::Undimmed).
pub fn undimmed_gray(bgr: &ImageBgr, min_max_channel: u8) -> ImageGray {
    let gray = cvt_bgr_to_gray(bgr);
    let mut out = ImageGray::new(bgr.width, bgr.height, 0);
    for (i, p) in bgr.data.chunks_exact(3).enumerate() {
        if p[0].max(p[1]).max(p[2]) >= min_max_channel {
            out.data[i] = gray.data[i];
        }
    }
    out
}

pub fn undimmed_bgr(bgr: &ImageBgr, min_max_channel: u8) -> ImageBgr {
    let mut out = bgr.clone();
    for p in out.data.chunks_exact_mut(3) {
        if p[0].max(p[1]).max(p[2]) < min_max_channel {
            p[0] = 0;
            p[1] = 0;
            p[2] = 0;
        }
    }
    out
}

// ----------------------------------------------------------------------------- Catalog schemas

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub version: String,
    pub retrieved_at: String,
    pub items: Vec<CatalogItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogItem {
    pub id: String,
    pub name_en: String,
    #[serde(default)]
    pub name_ko: Option<String>,
    pub kind: String,
    pub image: String,
    pub width: i32,
    pub height: i32,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub image_source: String,
    #[serde(default)]
    pub max_stack_size: Option<i32>,
    #[serde(default)]
    pub art: String,
}

impl Catalog {
    pub fn load(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let raw = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn by_name_en(&self) -> HashMap<String, &CatalogItem> {
        let mut map = HashMap::with_capacity(self.items.len());
        for item in &self.items {
            map.entry(item.name_en.clone()).or_insert(item);
        }
        map
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceModel {
    pub schema_version: i32,
    pub catalog_version: String,
    #[serde(default)]
    pub method: Option<String>,
    pub prototypes: Vec<AppearancePrototype>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppearancePrototype {
    pub catalog_id: String,
    pub columns: i32,
    pub rows: i32,
    pub gray: Vec<f32>,
    pub edge: Vec<f32>,
    pub color: Vec<f32>,
    #[serde(default)]
    pub source_hash: Option<String>,
}

const MODEL_BIN_MAGIC: &[u8; 4] = b"P2RM";
const MODEL_BIN_VERSION: u32 = 1;

fn write_u16_le(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn write_u32_le(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn write_f32_le(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn write_str(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    write_u16_le(out, b.len().min(u16::MAX as usize) as u16);
    out.extend_from_slice(&b[..b.len().min(u16::MAX as usize)]);
}
fn write_quant_vec(out: &mut Vec<u8>, v: &[f32]) {
    write_u32_le(out, v.len() as u32);
    let max_abs = v
        .iter()
        .copied()
        .map(f32::abs)
        .fold(0.0f32, f32::max);
    write_f32_le(out, max_abs);
    if max_abs > 0.0 {
        let inv = 32767.0 / max_abs;
        for &x in v {
            let q = (x * inv).round().clamp(-32767.0, 32767.0) as i16;
            out.extend_from_slice(&q.to_le_bytes());
        }
    } else {
        out.resize(out.len() + v.len() * 2, 0);
    }
}

struct BinCursor<'a> {
    buf: &'a [u8],
    pos: usize,
}
impl<'a> BinCursor<'a> {
    fn take(&mut self, n: usize) -> anyhow::Result<&'a [u8]> {
        anyhow::ensure!(self.pos + n <= self.buf.len(), "truncated recognition-model.bin");
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u16(&mut self) -> anyhow::Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> anyhow::Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn f32(&mut self) -> anyhow::Result<f32> {
        let b = self.take(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn string(&mut self) -> anyhow::Result<String> {
        let len = self.u16()? as usize;
        let b = self.take(len)?;
        Ok(String::from_utf8(b.to_vec())?)
    }
    fn quant_vec(&mut self) -> anyhow::Result<Vec<f32>> {
        let len = self.u32()? as usize;
        let max_abs = self.f32()?;
        let raw = self.take(len * 2)?;
        let scale = max_abs / 32767.0;
        let mut out = Vec::with_capacity(len);
        for chunk in raw.chunks_exact(2) {
            let q = i16::from_le_bytes([chunk[0], chunk[1]]);
            out.push(q as f32 * scale);
        }
        Ok(out)
    }
}

impl AppearanceModel {
    /// Load appearance model, preferring compact binary `.bin` (~1.5 ms) over `.json` (~280 ms).
    pub fn load(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let p = path.as_ref();
        if p.extension().and_then(|e| e.to_str()) == Some("bin") {
            return Self::load_bin(p);
        }
        let bin_path = p.with_extension("bin");
        if bin_path.is_file()
            && let Ok(model) = Self::load_bin(&bin_path)
        {
            return Ok(model);
        }
        Self::load_json(p)
    }

    pub fn load_json(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let raw = std::fs::read_to_string(path)?;
        let model: Self = serde_json::from_str(&raw)?;
        anyhow::ensure!(
            model.schema_version == 1,
            "unsupported recognition-model schemaVersion {}",
            model.schema_version
        );
        Ok(model)
    }

    /// Encode this model into compact quantized little-endian binary (`P2RM`, ~6× smaller, ~150× faster load).
    pub fn save_bin(&self, path: impl AsRef<Path>) -> anyhow::Result<()> {
        let mut out = Vec::with_capacity(self.prototypes.len() * 800);
        out.extend_from_slice(MODEL_BIN_MAGIC);
        write_u32_le(&mut out, MODEL_BIN_VERSION);
        write_u32_le(&mut out, self.schema_version as u32);
        write_str(&mut out, &self.catalog_version);
        write_str(&mut out, self.method.as_deref().unwrap_or(""));
        write_u32_le(&mut out, self.prototypes.len() as u32);
        for proto in &self.prototypes {
            write_str(&mut out, &proto.catalog_id);
            write_u16_le(&mut out, proto.columns.max(0) as u16);
            write_u16_le(&mut out, proto.rows.max(0) as u16);
            write_quant_vec(&mut out, &proto.gray);
            write_quant_vec(&mut out, &proto.edge);
            write_quant_vec(&mut out, &proto.color);
        }
        std::fs::write(path, out)?;
        Ok(())
    }

    pub fn load_bin(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path)?;
        let mut c = BinCursor { buf: &bytes, pos: 0 };
        anyhow::ensure!(c.take(4)? == MODEL_BIN_MAGIC, "invalid recognition-model.bin magic");
        let bin_ver = c.u32()?;
        anyhow::ensure!(bin_ver == MODEL_BIN_VERSION, "unsupported binary model version {bin_ver}");
        let schema_version = c.u32()? as i32;
        anyhow::ensure!(
            schema_version == 1,
            "unsupported recognition-model schemaVersion {schema_version}"
        );
        let catalog_version = c.string()?;
        let method_s = c.string()?;
        let method = if method_s.is_empty() { None } else { Some(method_s) };
        let count = c.u32()? as usize;
        let mut prototypes = Vec::with_capacity(count);
        for _ in 0..count {
            let catalog_id = c.string()?;
            let columns = c.u16()? as i32;
            let rows = c.u16()? as i32;
            let gray = c.quant_vec()?;
            let edge = c.quant_vec()?;
            let color = c.quant_vec()?;
            prototypes.push(AppearancePrototype {
                catalog_id,
                columns,
                rows,
                gray,
                edge,
                color,
                source_hash: None,
            });
        }
        Ok(Self {
            schema_version,
            catalog_version,
            method,
            prototypes,
        })
    }
}

// ----------------------------------------------------------------------------- Recognition & Overlay Scene

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemMatch {
    pub cell_x: i32,
    pub cell_y: i32,
    pub cols: i32,
    pub rows: i32,
    pub bounds: PixelBox,
    pub catalog_id: String,
    pub name: String,
    pub score: f64,
    pub margin: f64,
    pub uncertain: bool,
    pub group: Option<Vec<String>>,
    pub resolved_by: Option<String>,
    pub stack_count: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PriceTier {
    Low,
    Normal,
    High,
    Divine,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HudLabel {
    pub bounds: PixelBox,
    pub text: String,
    pub tier: PriceTier,
    pub mark: Option<String>,
    pub caption: Option<String>,
    pub highlight: bool,
    /// Optional tiny unit price shown top-right when count > 1 and unit >= 0.25d.
    #[serde(default)]
    pub unit_hint: Option<String>,
    /// Show the scaled Divine Orb micro-icon beside `text`.
    #[serde(default)]
    pub show_div_icon: bool,
    /// Resolved `#RRGGBB` text color from the active `HudTheme` tier (optional for legacy scenes).
    #[serde(default)]
    pub color: Option<String>,
    /// Resolved font size in px at 1440p reference scale from the active `HudTheme` tier.
    #[serde(default)]
    pub font_size: Option<f32>,
    /// Slightly muted weight & opacity for the base/lowest tier when multiple tiers exist.
    #[serde(default)]
    pub dim: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HudScene {
    pub screen: PixelBox,
    pub scale: f64,
    #[serde(default)]
    pub crop_left: i32,
    pub labels: Vec<HudLabel>,
    pub summary_lines: Vec<String>,
    /// Optional explicit anchor box (1440p ref coords) for the summary pill (e.g. Stash header).
    #[serde(default)]
    pub summary_anchor: Option<PixelBox>,
    /// Optional reference-space (`1440p`) tooltip rectangles punched out cleanly in Direct2D
    /// so overlay labels appear tucked underneath hovered in-game tooltips.
    #[serde(default)]
    pub cutouts: Vec<PixelBox>,
    /// Live user-customizable colors, thresholds, and font/icon sizes.
    #[serde(default)]
    pub theme: crate::state::HudTheme,
}
