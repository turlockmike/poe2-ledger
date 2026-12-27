//! What the overlay draws, as a list of simple steps.
//!
//! The layout modules only write to a [`Canvas`], so everything about where things go and what they
//! say can be tested without a window or a graphics card. `painter` turns the list into Direct2D.

/// A rectangle in overlay pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HudRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl HudRect {
    #[inline]
    pub fn ltrb(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    #[inline]
    pub fn width(self) -> f32 {
        self.right - self.left
    }

    #[inline]
    pub fn height(self) -> f32 {
        self.bottom - self.top
    }
}

/// A rectangle with the same radius on every corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoundRect {
    pub rect: HudRect,
    pub radius: f32,
}

impl RoundRect {
    pub fn new(rect: HudRect, radius: f32) -> Self {
        Self { rect, radius }
    }
}

/// Straight (not premultiplied) colour, each channel 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// `#RRGGBB` plus an opacity. Anything unreadable, such as a bad user theme, becomes grey.
    pub fn hex(hex: &str, alpha: f32) -> Self {
        let h = hex.trim().trim_start_matches('#');
        if h.len() == 6
            && h.is_ascii()
            && let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&h[0..2], 16),
                u8::from_str_radix(&h[2..4], 16),
                u8::from_str_radix(&h[4..6], 16),
            )
        {
            return Self::rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, alpha);
        }
        Self::rgba(0.70, 0.70, 0.74, alpha)
    }
}

/// Which typeface a piece of text uses. `fonts` gives each one its size, weight and alignment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Font {
    /// Price labels when the label carries no style of its own: the theme's three sizes.
    LabelLow,
    LabelMid,
    LabelHigh,
    /// The small "each" price in the top right of a stack.
    LabelUnit,
    Summary,
    CardTitle,
    CardMeta,
    CardStat,
    CardNote,
    HudHero,
    HudAction,
    HudActionSm,
    HudSubline,
    HudMod,
    HudBadge,
    /// A price label with its own size, in pixels.
    Label {
        size: f32,
        dim: bool,
    },
    /// The headline of an item filter badge, in pixels.
    FilterBadge {
        size: f32,
    },
}

/// An icon that is known to be available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Icon {
    DivineOrb,
    /// Name as normalised by `poe2_core::icons::normalize_icon_key`.
    Named(String),
}

/// Says which icons exist. Layout needs to know, because text moves over when an icon is missing.
pub trait IconSource {
    /// The Divine Orb picture used beside price labels.
    fn divine(&self) -> Option<Icon>;
    /// Any currency, omen, bone or essence by its in-game name.
    fn find(&mut self, name: &str) -> Option<Icon>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum DrawOp {
    Fill {
        rect: HudRect,
        color: Color,
    },
    Stroke {
        rect: HudRect,
        width: f32,
        color: Color,
    },
    FillRound {
        shape: RoundRect,
        color: Color,
    },
    StrokeRound {
        shape: RoundRect,
        width: f32,
        color: Color,
    },
    /// Soft dark patch behind a price label, cut off at `rect`.
    Vignette {
        rect: HudRect,
        center: (f32, f32),
        radius: (f32, f32),
    },
    Text {
        text: String,
        font: Font,
        rect: HudRect,
        color: Color,
        /// Cut the text off at `rect`.
        clip: bool,
    },
    /// Text with a one pixel dark outline, readable on any background.
    OutlinedText {
        text: String,
        font: Font,
        rect: HudRect,
        color: Color,
    },
    Icon {
        icon: Icon,
        rect: HudRect,
        alpha: f32,
    },
    /// Make this area fully transparent again.
    Punch {
        rect: HudRect,
    },
}

/// Collects [`DrawOp`]s in paint order. Shapes and text use the colour that was set last.
pub struct Canvas {
    pub width: f32,
    pub height: f32,
    color: Color,
    ops: Vec<DrawOp>,
}

impl Canvas {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            color: Color::rgba(1.0, 1.0, 1.0, 1.0),
            ops: Vec::new(),
        }
    }

    pub fn into_ops(self) -> Vec<DrawOp> {
        self.ops
    }

    pub fn color(&mut self, hex: &str, alpha: f32) {
        self.color = Color::hex(hex, alpha);
    }

    pub fn set_color(&mut self, color: Color) {
        self.color = color;
    }

    pub fn fill(&mut self, rect: HudRect) {
        self.ops.push(DrawOp::Fill {
            rect,
            color: self.color,
        });
    }

    pub fn stroke(&mut self, rect: HudRect, width: f32) {
        self.ops.push(DrawOp::Stroke {
            rect,
            width,
            color: self.color,
        });
    }

    pub fn fill_round(&mut self, shape: RoundRect) {
        self.ops.push(DrawOp::FillRound {
            shape,
            color: self.color,
        });
    }

    pub fn stroke_round(&mut self, shape: RoundRect, width: f32) {
        self.ops.push(DrawOp::StrokeRound {
            shape,
            width,
            color: self.color,
        });
    }

    pub fn vignette(&mut self, rect: HudRect, center: (f32, f32), radius: (f32, f32)) {
        self.ops.push(DrawOp::Vignette {
            rect,
            center,
            radius,
        });
    }

    /// Text that is cut off at the edge of `rect`.
    pub fn text(&mut self, text: impl Into<String>, font: Font, rect: HudRect) {
        self.push_text(text.into(), font, rect, true);
    }

    /// Text that may run past `rect`.
    pub fn text_unclipped(&mut self, text: impl Into<String>, font: Font, rect: HudRect) {
        self.push_text(text.into(), font, rect, false);
    }

    fn push_text(&mut self, text: String, font: Font, rect: HudRect, clip: bool) {
        self.ops.push(DrawOp::Text {
            text,
            font,
            rect,
            color: self.color,
            clip,
        });
    }

    pub fn outlined_text(&mut self, text: impl Into<String>, font: Font, rect: HudRect) {
        self.ops.push(DrawOp::OutlinedText {
            text: text.into(),
            font,
            rect,
            color: self.color,
        });
    }

    pub fn icon(&mut self, icon: &Icon, rect: HudRect) {
        self.icon_with_alpha(icon, rect, 1.0);
    }

    pub fn icon_with_alpha(&mut self, icon: &Icon, rect: HudRect, alpha: f32) {
        self.ops.push(DrawOp::Icon {
            icon: icon.clone(),
            rect,
            alpha,
        });
    }

    pub fn punch(&mut self, rect: HudRect) {
        self.ops.push(DrawOp::Punch { rect });
    }
}
