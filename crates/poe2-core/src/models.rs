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

// ----------------------------------------------------------------------------- Overlay Scene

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpgradeVerdict {
    Upgrade,
    Sidegrade,
    Downgrade,
    Equipped,
    PriceCheck,
}

/// One prefix/suffix mod row rendered in the Option C ("Mod-Linked Split Panel") HUD target map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HudCraftModRow {
    pub slot_tag: String,
    pub is_prefix: bool,
    pub text: String,
    #[serde(default)]
    pub tier: String,
    #[serde(default)]
    pub empty: bool,
    #[serde(default)]
    pub fractured: bool,
    #[serde(default)]
    pub desecrated: bool,
    #[serde(default)]
    pub crafted: bool,
    #[serde(default)]
    pub is_target: bool,
    #[serde(default)]
    pub is_fill: bool,
    /// `true` when this row is a veiled mod targeted for Unveil / Forgemark Reveal (Emerald/Gold styling).
    #[serde(default)]
    pub is_unveil: bool,
    /// `true` when this row is an eligible unfractured candidate on a `RAND_P` / `RAND_S` move.
    #[serde(default)]
    pub is_random_candidate: bool,
}

/// Major PoE2 Trade2 Energy Shield filter cliffs where crossing the threshold
/// unlocks a higher buyer search bracket (e.g. `400+ ES` Boots/Helmet/Focus, `1000+ ES` Body).
pub const ES_CLIFFS: &[i32] = &[200, 250, 300, 350, 400, 450, 500, 1000, 1100, 1200];

/// Returns `true` when an item's current valuation (`>= 30d`) or top crafting move EV (`>= 40d`)
/// qualifies for high-value Jackpot highlighting on the Direct2D HUD and GPUI Craft Lab.
pub fn is_jackpot_craft(current_value_d: f64, top_ev_d: f64) -> bool {
    (current_value_d.is_finite() && current_value_d >= 30.0)
        || (top_ev_d.is_finite() && top_ev_d >= 40.0)
}

/// Detect when an uncorrupted ES armour piece's `Q20 + Greater Iron` projected ES sits
/// within `1..=15` below a major Trade2 ES cliff (`ES_CLIFFS`), and compute a crisp callout
/// showing whether `Q22%` quality or `Perfect Iron` runes push it over the breakpoint.
pub fn detect_es_cliff_tip(
    projected_es_greater: i32,
    projected_es_perfect: i32,
    quality: u8,
    corrupted: bool,
) -> Option<String> {
    if corrupted || projected_es_greater <= 0 {
        return None;
    }
    let cliff = ES_CLIFFS.iter().copied().find(|&c| {
        let gap = c - projected_es_greater;
        (1..=15).contains(&gap)
    })?;
    let base_q = f64::from(quality.max(20));
    let q22_scale = 1.22 / (1.0 + base_q * 0.01);
    let q22_es = if quality < 22 {
        ((projected_es_greater as f64) * q22_scale).round() as i32
    } else {
        projected_es_greater
    };
    let perf_es = projected_es_perfect.max(projected_es_greater);
    let q22_perf_es = if quality < 22 {
        ((perf_es as f64) * q22_scale).round() as i32
    } else {
        perf_es
    };

    if quality < 22 && q22_es >= cliff {
        Some(format!("Q22% -> {q22_es} ES ({cliff}+ cliff!)"))
    } else if perf_es >= cliff {
        Some(format!("Perf Iron -> {perf_es} ES ({cliff}+ cliff!)"))
    } else if quality < 22 && q22_perf_es >= cliff {
        Some(format!("Q22%+Perf -> {q22_perf_es} ES ({cliff}+ cliff!)"))
    } else {
        None
    }
}

