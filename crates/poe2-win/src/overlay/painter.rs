//! Turns [`DrawOp`]s into Direct2D calls.
//!
//! Knows nothing about windows or about what the overlay shows; it paints a list onto any surface.

use super::canvas::{Color, DrawOp, Font, HudRect, Icon, IconSource, RoundRect};
use super::fonts::{Align, Family, FontSizes, FontSpec};
use poe2_core::icons::{IconCatalog, normalize_icon_key};
use poe2_cv::imread_bgra;
use std::collections::HashMap;
use std::path::Path;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
    D2D1_COLOR_SPACE_SRGB, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_PRIMITIVE_BLEND_COPY, D2D1_PRIMITIVE_BLEND_SOURCE_OVER,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap1,
    ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1RadialGradientBrush, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_FAR, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows::core::w;

const OUTLINE: Color = Color::rgba(0.0, 0.0, 0.0, 0.96);
const TRANSPARENT: Color = Color::rgba(0.0, 0.0, 0.0, 0.0);

/// Sized fonts kept before the cache starts over. Zooming or restyling creates new sizes.
const MAX_SIZED_FONTS: usize = 64;

impl From<Color> for D2D1_COLOR_F {
    fn from(c: Color) -> Self {
        Self {
            r: c.r,
            g: c.g,
            b: c.b,
            a: c.a,
        }
    }
}

impl From<HudRect> for D2D_RECT_F {
    fn from(r: HudRect) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

impl From<RoundRect> for D2D1_ROUNDED_RECT {
    fn from(shape: RoundRect) -> Self {
        Self {
            rect: shape.rect.into(),
            radiusX: shape.radius,
            radiusY: shape.radius,
        }
    }
}

/// Decoded icon pictures, loaded when first asked for.
struct Icons {
    d2d_ctx: ID2D1DeviceContext,
    divine: Option<ID2D1Bitmap1>,
    catalog: Option<IconCatalog>,
    /// By normalised name; `None` for names without a picture.
    cache: HashMap<String, Option<ID2D1Bitmap1>>,
}

impl IconSource for Icons {
    fn divine(&self) -> Option<Icon> {
        self.divine.as_ref().map(|_| Icon::DivineOrb)
    }

    fn find(&mut self, name: &str) -> Option<Icon> {
        let key = normalize_icon_key(name);
        if key.is_empty() {
            return None;
        }
        if (key == "divine orb" || key == "divine") && self.divine.is_some() {
            return Some(Icon::DivineOrb);
        }
        if !self.cache.contains_key(&key) {
            let loaded = self
                .catalog
                .as_ref()
                .and_then(|catalog| catalog.resolve(name))
                .and_then(|path| unsafe { load_trimmed_d2d_bitmap(&self.d2d_ctx, &path).ok() });
            self.cache.insert(key.clone(), loaded);
        }
        self.cache[&key].is_some().then_some(Icon::Named(key))
    }
}

impl Icons {
    fn bitmap(&self, icon: &Icon) -> Option<&ID2D1Bitmap1> {
        match icon {
            Icon::DivineOrb => self.divine.as_ref(),
            Icon::Named(key) => self.cache.get(key)?.as_ref(),
        }
    }

    fn prewarm(&mut self) {
        if self.catalog.is_some() {
            for name in COMMON_ICONS {
                self.find(name);
            }
        }
    }
}

struct Fonts {
    sizes: FontSizes,
    /// In the order of [`Font::FIXED`].
    fixed: Vec<IDWriteTextFormat>,
    /// By size in tenths of a pixel, then dim label, bold label or filter badge.
    sized: HashMap<(u32, u8), IDWriteTextFormat>,
}

impl Fonts {
    fn build(dwrite: &IDWriteFactory, sizes: FontSizes) -> windows::core::Result<Self> {
        let fixed = Font::FIXED
            .into_iter()
            .map(|font| text_format(dwrite, &font.spec(&sizes)))
            .collect::<windows::core::Result<_>>()?;
        Ok(Self {
            sizes,
            fixed,
            sized: HashMap::new(),
        })
    }

