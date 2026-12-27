//! Lays out a whole overlay frame: price labels, the summary pill, tooltip cutouts, cards and
//! item filter badges, in the order they are painted.

use super::canvas::{Canvas, Color, DrawOp, Font, HudRect, IconSource, RoundRect};
use super::fonts::FontSizes;
use super::{craft_card, expedition_card, unveil_card, upgrade_card};
use poe2_core::item_filter::FilterIcon;
use poe2_core::models::{HudFilterBadge, HudLabel, HudScene, PriceTier};

const UNIT_HINT: Color = Color::rgba(0.76, 0.79, 0.85, 0.85);
const PLATE: Color = Color::rgba(0.04, 0.05, 0.07, 0.88);
const GOLD_BORDER: Color = Color::rgba(0.95, 0.79, 0.41, 0.55);
const LIGHT_TEXT: Color = Color::rgba(0.96, 0.94, 0.89, 1.0);

/// Pixels per 1440p reference pixel, kept within a usable range.
pub fn scene_scale(scene: &HudScene) -> f32 {
    (scene.scale as f32).clamp(0.25, 4.0)
}

/// Everything to paint for `scene` on an overlay of `width` by `height` pixels.
pub fn layout_scene(
    scene: &HudScene,
    width: f32,
    height: f32,
    icons: &mut dyn IconSource,
) -> Vec<DrawOp> {
    let mut canvas = Canvas::new(width, height);
    let c = &mut canvas;
    let s = scene_scale(scene);
    let crop_left = scene.crop_left as f32;

    for label in &scene.labels {
        draw_label(c, scene, label, s, icons);
    }
    draw_summary(c, scene, s, icons);

    // Clear the game's tooltip boxes so labels look tucked underneath them.
    let pad = 2.0 * s;
    for cut in &scene.cutouts {
        c.punch(HudRect::ltrb(
            (cut.x as f32 * s + crop_left - pad).max(0.0),
            (cut.y as f32 * s - pad).max(0.0),
            (cut.x + cut.width) as f32 * s + crop_left + pad,
            (cut.y + cut.height) as f32 * s + pad,
        ));
    }

    if let Some(ref card) = scene.upgrade_card {
        if let Some(ref craft) = card.craft_hud {
            craft_card::draw(
                c,
                craft,
                (card.anchor_x, card.anchor_y),
                scene.screen,
                s,
                icons,
            );
        } else {
            upgrade_card::draw(c, card, scene.screen, s);
        }
    }
    if let Some(ref unveil) = scene.unveil_card {
        unveil_card::draw(c, unveil, s, icons);
    }
    if let Some(ref expedition) = scene.expedition_card {
        expedition_card::draw(c, expedition, s);
    }
    for badge in &scene.filter_badges {
        draw_filter_badge(c, badge, crop_left, s, icons);
    }
    canvas.into_ops()
}

/// Font, text colour, icon size and icon opacity of a price label.
fn label_style(scene: &HudScene, label: &HudLabel, s: f32) -> (Font, Color, f32, f32) {
    if let (Some(hex), Some(size)) = (&label.color, label.font_size) {
        let size = size.clamp(8.0, 24.0);
        let icon_pad = if !label.dim && size >= 13.0 { 1.0 } else { 0.5 };
        return (
            Font::Label {
                size: (size * s).max(4.0),
                dim: label.dim,
            },
            Color::hex(hex, if label.dim { 0.88 } else { 1.0 }),
            (size + icon_pad) * s,
            if label.dim { 0.84 } else { 1.0 },
        );
    }
    // A label without its own style follows the theme's three price tiers.
    let theme = &scene.theme;
    let sizes = FontSizes::new(theme, s);
    match label.tier {
        PriceTier::Low | PriceTier::Normal => (
            Font::LabelLow,
            Color::hex(&theme.low_color, 0.88),
            (sizes.low + 0.5) * s,
            0.84,
        ),
        PriceTier::High => (
            Font::LabelMid,
            Color::hex(&theme.mid_color, 1.0),
            (sizes.mid + 0.5) * s,
            1.0,
        ),
        PriceTier::Divine => (
            Font::LabelHigh,
            Color::hex(&theme.high_color, 1.0),
            (sizes.high + 1.0) * s,
            1.0,
        ),
    }
}