/// Structured Option C ("Mod-Linked Split Panel") icon-first Craft Price Guide payload
/// rendered by the Direct2D HUD overlay with real PoE2 WebP icons and live P1-S3 target highlighting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HudCraftCard {
    pub item_name: String,
    pub base_type: String,
    pub slot_key: String,
    pub p_filled: u8,
    pub p_max: u8,
    pub s_filled: u8,
    pub s_max: u8,
    /// `Some(true)` = targeting a prefix slot, `Some(false)` = suffix slot, `None` = none.
    #[serde(default)]
    pub target_is_prefix: Option<bool>,
    /// `true` = fill/add highlight (cyan/emerald), `false` = strip/reroll target (crimson).
    #[serde(default)]
    pub target_is_fill: bool,
    /// Human-readable mod or slot to click (e.g. `"8.4 Life Regen/s (T4)"` or `"Open Prefix Slot"`).
    #[serde(default)]
    pub target_mod_text: String,
    /// `"HIGH"`, `"MED"`, or `"LOW"`.
    pub comp_confidence: String,
    pub local_k_comps: u32,
    #[serde(default)]
    pub omen_icon_name: Option<String>,
    /// All stacked omen icon names (e.g. `["Omen of Whittling", "Omen of Sinistral Erasure"]`).
    #[serde(default)]
    pub omen_icon_names: Vec<String>,
    #[serde(default)]
    pub currency_icon_name: Option<String>,
    pub move_name: String,
    /// Optional concise subline under `move_name` (e.g. `"P2 + P3 · Reveal After Both"`).
    #[serde(default)]
    pub move_subline: Option<String>,
    pub net_str: String,
    pub net_is_div: bool,
    pub net_positive: bool,
    pub ev_str: String,
    pub ev_is_div: bool,
    pub cost_str: String,
    pub cost_is_div: bool,
    /// Strictly integer listable Trade2 buyout (e.g. `"5d"`, `"14c"`).
    pub list_price: String,
    pub list_is_div: bool,
    pub is_stop: bool,
    pub vendor_for_gold: bool,
    #[serde(default)]
    pub runner_up_name: Option<String>,
    #[serde(default)]
    pub runner_up_icon_name: Option<String>,
    #[serde(default)]
    pub runner_up_net: Option<String>,
    #[serde(default)]
    pub runner_up_is_div: bool,
    /// `#3` runner-up move name for the Option C footer.
    #[serde(default)]
    pub runner_up2_name: Option<String>,
    /// `#3` runner-up real WebP icon name for the Option C footer.
    #[serde(default)]
    pub runner_up2_icon_name: Option<String>,
    /// `#3` runner-up net delta or list price string for the Option C footer.
    #[serde(default)]
    pub runner_up2_net: Option<String>,
    /// Visual P1-P3 / S1-S3 mod target map for Option C ("Mod-Linked Split Panel").
    #[serde(default)]
    pub mod_rows: Vec<HudCraftModRow>,
    /// Concise high-priority warning badge (e.g. `"DO NOT Whittle (Horror i1)"` or `"LOCKED · UNCRAFTABLE"`).
    #[serde(default)]
    pub warning_short: Option<String>,
    /// Compact HIT/MISS odds strip for probabilistic moves (e.g. `"52% HIT -> 50d · 48% MISS -> 16d"`).
    #[serde(default)]
    pub hit_miss_line: Option<String>,
    /// High-variance flag matching GPUI (`hit_prob < 35%` or steep downside tail where miss drops
    /// below 55% of current item value with `miss_prob >= 20%`).
    #[serde(default)]
    pub is_high_variance: bool,
    /// Optional Trade2 ES cliff callout (e.g. `"Q22% -> 403 ES (400+ cliff!)"`).
    #[serde(default)]
    pub cliff_tip: Option<String>,
    /// High-value jackpot flag (`current_value_d >= 30d` or top move `ev_d >= 40d`).
    #[serde(default)]
    pub is_jackpot: bool,
    /// Valuation backing source: `"LiveCompsAndMl"`, `"LiveUnique"`, `"MlPrior"`, or `"Vendor"`.
    #[serde(default)]
    pub valuation_source: String,
    /// Age in seconds of the loaded Live Trade2 Surface (if used).
    #[serde(default)]
    pub surface_age_secs: Option<u64>,
    /// Number of matching local comps on the Live Trade2 Surface.
    #[serde(default)]
    pub live_comps_count: usize,
    /// Minimum price (Divines) among matching local comps on the Live Trade2 Surface.
    #[serde(default)]
    pub live_comps_min_d: Option<f64>,
    /// Maximum price (Divines) among matching local comps on the Live Trade2 Surface.
    #[serde(default)]
    pub live_comps_max_d: Option<f64>,
    /// Exact non-craftable lock reason (`"SANCTIFIED"`, `"CORRUPTED"`, `"MIRRORED"`, `"UNIQUE"`, `"UNMODIFIABLE"`).
    #[serde(default)]
    pub lock_reason: Option<String>,
    /// Item rarity (`"Normal"`, `"Magic"`, `"Rare"`, `"Unique"`).
    #[serde(default)]
    pub rarity: String,
    /// Explicit Abyssal Echoes decision callout (e.g. `"ECHO: YES (+2.4d)"` or `"ECHO: NO (-0.6d)"`).
    #[serde(default)]
    pub echo_callout: Option<String>,
    /// `Some(true)` if Omen of Abyssal Echoes is +EV, `Some(false)` if -EV.
    #[serde(default)]
    pub echo_recommended: Option<bool>,
    /// Top 2–3 dynamically ranked target mod families to pick on Unveil / Reveal Forgemark
    /// (e.g. `["Flat ES (~31d)", "%ES (~22d)"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unveil_picks: Vec<String>,
    /// Concise `<72`-char target pick banner for Unveil / Reveal Forgemark
    /// (e.g. `"PICK: Flat ES (~31d) > %ES (~22d) · Reroll if miss"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unveil_pick_hint: Option<String>,
    /// Hideout merchant buyout ask in Divines parsed from `Note: ~b/o ...` / `Note: ~price ...`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listed_ask_div: Option<f64>,
    /// Crisp merchant snipe verdict badge (e.g. `"BUY +19.8d (Ask 5d)"` or `"PASS -3.5d (Ask 9d)"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snipe_badge: Option<String>,
    /// Snipe tier: `Some(1)` = green BUY (`profit >= 2.0d`), `Some(0)` = amber marginal (`0 <= profit < 2.0d`),
    /// `Some(-1)` = red/muted PASS (`profit < 0.0d`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snipe_tier: Option<i8>,
    /// Reason badge when a craft move was skipped because its net EV was below `min_craft_net_div`
    /// (e.g. `"Best craft +0.15d < 1.0d min (2x Incurable Hide)"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_net_note: Option<String>,
}