    fn get(&mut self, dwrite: &IDWriteFactory, font: Font) -> &IDWriteTextFormat {
        let (key, fallback) = match font {
            Font::Label { size, dim } => {
                (((size * 10.0).round() as u32, dim as u8), Font::LabelMid)
            }
            Font::FilterBadge { size } => (((size * 10.0).round() as u32, 2), Font::Summary),
            fixed => return self.fixed(fixed),
        };
        if !self.sized.contains_key(&key) {
            let Ok(format) = text_format(dwrite, &font.spec(&self.sizes)) else {
                return self.fixed(fallback);
            };
            if self.sized.len() >= MAX_SIZED_FONTS {
                self.sized.clear();
            }
            self.sized.insert(key, format);
        }
        &self.sized[&key]
    }

    fn fixed(&self, font: Font) -> &IDWriteTextFormat {
        // A test checks that every font in use is listed; the wrong font still beats a crash.
        let index = Font::FIXED.iter().position(|f| *f == font).unwrap_or(0);
        &self.fixed[index]
    }

    /// Whether `sizes` differs enough from the current ones to be visible.
    fn outdated(&self, sizes: &FontSizes) -> bool {
        let key = |z: &FontSizes| [z.low * z.scale, z.mid * z.scale, z.high * z.scale, z.scale];
        let pairs = key(&self.sizes).into_iter().zip(key(sizes));
        pairs.into_iter().any(|(a, b)| (a - b).abs() > 1e-3)
    }
}

fn text_format(
    dwrite: &IDWriteFactory,
    spec: &FontSpec,
) -> windows::core::Result<IDWriteTextFormat> {
    let family = match spec.family {
        Family::Sans => w!("Segoe UI"),
        Family::Serif => w!("Georgia"),
    };
    let weight = if spec.bold {
        DWRITE_FONT_WEIGHT_BOLD
    } else {
        DWRITE_FONT_WEIGHT_SEMI_BOLD
    };
    unsafe {
        let format = dwrite.CreateTextFormat(
            family,
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            spec.size,
            w!("en-US"),
        )?;
        format.SetTextAlignment(match spec.horizontal {
            Align::Start => DWRITE_TEXT_ALIGNMENT_LEADING,
            Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
            Align::End => DWRITE_TEXT_ALIGNMENT_TRAILING,
        })?;
        format.SetParagraphAlignment(match spec.vertical {
            Align::Start => DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
            Align::Center => DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            Align::End => DWRITE_PARAGRAPH_ALIGNMENT_FAR,
        })?;
        let _ = format.SetWordWrapping(if spec.wrap {
            DWRITE_WORD_WRAPPING_WRAP
        } else {
            DWRITE_WORD_WRAPPING_NO_WRAP
        });
        if spec.ellipsis
            && let Ok(sign) = dwrite.CreateEllipsisTrimmingSign(&format)
        {
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            let _ = format.SetTrimming(&trimming, Some(&sign));
        }
        Ok(format)
    }
}

pub struct Painter {
    _d2d_device: ID2D1Device,
    d2d_ctx: ID2D1DeviceContext,
    dwrite: IDWriteFactory,
    brush: ID2D1SolidColorBrush,
    outline_brush: ID2D1SolidColorBrush,
    radial_brush: ID2D1RadialGradientBrush,
    fonts: Fonts,
    icons: Icons,
}

impl Painter {
    /// `div_icon_path` is the Divine Orb picture. The icon catalog is looked for in the folders
    /// above it, because it normally is `<data folder>/catalog/images/<hash>.webp`.
    pub fn new(device: &IDXGIDevice, div_icon_path: Option<&Path>) -> anyhow::Result<Self> {
        unsafe {
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d_device = factory.CreateDevice(device)?;
            let d2d_ctx = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let mut icons = Icons {
                d2d_ctx: d2d_ctx.clone(),
                divine: div_icon_path.and_then(|p| load_trimmed_d2d_bitmap(&d2d_ctx, p).ok()),
                catalog: div_icon_path.and_then(|p| {
                    let folders = p.ancestors().skip(1).take(4);
                    folders
                        .into_iter()
                        .find_map(IconCatalog::load_from_data_dir)
                }),
                cache: HashMap::new(),
            };
            icons.prewarm();

            let sizes = FontSizes {
                low: 10.0,
                mid: 12.0,
                high: 13.5,
                scale: 1.0,
            };
            Ok(Self {
                _d2d_device: d2d_device,
                brush: d2d_ctx.CreateSolidColorBrush(&TRANSPARENT.into(), None)?,
                outline_brush: d2d_ctx.CreateSolidColorBrush(&OUTLINE.into(), None)?,
                radial_brush: vignette_brush(&d2d_ctx)?,
                fonts: Fonts::build(&dwrite, sizes)?,
                d2d_ctx,
                dwrite,
                icons,
            })
        }
    }

