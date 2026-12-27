//! Size, weight and alignment of every overlay font.

use super::canvas::Font;
use poe2_core::state::HudTheme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// Segoe UI
    Sans,
    /// Georgia
    Serif,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontSpec {
    pub family: Family,
    pub size: f32,
    /// Bold, otherwise semi-bold.
    pub bold: bool,
    pub horizontal: Align,
    pub vertical: Align,
    pub wrap: bool,
    /// End text that does not fit with "...".
    pub ellipsis: bool,
}

/// The sizes everything else follows from: the user's label sizes and the resolution scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontSizes {
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    pub scale: f32,
}

impl FontSizes {
    pub fn new(theme: &HudTheme, scale: f32) -> Self {
        Self {
            low: theme.low_size.clamp(8.0, 20.0),
            mid: theme.mid_size.clamp(8.0, 22.0),
            high: theme.high_size.clamp(8.0, 24.0),
            scale,
        }
    }
}

impl Font {
    /// Every font whose size only depends on [`FontSizes`].
    pub const FIXED: [Font; 15] = [
        Font::LabelLow,
        Font::LabelMid,
        Font::LabelHigh,
        Font::LabelUnit,
        Font::Summary,
        Font::CardTitle,
        Font::CardMeta,
        Font::CardStat,
        Font::CardNote,
        Font::HudHero,
        Font::HudAction,
        Font::HudActionSm,
        Font::HudSubline,
        Font::HudMod,
        Font::HudBadge,
    ];

    pub fn spec(self, sizes: &FontSizes) -> FontSpec {
        use Align::{Center, End, Start};
        let s = sizes.scale;
        // Labels sit on the grid cell's bottom edge and may wrap; card text stays on one line.
        let label = |size: f32, bold, horizontal, vertical| FontSpec {
            family: Family::Sans,
            size,
            bold,
            horizontal,
            vertical,
            wrap: true,
            ellipsis: false,
        };
        let line = |family, size: f32, bold, horizontal| FontSpec {
            family,
            size,
            bold,
            horizontal,
            vertical: Center,
            wrap: false,
            ellipsis: true,
        };
        let sans = |size: f32, least: f32, bold, horizontal| {
            line(Family::Sans, (size * s).max(least), bold, horizontal)
        };
        let serif = |size: f32, bold, horizontal| {
            line(Family::Serif, (size * s).max(7.0), bold, horizontal)
        };
        match self {
            Font::LabelLow => label((sizes.low * s).max(4.0), false, Start, End),
            Font::LabelMid => label((sizes.mid * s).max(4.0), true, Start, End),
            Font::LabelHigh => label((sizes.high * s).max(4.0), true, Start, End),
            Font::LabelUnit => label((9.5 * s).max(4.0), false, End, Start),
            Font::Summary => label((12.0 * s).max(4.0), true, Start, Center),
            Font::CardTitle => serif(13.5, true, Start),
            Font::CardMeta => serif(11.0, false, End),
            Font::CardStat => serif(13.0, true, Center),
            Font::CardNote => sans(11.5, 7.0, false, Start),
            Font::HudHero => sans(23.0, 12.0, true, End),
            Font::HudAction => serif(15.0, true, Center),
            Font::HudActionSm => FontSpec {
                wrap: true,
                ..serif(11.8, true, Center)
            },
            Font::HudSubline => sans(10.5, 8.0, false, Center),
            Font::HudMod => sans(12.5, 9.0, false, Start),
            Font::HudBadge => sans(11.0, 8.0, true, Center),
            Font::Label { size, dim } => label(size, !dim, Start, End),
            Font::FilterBadge { size } => label(size, true, Start, Center),
        }
    }
}