fn draw_label(
    c: &mut Canvas,
    scene: &HudScene,
    label: &HudLabel,
    s: f32,
    icons: &mut dyn IconSource,
) {
    let x0 = label.bounds.x as f32 * s + scene.crop_left as f32;
    let y0 = label.bounds.y as f32 * s;
    let w = label.bounds.width as f32 * s;
    let h = label.bounds.height as f32 * s;

    // Frame around cells that need attention, such as a listing to reprice.
    if label.highlight {
        let cell = RoundRect::new(
            HudRect::ltrb(
                x0 + 1.5 * s,
                y0 + 1.5 * s,
                x0 + w - 1.5 * s,
                y0 + h - 1.5 * s,
            ),
            3.0 * s,
        );
        let hex = label.color.as_deref().unwrap_or("#FF6B63");
        c.color(hex, 0.11);
        c.fill_round(cell);
        c.color(hex, 0.92);
        c.stroke_round(cell, 1.75 * s);
    }

    c.vignette(
        HudRect::ltrb(
            x0 + 2.0 * s,
            y0 + h - 32.0 * s,
            x0 + w - 2.0 * s,
            y0 + h - 1.0 * s,
        ),
        (x0 + 18.0 * s, y0 + h - 9.0 * s),
        (42.0 * s, 32.0 * s),
    );

    let (font, color, icon_size, icon_alpha) = label_style(scene, label, s);
    let pad = 4.0 * s;
    let bottom_y = y0 + h - 2.5 * s;
    let mut text_left = x0 + pad;
    if label.show_div_icon
        && let Some(icon) = icons.divine()
    {
        c.icon_with_alpha(
            &icon,
            HudRect::ltrb(
                x0 + pad,
                bottom_y - icon_size,
                x0 + pad + icon_size,
                bottom_y,
            ),
            icon_alpha,
        );
        text_left = x0 + pad + icon_size + 1.5 * s;
    }
    c.set_color(color);
    c.outlined_text(
        &label.text,
        font,
        HudRect::ltrb(
            text_left,
            bottom_y - 20.0 * s,
            x0 + w + 24.0 * s,
            bottom_y + 1.0 * s,
        ),
    );

    // The price of one, in the free top right corner of a stack.
    if let Some(ref unit) = label.unit_hint {
        c.set_color(UNIT_HINT);
        c.outlined_text(
            unit,
            Font::LabelUnit,
            HudRect::ltrb(x0 + 2.0 * s, y0 + 2.5 * s, x0 + w - pad, y0 + 18.0 * s),
        );
    }
}

/// The totals pill: in the stash header when its place is known, otherwise top right.
fn draw_summary(c: &mut Canvas, scene: &HudScene, s: f32, icons: &mut dyn IconSource) {
    let lines = &scene.summary_lines;
    if lines.is_empty() {
        return;
    }
    let rect = if let Some(anchor) = scene.summary_anchor {
        let crop_left = scene.crop_left as f32;
        let extra_h = ((lines.len().saturating_sub(1)) as f32) * 20.0;
        HudRect::ltrb(
            anchor.x as f32 * s + crop_left,
            anchor.y as f32 * s,
            (anchor.x + anchor.width) as f32 * s + crop_left,
            (anchor.y + anchor.height) as f32 * s + extra_h * s,
        )
    } else {
        let bar_w = 340.0 * s;
        let bar_h = (26.0 * lines.len() as f32 + 4.0) * s;
        HudRect::ltrb(
            c.width - bar_w - 16.0 * s,
            10.0 * s,
            c.width - 16.0 * s,
            10.0 * s + bar_h,
        )
    };
    let plate = RoundRect::new(rect, 5.0 * s);
    c.set_color(PLATE);
    c.fill_round(plate);
    c.set_color(GOLD_BORDER);
    c.stroke_round(plate, 1.0 * s);

    let mut text_x = rect.left + 10.0 * s;
    if let Some(icon) = icons.divine() {
        let sz = 16.0 * s;
        let cy = (rect.top + rect.bottom) * 0.5;
        c.icon(
            &icon,
            HudRect::ltrb(
                rect.left + 8.0 * s,
                cy - sz * 0.5,
                rect.left + 8.0 * s + sz,
                cy + sz * 0.5,
            ),
        );
        text_x = rect.left + 28.0 * s;
    }
    c.set_color(LIGHT_TEXT);
    c.text_unclipped(
        lines.join("\n"),
        Font::Summary,
        HudRect::ltrb(text_x, rect.top, rect.right - 8.0 * s, rect.bottom),
    );
}