/// One ranked Well of Souls / Reforging Bench unveil choice rendered on the passive Direct2D HUD
/// and GPUI Craft Lab panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HudUnveilChoice {
    /// 1-based top-to-bottom box number on screen (`1`, `2`, `3` matching in-game boxes).
    #[serde(default)]
    pub box_index: usize,
    /// 1-based value rank (`1` = best choice).
    pub rank: usize,
    pub is_best: bool,
    /// Exact mod tier badge (`"T1"`..`"T9"`, `"D"` for Desecrated-exclusive, `"F"` for Bloodmark, or `""`).
    #[serde(default)]
    pub tier_label: String,
    /// `"P"` (Prefix), `"S"` (Suffix), or `""`.
    #[serde(default)]
    pub mod_side: String,
    pub mod_text: String,
    /// Formatted immediate sell value (e.g. `"1.03d"`, `"28d"`, `"14c"`).
    pub list_price: String,
    /// Post-pick immediate sell value in Divines (`q50_net`).
    #[serde(default)]
    pub sell_div: f64,
    /// Post-pick EV including 1-step follow-up crafting (`>= sell_div`).
    #[serde(default)]
    pub mdp_ev_div: f64,
    pub delta_label: String,
    pub ev_div: f64,
}

/// Passive Well of Souls / Reforging Bench Unveil Advisor overlay card rendered by Direct2D & GPUI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HudUnveilCard {
    /// Modal header label (`"WELL OF SOULS"` or `"REFORGING BENCH"`).
    #[serde(default)]
    pub modal_title: String,
    pub item_name: String,
    pub base_type: String,
    pub slot_key: String,
    #[serde(default)]
    pub ilvl: u8,
    /// Expected best-of-3 value of rerolling via `Omen of Abyssal Echoes` (`0.0` if N/A).
    #[serde(default)]
    pub reroll_ev_div: f64,
    /// `true` iff `best_choice_ev < reroll_ev_div` and Echoes reroll applies.
    #[serde(default)]
    pub recommend_reroll: bool,
    /// Crisp verdict headline (`PICK #2 · T1 Fire Dmg (1.03d) — Beats Reroll (~0.40d)` or
    /// `REROLL w/ ECHOES (Avg 14.2d) — Best here #1 only 1.8d!`).
    #[serde(default)]
    pub verdict_banner: String,
    /// Choices ordered top-to-bottom (`#1`, `#2`, `#3`) matching the in-game modal boxes.
    pub choices: Vec<HudUnveilChoice>,
    pub elapsed_ms: u64,
    /// Optional client-space X coordinate for the right edge of the detected modal so the HUD
    /// anchors cleanly beside the modal whether Inventory is open (left-shifted) or closed.
    #[serde(default)]
    pub modal_right_x: Option<i32>,
    /// Optional client-space Y centers of the detected in-game choice boxes (`#1`, `#2`, `#3`).
    #[serde(default)]
    pub choice_y_centers: Vec<i32>,
}