    /// The icons this painter can draw.
    pub fn icons(&mut self) -> &mut dyn IconSource {
        &mut self.icons
    }

    pub fn set_icon_catalog(&mut self, catalog: IconCatalog) {
        self.icons.catalog = Some(catalog);
        self.icons.cache.clear();
        self.icons.prewarm();
    }

    /// Let go of the surface that was painted last, so its owner can resize it.
    pub fn release_surface(&self) {
        unsafe { self.d2d_ctx.SetTarget(None) };
    }

    /// Replace everything on `surface` with `ops`; an empty list makes it fully transparent.
    pub fn paint(
        &mut self,
        surface: &IDXGISurface,
        sizes: Option<FontSizes>,
        ops: &[DrawOp],
    ) -> windows::core::Result<()> {
        if let Some(sizes) = sizes
            && self.fonts.outdated(&sizes)
            && let Ok(fonts) = Fonts::build(&self.dwrite, sizes)
        {
            self.fonts = fonts;
        }
        let props = bitmap_props(D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW);
        unsafe {
            let target = self
                .d2d_ctx
                .CreateBitmapFromDxgiSurface(surface, Some(&props))?;
            self.d2d_ctx.SetTarget(&target);
            self.d2d_ctx.BeginDraw();
            self.d2d_ctx.Clear(Some(&TRANSPARENT.into()));
            for op in ops {
                self.draw(op);
            }
            let result = self.d2d_ctx.EndDraw(None, None);
            self.d2d_ctx.SetTarget(None);
            result
        }
    }

