//! Expedition Remnant list detection, scroll stitching, RuneBook (33 runes × 4 sizes, ink &
//! HSV crown detection), RuneChain state, and ExplosivesReader / CounterDigits.

use crate::models::{PixelBox, UiMode, undimmed_gray};
use poe2_cv::{
    Connectivity, ImageBgr, ImageF32, ImageGray, Interpolation, MatchMethod, Point, Rect,
    connected_components_with_stats, cvt_bgr_to_gray, cvt_bgr_to_hsv, imread_bgra, imread_gray,
    integral_gray, match_template_gray, min_max_loc, resize_gray,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

fn anchor_in_row(bgr: &ImageBgr, tmpl_gray: &ImageGray, y: i32, radius: i32) -> (f64, Point) {
    let band_y = (y - radius).max(0);
    let band_h = (tmpl_gray.height as i32 + 2 * radius).min(bgr.height as i32 - band_y);
    if band_h < tmpl_gray.height as i32 || bgr.width < tmpl_gray.width {
        return (0.0, Point::default());
    }
    let strip = bgr.crop(Rect::new(0, band_y, bgr.width as i32, band_h));
    let gray = cvt_bgr_to_gray(&strip);
    let map = match_template_gray(&gray, tmpl_gray, MatchMethod::CcoeffNormed);
    let mm = min_max_loc(&map);
    (mm.max_val, Point::new(mm.max_loc.x, band_y + mm.max_loc.y))
}

// ----------------------------------------------------------------------------- RuneBook

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuneClass {
    Loot,
    Weaker,
    Neutral,
    Danger,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalizedText {
    pub en: String,
    #[serde(default)]
    pub de: String,
    #[serde(default)]
    pub ru: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalizedLines {
    pub en: Vec<String>,
    #[serde(default)]
    pub de: Vec<String>,
    #[serde(default)]
    pub ru: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuneSpec {
    pub id: String,
    #[serde(default)]
    pub rare: bool,
    pub class: RuneClass,
    pub name: LocalizedText,
    pub effect: LocalizedLines,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RuneFile {
    runes: Vec<RuneSpec>,
}

struct PreparedRune {
    spec: RuneSpec,
    glyphs: Vec<ImageGray>, // sizes [38, 41, 42, 44]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectedRune {
    pub id: String,
    pub class: RuneClass,
    pub crowned: bool,
    pub score: f64,
    pub bounds: PixelBox,
}

pub struct RuneBook {
    runes: Vec<PreparedRune>,
}

impl RuneBook {
    const GLYPH_SIZES: [usize; 4] = [38, 41, 42, 44];

    pub fn load(runes_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        let dir = runes_dir.as_ref();
        let file: RuneFile = serde_json::from_str(&std::fs::read_to_string(dir.join("runes.json"))?)?;
        let tome = dir.join("tome");
        let mut runes = Vec::with_capacity(file.runes.len());
        for spec in file.runes {
            let png = tome.join(format!("{}.png", spec.id));
            let mut glyphs = Vec::new();
            if png.exists()
                && let Ok((bgra, _)) = imread_bgra(&png)
            {
                let alpha = bgra.alpha_channel();
                for sz in Self::GLYPH_SIZES {
                    glyphs.push(resize_gray(&alpha, sz, sz, Interpolation::Area));
                }
            }
            runes.push(PreparedRune { spec, glyphs });
        }
        Ok(Self { runes })
    }

    pub fn len(&self) -> usize {
        self.runes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.runes.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&RuneSpec> {
        self.runes.iter().find(|r| r.spec.id == id).map(|r| &r.spec)
    }

    /// Match a 50×50 parchment tile to one of the 33 runes + check HSV gold crown.
    pub fn recognize_tile(&self, frame_bgr: &ImageBgr, tile: PixelBox) -> Option<DetectedRune> {
        let crop = frame_bgr.crop(tile.to_rect());
        if crop.width < 40 || crop.height < 40 {
            return None;
        }
        let ink = extract_rune_ink(&crop);
        let mut best: Option<(&RuneSpec, f64)> = None;
        let mut second = -1.0f64;

        for r in &self.runes {
            let mut rbest = -1.0f64;
            for g in &r.glyphs {
                if g.width <= ink.width && g.height <= ink.height {
                    let map = match_template_gray(&ink, g, MatchMethod::CcoeffNormed);
                    let mm = min_max_loc(&map);
                    if mm.max_val > rbest {
                        rbest = mm.max_val;
                    }
                }
            }
            if best.is_none_or(|(_, bs)| rbest > bs) {
                if let Some((_, bs)) = best {
                    second = bs;
                }
                best = Some((&r.spec, rbest));
            } else if rbest > second {
                second = rbest;
            }
        }

        let (spec, score) = best?;
        if score < 0.40 || (score - second) < 0.06 {
            return None;
        }
        let crowned = detect_gold_crown(frame_bgr, tile);
        Some(DetectedRune {
            id: spec.id.clone(),
            class: spec.class,
            crowned,
            score,
            bounds: tile,
        })
    }
}

fn extract_rune_ink(tile_bgr: &ImageBgr) -> ImageGray {
    let hsv = cvt_bgr_to_hsv(tile_bgr);
    let mut bs = Vec::with_capacity(tile_bgr.width * tile_bgr.height);
    let mut gs = Vec::with_capacity(bs.capacity());
    let mut rs = Vec::with_capacity(bs.capacity());
    let mut ss = Vec::with_capacity(bs.capacity());
    for (p, h) in tile_bgr
        .data
        .chunks_exact(3)
        .zip(hsv.data.chunks_exact(3))
    {
        bs.push(p[0]);
        gs.push(p[1]);
        rs.push(p[2]);
        ss.push(h[1]);
    }
    bs.sort_unstable();
    gs.sort_unstable();
    rs.sort_unstable();
    ss.sort_unstable();
    let mid = bs.len() / 2;
    let (mb, mg, mr, ms) = (bs[mid] as f32, gs[mid] as f32, rs[mid] as f32, ss[mid] as f32);

    let mut out = ImageGray::new(tile_bgr.width, tile_bgr.height, 0);
    for (i, (p, h)) in tile_bgr
        .data
        .chunks_exact(3)
        .zip(hsv.data.chunks_exact(3))
        .enumerate()
    {
        let l1 = (p[0] as f32 - mb).abs() + (p[1] as f32 - mg).abs() + (p[2] as f32 - mr).abs();
        let sat = 3.0 * (h[1] as f32 - ms).max(0.0);
        let ink = (l1.max(sat) / 765.0 * 255.0).round().clamp(0.0, 255.0) as u8;
        out.data[i] = ink;
    }
    out
}

fn detect_gold_crown(frame_bgr: &ImageBgr, tile: PixelBox) -> bool {
    let area = Rect::new(tile.x - 3, tile.y - 6, tile.width + 6, tile.height + 12)
        .intersect(frame_bgr.bounds());
    let crop = frame_bgr.crop(area);
    if crop.width < 12 || crop.height < 12 {
        return false;
    }
    let hsv = cvt_bgr_to_hsv(&crop);
    let mut gold_ring = 0usize;
    let mut ring_total = 0usize;
    for y in 0..crop.height {
        let in_y = y < 4 || y + 4 >= crop.height;
        for x in 0..crop.width {
            if !in_y && x >= 4 && x + 4 < crop.width {
                continue;
            }
            ring_total += 1;
            let p = hsv.get(x, y);
            if (12..=28).contains(&p[0]) && p[1] >= 125 && p[2] >= 151 {
                gold_ring += 1;
            }
        }
    }
    ring_total > 0 && (gold_ring as f64 / ring_total as f64) >= 0.14
}

// ----------------------------------------------------------------------------- RemnantReader + Scroll Stitching

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemnantWindow {
    pub mode: UiMode,
    pub list: PixelBox,
    pub right_edge: i32,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemnantRow {
    pub count: u32,
    pub text: String,
    pub y: i32,
    pub runes: Vec<String>,
}

pub struct RemnantReader {
    anchor: ImageGray,
}

impl RemnantReader {
    pub fn load(ui_dir: impl AsRef<Path>) -> anyhow::Result<Self> {
        Ok(Self {
            anchor: imread_gray(ui_dir.as_ref().join("runeshape-page.png"))?,
        })
    }

    pub fn locate(&self, bgr: &ImageBgr) -> Option<RemnantWindow> {
        let specs = [
            (
                UiMode::Controller,
                280,
                PixelBox::new(70, 345, 670, 745),
                772,
            ),
            (
                UiMode::KeyboardMouse,
                128,
                PixelBox::new(70, 190, 670, 705),
                776,
            ),
        ];
        let mut best: Option<RemnantWindow> = None;
        for (mode, y, list, right_edge) in specs {
            let (score, _) = anchor_in_row(bgr, &self.anchor, y, 16);
            if score >= 0.65 && best.as_ref().is_none_or(|b| score > b.score) {
                best = Some(RemnantWindow {
                    mode,
                    list,
                    right_edge,
                    score,
                });
            }
        }
        best
    }

    pub fn parse_reward_line(line: &str) -> Option<(u32, String)> {
        let t = line.trim();
        if let Some(pos) = t.find(['x', 'X', '×']) {
            let left = t[..pos].trim();
            let right = t[pos + 1..].trim();
            if !left.is_empty() && left.len() <= 3 && right.len() >= 3 {
                let mut digits = String::new();
                for ch in left.chars() {
                    let mapped = match ch {
                        '0'..='9' => ch,
                        'O' | 'o' | 'Q' | 'D' => '0',
                        'Z' | 'z' => '2',
                        'S' | 's' => '5',
                        'B' => '8',
                        'l' | 'I' | 'i' | '|' | '!' => '1',
                        _ => return None,
                    };
                    digits.push(mapped);
                }
                if let Ok(n) = digits.parse::<u32>() {
                    return if n > 0 {
                        Some((n, right.to_string()))
                    } else {
                        None
                    };
                }
            }
        }
        let letters = t.chars().filter(|c| c.is_alphabetic()).count();
        if letters >= 3 {
            Some((1, t.to_string()))
        } else {
            None
        }
    }
}

// ----------------------------------------------------------------------------- RuneChain

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainLink {
    pub key: String,
    pub runes: Vec<String>,
    pub provisional: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuneChain {
    pub active_expedition: Vec<ChainLink>,
    pub completed: Vec<Vec<ChainLink>>,
}

impl RuneChain {
    pub fn record_choice(&mut self, key: String, runes: Vec<String>, provisional: bool) {
        if runes.is_empty() {
            return;
        }
        if let Some(existing) = self.active_expedition.iter_mut().find(|l| l.key == key) {
            existing.runes = runes;
            existing.provisional = provisional;
        } else {
            self.active_expedition.push(ChainLink {
                key,
                runes,
                provisional,
            });
        }
    }

    pub fn complete_expedition(&mut self) {
        if !self.active_expedition.is_empty() {
            let done = std::mem::take(&mut self.active_expedition);
            self.completed.push(done);
        }
    }

    pub fn clear_for_new_map(&mut self) {
        self.active_expedition.clear();
        self.completed.clear();
    }

    pub fn active_rune_ids(&self) -> Vec<&str> {
        self.active_expedition
            .iter()
            .flat_map(|l| l.runes.iter().map(|s| s.as_str()))
            .collect()
    }
}

// ----------------------------------------------------------------------------- CounterDigits (Explosives counter)

pub struct CounterDigits {
    templates: HashMap<(String, u32), Vec<(char, ImageGray)>>,
}

impl CounterDigits {
    pub fn load(ui_dir: impl AsRef<Path>) -> Self {
        let mut templates = HashMap::new();
        let base = ui_dir.as_ref().join("counter");
        for kind in ["box", "line"] {
            for h in [1080u32, 1440, 2160] {
                let dir = base.join(kind).join(h.to_string());
                if !dir.is_dir() {
                    continue;
                }
                let mut list = Vec::new();
                for (fname, ch) in [
                    ("0", '0'),
                    ("1", '1'),
                    ("2", '2'),
                    ("3", '3'),
                    ("4", '4'),
                    ("5", '5'),
                    ("6", '6'),
                    ("7", '7'),
                    ("8", '8'),
                    ("9", '9'),
                    ("slash", '/'),
                ] {
                    let p = dir.join(format!("{fname}.png"));
                    if p.exists()
                        && let Ok(img) = imread_gray(p)
                    {
                        list.push((ch, img));
                    }
                }
                if !list.is_empty() {
                    templates.insert((kind.to_string(), h), list);
                }
            }
        }
        Self { templates }
    }

    pub fn read(&self, bgr: &ImageBgr, kind: &str, native_height: u32) -> Option<String> {
        let best_h = [1080u32, 1440, 2160]
            .into_iter()
            .min_by_key(|&h| h.abs_diff(native_height))?;
        let tpls = self.templates.get(&(kind.to_string(), best_h))?;
        let kept = undimmed_gray(bgr, 180);
        let (_, _, blobs) = connected_components_with_stats(&kept, Connectivity::Eight);

        let mut hits: Vec<(i32, i32, f64, char)> = Vec::new();
        for (ch, tpl) in tpls {
            if tpl.width > kept.width || tpl.height > kept.height {
                continue;
            }
            let map = match_template_gray(&kept, tpl, MatchMethod::CcoeffNormed);
            for y in 0..map.height {
                for x in 0..map.width {
                    let s = map.get(x, y) as f64;
                    if s >= 0.90 {
                        hits.push((x as i32, tpl.width as i32, s, *ch));
                    }
                }
            }
        }
        hits.sort_by(|a, b| b.2.total_cmp(&a.2));
        let mut chosen: Vec<(i32, i32, f64, char)> = Vec::new();
        for h in hits {
            let ov = chosen.iter().any(|c| {
                let d = (h.0 + h.1).min(c.0 + c.1) - h.0.max(c.0);
                d as f64 > 0.4 * h.1.min(c.1) as f64
            });
            if !ov {
                chosen.push(h);
            }
        }
        if chosen.is_empty() || blobs.is_empty() {
            return None;
        }
        chosen.sort_by_key(|c| c.0);
        Some(chosen.into_iter().map(|c| c.3).collect())
    }
}

// Keep unused imports clean if needed
#[allow(dead_code)]
fn _keep_integral_used(g: &ImageGray) -> Vec<u64> {
    let _ = ImageF32::new(1, 1, 0.0);
    let _ = cvt_bgr_to_gray;
    integral_gray(g)
}