/// Compact Direct2D upgrade / local price-check card rendered near the cursor after `Ctrl+C` or `Alt+C`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HudUpgradeCard {
    /// Screen-space cursor anchor `(x, y)` where `Ctrl+C` occurred.
    pub anchor_x: i32,
    pub anchor_y: i32,
    pub verdict: UpgradeVerdict,
    pub slot: String,
    pub item_title: String,
    pub build_name: String,
    pub dps_pct: f64,
    pub ehp_pct: f64,
    #[serde(default)]
    pub life_delta: f64,
    #[serde(default)]
    pub es_delta: f64,
    #[serde(default)]
    pub spirit_delta: f64,
    #[serde(default)]
    pub red_flags: Vec<String>,
    pub elapsed_ms: u64,
    /// Optional instant local price/flip recommendation headline from `craft_prices.json`.
    #[serde(default)]
    pub price_headline: Option<String>,
    /// Optional secondary detail line for the local price/flip recommendation.
    #[serde(default)]
    pub price_detail: Option<String>,
    /// Optional icon-first Option 2 Craft Price Guide payload (replaces verbose text card when present).
    #[serde(default)]
    pub craft_hud: Option<HudCraftCard>,
}

/// One detected & priced Expedition "Runeshape Combinations" / Remnant reward row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExpeditionRewardRow {
    pub raw_text: String,
    pub matched_name: String,
    pub quantity: Option<u32>,
    pub unit_price_div: f64,
    pub total_price_div: f64,
    pub price_label: String,
    pub is_each: bool,
    pub is_best: bool,
    pub anchor_box: PixelBox,
}

/// Passive Expedition "Runeshape Combinations" / Remnant price overlay payload rendered by Direct2D.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExpeditionOverlayCard {
    pub title: String,
    pub panel_box: PixelBox,
    pub rows: Vec<ExpeditionRewardRow>,
    pub best_value_div: f64,
    pub elapsed_ms: u64,
}