/// An item filter banner, or the smaller pin that marks a slot.
fn draw_filter_badge(
    c: &mut Canvas,
    badge: &HudFilterBadge,
    crop_left: f32,
    s: f32,
    icons: &mut dyn IconSource,
) {
    let x0 = (badge.bounds.x as f32 * s + crop_left).max(4.0);
    let y0 = (badge.bounds.y as f32 * s).max(4.0);
    let w = (badge.bounds.width as f32 * s).max(36.0);
    let h = (badge.bounds.height as f32 * s).max(20.0);
    let rect = HudRect::ltrb(
        x0,
        y0,
        (x0 + w).min(c.width - 4.0),
        (y0 + h).min(c.height - 4.0),
    );
    let (radius, bg_alpha, border) = if badge.is_pin {
        (4.0 * s, 0.88, 1.5 * s)
    } else {
        (6.0 * s, 0.94, 2.0 * s)
    };
    let plate = RoundRect::new(rect, radius);
    c.color(&badge.bg_color, bg_alpha);
    c.fill_round(plate);
    c.color(&badge.color, 1.0);
    c.stroke_round(plate, border);

    let mut text_x = rect.left + 8.0 * s;
    if badge.icon == FilterIcon::Divine
        && let Some(icon) = icons.divine()
    {
        let isz = (badge.font_size.clamp(11.0, 26.0) + 2.0) * s;
        let cy = (rect.top + rect.bottom) * 0.5;
        let ir = HudRect::ltrb(
            rect.left + 7.0 * s,
            cy - isz * 0.5,
            rect.left + 7.0 * s + isz,
            cy + isz * 0.5,
        );
        c.icon(&icon, ir);
        text_x = ir.right + 6.0 * s;
    }

    let glyph = if badge.icon == FilterIcon::Divine {
        ""
    } else {
        badge.icon.glyph()
    };
    let headline = if glyph.is_empty() {
        badge.label.clone()
    } else {
        format!("{glyph} {}", badge.label)
    };
    let font = Font::FilterBadge {
        size: (badge.font_size.clamp(10.0, 28.0) * s).max(8.0),
    };
    if let Some(ref sub) = badge.subline
        && !badge.is_pin
    {
        let top_rect = HudRect::ltrb(
            text_x,
            rect.top + 3.0 * s,
            rect.right - 8.0 * s,
            rect.top + (rect.bottom - rect.top) * 0.56,
        );
        c.outlined_text(headline, font, top_rect);
        c.set_color(LIGHT_TEXT);
        c.outlined_text(
            sub,
            Font::Summary,
            HudRect::ltrb(
                text_x,
                top_rect.bottom - 1.0 * s,
                rect.right - 8.0 * s,
                rect.bottom - 3.0 * s,
            ),
        );
    } else {
        c.outlined_text(
            headline,
            font,
            HudRect::ltrb(text_x, rect.top, rect.right - 6.0 * s, rect.bottom),
        );
    }
}