    unsafe fn draw(&mut self, op: &DrawOp) {
        let (ctx, brush) = (&self.d2d_ctx, &self.brush);
        unsafe {
            match op {
                DrawOp::Fill { rect, color } => {
                    brush.SetColor(&(*color).into());
                    ctx.FillRectangle(&(*rect).into(), brush);
                }
                DrawOp::Stroke { rect, width, color } => {
                    brush.SetColor(&(*color).into());
                    ctx.DrawRectangle(&(*rect).into(), brush, *width, None);
                }
                DrawOp::FillRound { shape, color } => {
                    brush.SetColor(&(*color).into());
                    ctx.FillRoundedRectangle(&(*shape).into(), brush);
                }
                DrawOp::StrokeRound {
                    shape,
                    width,
                    color,
                } => {
                    brush.SetColor(&(*color).into());
                    ctx.DrawRoundedRectangle(&(*shape).into(), brush, *width, None);
                }
                DrawOp::Vignette {
                    rect,
                    center,
                    radius,
                } => {
                    let mut at = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES::default().center;
                    (at.X, at.Y) = *center;
                    self.radial_brush.SetCenter(at);
                    self.radial_brush.SetRadiusX(radius.0);
                    self.radial_brush.SetRadiusY(radius.1);
                    let rect: D2D_RECT_F = (*rect).into();
                    ctx.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    ctx.FillRectangle(&rect, &self.radial_brush);
                    ctx.PopAxisAlignedClip();
                }
                DrawOp::Text {
                    text,
                    font,
                    rect,
                    color,
                    clip,
                } => {
                    brush.SetColor(&(*color).into());
                    let wide: Vec<u16> = text.encode_utf16().collect();
                    let options = if *clip {
                        D2D1_DRAW_TEXT_OPTIONS_CLIP
                    } else {
                        Default::default()
                    };
                    let format = self.fonts.get(&self.dwrite, *font);
                    let rect = (*rect).into();
                    ctx.DrawText(&wide, format, &rect, brush, options, Default::default());
                }
                DrawOp::OutlinedText {
                    text,
                    font,
                    rect,
                    color,
                } => {
                    brush.SetColor(&(*color).into());
                    let wide: Vec<u16> = text.encode_utf16().collect();
                    let format = self.fonts.get(&self.dwrite, *font);
                    let draw = |dx: f32, dy: f32, brush: &ID2D1SolidColorBrush| {
                        let at = D2D_RECT_F {
                            left: rect.left + dx,
                            top: rect.top + dy,
                            right: rect.right + dx,
                            bottom: rect.bottom + dy,
                        };
                        ctx.DrawText(
                            &wide,
                            format,
                            &at,
                            brush,
                            Default::default(),
                            Default::default(),
                        );
                    };
                    for dy in [-1.0, 0.0, 1.0] {
                        for dx in [-1.0, 0.0, 1.0] {
                            if (dx, dy) != (0.0, 0.0) {
                                draw(dx, dy, &self.outline_brush);
                            }
                        }
                    }
                    draw(0.0, 0.0, brush);
                }
                DrawOp::Icon { icon, rect, alpha } => {
                    if let Some(bitmap) = self.icons.bitmap(icon) {
                        ctx.DrawBitmap(
                            bitmap,
                            Some(&(*rect).into()),
                            *alpha,
                            D2D1_INTERPOLATION_MODE_LINEAR,
                            None,
                            None,
                        );
                    }
                }
                DrawOp::Punch { rect } => {
                    brush.SetColor(&TRANSPARENT.into());
                    ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
                    ctx.FillRectangle(&(*rect).into(), brush);
                    ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                }
            }
        }
    }
}

/// Black that fades out from the centre.
unsafe fn vignette_brush(
    ctx: &ID2D1DeviceContext,
) -> windows::core::Result<ID2D1RadialGradientBrush> {
    let stop = |position, alpha| D2D1_GRADIENT_STOP {
        position,
        color: Color::rgba(0.0, 0.0, 0.0, alpha).into(),
    };
    unsafe {
        let stops = ctx.CreateGradientStopCollection(
            &[stop(0.0, 0.76), stop(0.65, 0.34), stop(1.0, 0.0)],
            D2D1_COLOR_SPACE_SRGB,
            D2D1_COLOR_SPACE_SRGB,
            D2D1_BUFFER_PRECISION_8BPC_UNORM,
            D2D1_EXTEND_MODE_CLAMP,
            D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        )?;
        ctx.CreateRadialGradientBrush(&Default::default(), None, &stops)
    }
}

fn bitmap_props(options: D2D1_BITMAP_OPTIONS) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: options,
        ..Default::default()
    }
}

unsafe fn load_trimmed_d2d_bitmap(
    ctx: &ID2D1DeviceContext,
    path: &Path,
) -> anyhow::Result<ID2D1Bitmap1> {
    let (bgra, _) = imread_bgra(path)?;
    // Trim transparent border so the Divine Orb fills the micro-icon cleanly
    let mut min_x = bgra.width;
    let mut min_y = bgra.height;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    for y in 0..bgra.height {
        for x in 0..bgra.width {
            if bgra.get(x, y)[3] > 20 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    anyhow::ensure!(max_x >= min_x && max_y >= min_y, "empty icon");
    let w = max_x - min_x + 1;
    let h = max_y - min_y + 1;
    let mut premul = Vec::with_capacity(w * h * 4);
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let p = bgra.get(x, y);
            let a = p[3] as f32 / 255.0;
            premul.push((p[0] as f32 * a).round() as u8);
            premul.push((p[1] as f32 * a).round() as u8);
            premul.push((p[2] as f32 * a).round() as u8);
            premul.push(p[3]);
        }
    }
    let props = bitmap_props(D2D1_BITMAP_OPTIONS_NONE);
    let bmp = unsafe {
        ctx.CreateBitmap(
            D2D_SIZE_U {
                width: w as u32,
                height: h as u32,
            },
            Some(premul.as_ptr() as *const _),
            (w * 4) as u32,
            &props,
        )?
    };
    Ok(bmp)
}