/// Custom filter overlay badge or pinned slot marker rendered on top of the HUD.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HudFilterBadge {
    pub bounds: PixelBox,
    pub label: String,
    #[serde(default)]
    pub subline: Option<String>,
    #[serde(default)]
    pub icon: crate::item_filter::FilterIcon,
    pub color: String,
    pub bg_color: String,
    pub font_size: f32,
    #[serde(default)]
    pub is_pin: bool,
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
    /// Optional `Ctrl+C` `pob2-core` upgrade sim card anchored near the cursor.
    #[serde(default)]
    pub upgrade_card: Option<HudUpgradeCard>,
    /// Optional passive Well of Souls Unveil Advisor overlay card.
    #[serde(default)]
    pub unveil_card: Option<HudUnveilCard>,
    /// Optional passive Expedition "Runeshape Combinations" price overlay card (`F8`).
    #[serde(default)]
    pub expedition_card: Option<ExpeditionOverlayCard>,
    /// Live customizable item-filter banners and persistent slot pins.
    #[serde(default)]
    pub filter_badges: Vec<HudFilterBadge>,
    /// Live user-customizable colors, thresholds, and font/icon sizes.
    #[serde(default)]
    pub theme: crate::state::HudTheme,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_es_cliff_tip_handles_q22_perfect_iron_and_bounds() {
        // 396 ES at Q20 -> Q22% scales to (396 * 1.22 / 1.20).round() = 403 >= 400
        assert_eq!(
            detect_es_cliff_tip(396, 401, 20, false).as_deref(),
            Some("Q22% -> 403 ES (400+ cliff!)")
        );
        // 399 ES at Q20 -> Q22% = 406 >= 400
        assert_eq!(
            detect_es_cliff_tip(399, 404, 20, false).as_deref(),
            Some("Q22% -> 406 ES (400+ cliff!)")
        );
        // 390 ES: Q22% = 397 (<400), but Perfect Iron hits 402 (>=400)
        assert_eq!(
            detect_es_cliff_tip(390, 402, 20, false).as_deref(),
            Some("Perf Iron -> 402 ES (400+ cliff!)")
        );
        // 388 ES: Q22% = 394, Perf = 396, Q22%+Perf = 403 (>=400)
        assert_eq!(
            detect_es_cliff_tip(388, 396, 20, false).as_deref(),
            Some("Q22%+Perf -> 403 ES (400+ cliff!)")
        );
        // Exact boundary: 450 cliff (444 -> Q22% = 451 >= 450)
        assert_eq!(
            detect_es_cliff_tip(444, 449, 20, false).as_deref(),
            Some("Q22% -> 451 ES (450+ cliff!)")
        );
        // Exact boundary: 15 below 1000 cliff (985 -> Q22% = 1001 >= 1000)
        assert_eq!(
            detect_es_cliff_tip(985, 995, 20, false).as_deref(),
            Some("Q22% -> 1001 ES (1000+ cliff!)")
        );
        // 286 ES where neither Q22% (291) nor Perf Iron (290) crosses 300+ cliff -> None
        assert_eq!(detect_es_cliff_tip(286, 290, 20, false), None);
        // Outside 1..=15 window (0 below or 16 below) -> None
        assert_eq!(detect_es_cliff_tip(400, 405, 20, false), None);
        assert_eq!(detect_es_cliff_tip(384, 390, 20, false), None);
        // Corrupted or zero ES -> None
        assert_eq!(detect_es_cliff_tip(396, 401, 20, true), None);
        assert_eq!(detect_es_cliff_tip(0, 0, 20, false), None);
    }

    #[test]
    fn is_jackpot_craft_thresholds_and_nan_safety() {
        assert!(!is_jackpot_craft(29.9, 39.9));
        assert!(is_jackpot_craft(30.0, 30.0));
        assert!(is_jackpot_craft(12.0, 40.0));
        assert!(!is_jackpot_craft(f64::NAN, f64::INFINITY));
    }

    #[test]
    fn hud_craft_card_serde_backwards_compatible_with_legacy_json() {
        let legacy_json = serde_json::json!({
            "item_name": "Dread Stride",
            "base_type": "Sekhema Sandals",
            "slot_key": "Boots (INT)",
            "p_filled": 3,
            "p_max": 3,
            "s_filled": 2,
            "s_max": 3,
            "comp_confidence": "HIGH",
            "local_k_comps": 18,
            "move_name": "Exalt Suffix",
            "net_str": "+4.20d",
            "net_is_div": true,
            "net_positive": true,
            "ev_str": "18.50d",
            "ev_is_div": true,
            "cost_str": "1.0c",
            "cost_is_div": false,
            "list_price": "14d",
            "list_is_div": true,
            "is_stop": false,
            "vendor_for_gold": false
        });
        let card: HudCraftCard =
            serde_json::from_value(legacy_json).expect("legacy HudCraftCard JSON must deserialize");
        assert_eq!(card.item_name, "Dread Stride");
        assert_eq!(card.hit_miss_line, None);
        assert_eq!(card.cliff_tip, None);
        assert!(!card.is_jackpot);
        assert_eq!(card.runner_up2_name, None);
        assert_eq!(card.runner_up2_icon_name, None);
        assert_eq!(card.runner_up2_net, None);
    }
}
