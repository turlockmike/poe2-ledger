//! The Expedition card: prices beside each reward row.

use super::canvas::{Canvas, Font, HudRect, RoundRect};
use poe2_core::models::{ExpeditionOverlayCard, ExpeditionRewardRow};

pub fn draw(c: &mut Canvas, card: &ExpeditionOverlayCard, s: f32) {
    if card.rows.is_empty() {
        return;
    }
    let vp_w = c.width;
    let vp_h = c.height;

    // Compact dark-gold panel header tag above `card.panel_box`
    let hdr_title = if card.title.is_empty() {
        "RUNESHAPE PRICES".to_string()
    } else {
        card.title.to_ascii_uppercase()
    };
    let margin = 6.0 * s;
    let hdr_w = ((hdr_title.chars().count() as f32) * 8.2 + 24.0).clamp(150.0, 320.0) * s;
    let hdr_h = 22.0 * s;
    let hdr_left = (card.panel_box.x as f32).clamp(margin, (vp_w - hdr_w - margin).max(margin));
    let hdr_top = (card.panel_box.y as f32 - hdr_h - 6.0 * s)
        .clamp(margin, (vp_h - hdr_h - margin).max(margin));
    let hdr_rect = HudRect::ltrb(
        hdr_left,
        hdr_top,
        (hdr_left + hdr_w).min(vp_w - margin),
        (hdr_top + hdr_h).min(vp_h - margin),
    );
    let hdr_rr = RoundRect::new(hdr_rect, 4.0 * s);
    c.color("#141009", 0.92);
    c.fill_round(hdr_rr);
    c.color("#c8aa6e", 0.90);
    c.stroke_round(hdr_rr, 1.1 * s);
    c.color("#f2d58a", 1.0);
    c.text(&hdr_title, Font::HudBadge, hdr_rect);

    for row in &card.rows {
        let lay = compute_expedition_row_layout(row, vp_w, vp_h, s);

        // Crisp bright-gold highlight border around the #1 BEST reward row
        if let Some(hl) = lay.row_highlight_rect {
            let hl_rr = RoundRect::new(hl, 4.0 * s);
            c.color("#ffd75e", 0.10);
            c.fill_round(hl_rr);
            c.color("#ffd75e", 0.96);
            c.stroke_round(hl_rr, 2.0 * s);
        }

        // Compact dark-gold price badge beside the reward row
        let pill = lay.price_pill_rect;
        let pill_rr = RoundRect::new(pill, 5.0 * s);
        let (bg_hex, brd_hex, brd_w, fg_hex) = if row.is_best {
            ("#211808", "#ffd75e", 1.6 * s, "#ffe794")
        } else if row.total_price_div >= 0.95 {
            ("#19130a", "#d9b464", 1.2 * s, "#f7dc88")
        } else {
            ("#13100b", "#8a7244", 1.0 * s, "#dfd1b4")
        };
        c.color(bg_hex, 0.94);
        c.fill_round(pill_rr);
        c.color(brd_hex, 0.95);
        c.stroke_round(pill_rr, brd_w);

        c.color(fg_hex, 1.0);
        c.text(&row.price_label, Font::HudBadge, pill);

        // Bright-gold "★ BEST" badge beside the #1 BEST price pill
        if let Some(best) = lay.best_badge_rect {
            let best_rr = RoundRect::new(best, 5.0 * s);
            c.color("#3a2909", 0.97);
            c.fill_round(best_rr);
            c.color("#ffd75e", 0.98);
            c.stroke_round(best_rr, 1.5 * s);
            c.color("#ffeb99", 1.0);
            c.text("★ BEST", Font::HudBadge, best);
        }
    }
}

/// Computed client-space rectangles for one Expedition reward row badge & optional `#1 BEST` highlight.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpeditionRowLayout {
    pub row_highlight_rect: Option<HudRect>,
    pub price_pill_rect: HudRect,
    pub best_badge_rect: Option<HudRect>,
}

/// Compute viewport-clamped Direct2D layout rects for one Expedition reward row:
/// places the dark-gold price badge at `anchor_box.x + anchor_box.width + 12 * s`,
/// vertically centered on `anchor_box`, and adds a crisp highlight border + `"★ BEST"`
/// badge for `row.is_best`, clamping everything strictly within the overlay viewport.
pub fn compute_expedition_row_layout(
    row: &ExpeditionRewardRow,
    viewport_w: f32,
    viewport_h: f32,
    s: f32,
) -> ExpeditionRowLayout {
    let margin = 6.0 * s;
    let max_x = (viewport_w - margin).max(margin + 1.0);
    let max_y = (viewport_h - margin).max(margin + 1.0);

    let pill_h = (if row.is_best { 28.0 } else { 24.0 }) * s;
    let char_w = 8.4 * s;
    let pill_w = ((row.price_label.chars().count().max(4) as f32) * char_w + 20.0 * s)
        .clamp(68.0 * s, 210.0 * s);
    let best_w = 68.0 * s;
    let gap = 6.0 * s;
    let total_w = if row.is_best {
        pill_w + gap + best_w
    } else {
        pill_w
    };

    let desired_x = (row.anchor_box.x + row.anchor_box.width) as f32 + 12.0 * s;
    let max_left = (viewport_w - total_w - margin).max(margin);
    let pill_left = desired_x.clamp(margin, max_left);

    let center_y = row.anchor_box.y as f32 + (row.anchor_box.height as f32) * 0.5;
    let max_top = (viewport_h - pill_h - margin).max(margin);
    let pill_top = (center_y - pill_h * 0.5).clamp(margin, max_top);

    let price_pill_rect = HudRect {
        left: pill_left,
        top: pill_top,
        right: (pill_left + pill_w).min(max_x),
        bottom: (pill_top + pill_h).min(max_y),
    };

    let best_badge_rect = if row.is_best {
        let bl = (price_pill_rect.right + gap).min((max_x - best_w).max(margin));
        Some(HudRect {
            left: bl,
            top: pill_top,
            right: (bl + best_w).min(max_x),
            bottom: (pill_top + pill_h).min(max_y),
        })
    } else {
        None
    };

    let row_highlight_rect = if row.is_best {
        let pad = 4.0 * s;
        let hl = (row.anchor_box.x as f32 - pad).clamp(margin, max_x);
        let ht = (row.anchor_box.y as f32 - pad).clamp(margin, max_y);
        let hr = ((row.anchor_box.x + row.anchor_box.width) as f32 + pad).clamp(hl + 1.0, max_x);
        let hb = ((row.anchor_box.y + row.anchor_box.height) as f32 + pad).clamp(ht + 1.0, max_y);
        Some(HudRect {
            left: hl,
            top: ht,
            right: hr,
            bottom: hb,
        })
    } else {
        None
    };

    ExpeditionRowLayout {
        row_highlight_rect,
        price_pill_rect,
        best_badge_rect,
    }
}