/// Icons decoded up front, so the first card after a copy does not wait for them.
const COMMON_ICONS: &[&str] = &[
    "Divine Orb",
    "Chaos Orb",
    "Exalted Orb",
    "Greater Exalted Orb",
    "Perfect Exalted Orb",
    "Greater Chaos Orb",
    "Perfect Chaos Orb",
    "Orb of Annulment",
    "Fracturing Orb",
    "Void Flux",
    "Essence of Horror",
    "Perfect Essence of Battle",
    "Perfect Essence of Alacrity",
    "Perfect Essence of Sorcery",
    "Perfect Essence of Haste",
    "Perfect Essence of the Body",
    "Perfect Essence of Ruin",
    "Perfect Essence of Command",
    "Sovereign Alloy",
    "Expansive Alloy",
    "Prismatic Alloy",
    "Adaptive Alloy",
    "Protective Alloy",
    "Runic Alloy",
    "Omen of Greater Exaltation",
    "Omen of Sinistral Exaltation",
    "Omen of Dextral Exaltation",
    "Omen of Sinistral Necromancy",
    "Omen of Dextral Necromancy",
    "Omen of Abyssal Echoes",
    "Omen of Sinistral Crystallisation",
    "Omen of Dextral Crystallisation",
    "Omen of Sinistral Erasure",
    "Omen of Dextral Erasure",
    "Omen of Sinistral Annulment",
    "Omen of Dextral Annulment",
    "Omen of Catalysing Exaltation",
    "Omen of Light",
    "Omen of Whittling",
    "Omen of the Sovereign",
    "Omen of the Liege",
    "Omen of the Blackblooded",
    "Preserved Rib",
    "Preserved Collarbone",
    "Preserved Jawbone",
    "Preserved Cranium",
    "Ancient Rib",
    "Gnawed Rib",
    "Gnawed Collarbone",
    "Gnawed Jawbone",
    "Incurable Hide",
    "Undying Hide",
    "Scarlet Hide",
    "Sanguine Iron",
    "Sovereign Iron",
    "Crimson Iron",
    "Auric Gold",
    "Eternal Gold",
    "Vermilion Gold",
    "Raw Bloodstone",
    "Sanguar Thread",
    "Sanguar Resin",
    "Sanguar Oil",
    "Blazing Flux",
    "Chilling Flux",
    "Crackling Flux",
    "Bloodvial of Eldra",
    "Bloodvial of Rithva",
    "Bloodvial of Sevira",
    "Bloodvial of Komaki",
    "Essence of the Sanguar",
    "Bloodbound Essence",
    "Essence of the Breach",
    "Orb of Transmutation",
    "Greater Orb of Transmutation",
    "Perfect Orb of Transmutation",
    "Orb of Augmentation",
    "Greater Orb of Augmentation",
    "Perfect Orb of Augmentation",
    "Adaptive Catalyst",
    "Carapace Catalyst",
    "Chayula's Catalyst",
    "Esh's Catalyst",
    "Flesh Catalyst",
    "Necrotic Catalyst",
    "Neural Catalyst",
    "Reaver Catalyst",
    "Sibilant Catalyst",
    "Skittering Catalyst",
    "Tul's Catalyst",
    "Uul-Netol's Catalyst",
    "Xoph's Catalyst",
];
