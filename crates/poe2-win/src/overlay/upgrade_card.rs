//! The upgrade card: how an item compares with the equipped one, or what it is worth.

use super::canvas::{Canvas, Font, HudRect};
use poe2_core::models::{HudUpgradeCard, PixelBox, UpgradeVerdict};

/// Text and its colour.
type ColoredText = (String, &'static str);

/// Draw the card next to its anchor, a point on the desktop.
pub fn draw(c: &mut Canvas, card: &HudUpgradeCard, screen: PixelBox, s: f32) {
    let (verdict_label, accent_hex, header_tint_hex) = match card.verdict {
        UpgradeVerdict::Upgrade => ("UPGRADE", "#84d99a", "#101c14"),
        UpgradeVerdict::Sidegrade => ("SIDEGRADE", "#e8cf94", "#1b160e"),
        UpgradeVerdict::Downgrade => ("DOWNGRADE", "#d97c73", "#1d100f"),
        UpgradeVerdict::Equipped => ("EQUIPPED", "#8fd0e6", "#0e171c"),
        UpgradeVerdict::PriceCheck => ("PRICE GUIDE", "#f2d488", "#221b0d"),
    };
    let (stat_cells, note_lines) = contents(card);

    let flags_n = note_lines.len().min(4);
    let min_cells_w: f32 = match stat_cells.len() {
        0..=2 => 368.0,
        3 => 420.0,
        4 => 476.0,
        _ => 536.0,
    };
    let min_price_w: f32 = if card.price_headline.is_some() {
        476.0
    } else {
        368.0
    };
    let card_w = min_cells_w.max(min_price_w) * s;
    let header_h = 30.0 * s;
    let sub_h = 24.0 * s;
    let stat_h = 30.0 * s;
    let note_block_h = if flags_n > 0 {
        (10.0 + (flags_n as f32) * 19.0) * s
    } else {
        0.0
    };
    let card_h = header_h + sub_h + stat_h + note_block_h + 10.0 * s;

    let local_x = (card.anchor_x - screen.x) as f32;
    let local_y = (card.anchor_y - screen.y) as f32;
    let mut left = local_x + 28.0 * s;
    if left + card_w + 14.0 * s > c.width {
        left = (local_x - card_w - 28.0 * s).max(14.0 * s);
    }
    let top =
        (local_y - card_h * 0.5).clamp(14.0 * s, (c.height - card_h - 14.0 * s).max(14.0 * s));

    let rect = HudRect::ltrb(left, top, left + card_w, top + card_h);
    let inner_rect = HudRect::ltrb(
        rect.left + 3.0 * s,
        rect.top + 3.0 * s,
        rect.right - 3.0 * s,
        rect.bottom - 3.0 * s,
    );

    // Pure PoE2 obsidian-black backdrop + warm header plate
    c.color("#080706", 0.94);
    c.fill(rect);

    let hdr_plate = HudRect::ltrb(
        rect.left + 1.0 * s,
        rect.top + 1.0 * s,
        rect.right - 1.0 * s,
        rect.top + header_h,
    );
    c.color(header_tint_hex, 0.96);
    c.fill(hdr_plate);

    // Double antique-gold PoE2 tooltip frame + 4 corner gold pips
    c.color("#7a643e", 0.92);
    c.stroke(rect, 1.25 * s);
    c.color("#3a2f1d", 0.85);
    c.stroke(inner_rect, 0.9 * s);

    let pip = 3.0 * s;
    c.color("#c8aa6e", 0.92);
    for (px_c, py_c) in [
        (rect.left, rect.top),
        (rect.right - pip, rect.top),
        (rect.left, rect.bottom - pip),
        (rect.right - pip, rect.bottom - pip),
    ] {
        let pr = HudRect::ltrb(px_c, py_c, px_c + pip, py_c + pip);
        c.fill(pr);
    }

    // Header bottom gold hairline rule
    let hdr_rule = HudRect::ltrb(
        rect.left + 4.0 * s,
        rect.top + header_h,
        rect.right - 4.0 * s,
        rect.top + header_h + 1.0 * s,
    );
    c.color("#635030", 0.90);
    c.fill(hdr_rule);

    // Header text: ALL-CAPS Georgia serif verdict + slot
    let hdr = format!("{verdict_label}  ·  {}", card.slot.to_ascii_uppercase());
    let hdr_r = HudRect::ltrb(
        rect.left + 14.0 * s,
        rect.top + 2.0 * s,
        rect.right - 14.0 * s,
        rect.top + header_h,
    );
    c.color(accent_hex, 1.0);
    c.text_unclipped(&hdr, Font::CardTitle, hdr_r);

    // Item & Build subtitle row
    let sub_y = rect.top + header_h + 3.0 * s;
    let sub = format!("{}  —  {}", card.item_title, card.build_name);
    let sub_r = HudRect::ltrb(
        rect.left + 14.0 * s,
        sub_y,
        rect.right - 14.0 * s,
        sub_y + sub_h - 3.0 * s,
    );
    c.color("#a39987", 0.96);
    c.text_unclipped(&sub, Font::CardNote, sub_r);

    // Subtle PoE2 inset separator before stats
    let div1_y = rect.top + header_h + sub_h;
    let div1 = HudRect::ltrb(
        rect.left + 14.0 * s,
        div1_y,
        rect.right - 14.0 * s,
        div1_y + 1.0 * s,
    );
    c.color("#3d3221", 0.90);
    c.fill(div1);

    // Individually colored stat cells across full inner width
    let stat_y = div1_y + 2.0 * s;
    let cell_n = stat_cells.len().max(1) as f32;
    let inner_w = card_w - 24.0 * s;
    let cell_w = inner_w / cell_n;
    for (idx, (stxt, scol)) in stat_cells.iter().enumerate() {
        let cr = HudRect::ltrb(
            rect.left + 12.0 * s + (idx as f32) * cell_w,
            stat_y,
            rect.left + 12.0 * s + ((idx + 1) as f32) * cell_w,
            stat_y + stat_h - 2.0 * s,
        );
        c.color(scol, 1.0);
        c.text_unclipped(stxt, Font::CardStat, cr);
    }

    // Optional Tradeoff section separated by a thin inset rule
    if flags_n > 0 {
        let div2_y = div1_y + stat_h + 1.0 * s;
        let div2 = HudRect::ltrb(
            rect.left + 14.0 * s,
            div2_y,
            rect.right - 14.0 * s,
            div2_y + 1.0 * s,
        );
        c.color("#3d3221", 0.90);
        c.fill(div2);

        let mut cur_y = div2_y + 5.0 * s;
        for (ntxt, ncol) in note_lines.iter().take(4) {
            let fr = HudRect::ltrb(
                rect.left + 14.0 * s,
                cur_y,
                rect.right - 14.0 * s,
                cur_y + 18.0 * s,
            );
            c.color(ncol, 1.0);
            c.text_unclipped(ntxt, Font::CardNote, fr);
            cur_y += 19.0 * s;
        }
    }
}

fn price_headline_color(headline: &str) -> &'static str {
    if headline.starts_with("LIST:") {
        "#84d99a"
    } else if headline.starts_with("FLIP:") || headline.starts_with("5-MOD") {
        "#f2d488"
    } else if headline.starts_with("BUY") || headline.starts_with("EST:") {
        "#8fd0e6"
    } else {
        "#d9c39a"
    }
}

/// The row of figures and the lines below it. Life, energy shield and spirit only when they change.
fn contents(card: &HudUpgradeCard) -> (Vec<ColoredText>, Vec<ColoredText>) {
    let mut stat_cells: Vec<ColoredText> = Vec::new();
    let mut note_lines: Vec<ColoredText> = Vec::new();
    if card.verdict == UpgradeVerdict::PriceCheck {
        let headline = card
            .price_headline
            .clone()
            .unwrap_or_else(|| "NO PRICE RULE MATCH".to_string());
        let hcol = price_headline_color(&headline);
        stat_cells.push((headline, hcol));
        if let Some(ref pd) = card.price_detail
            && !pd.is_empty()
        {
            note_lines.push((pd.clone(), "#d6ccb8"));
        }
    } else if card.verdict == UpgradeVerdict::Equipped {
        stat_cells.push(("EQUIPPED IN BUILD".to_string(), "#8fd0e6"));
        if let Some(ref ph) = card.price_headline {
            note_lines.push((ph.clone(), price_headline_color(ph)));
        }
    } else {
        let sign_col = |v: f64, eps: f64| -> &'static str {
            if v >= eps {
                "#84d99a"
            } else if v <= -eps {
                "#d97c73"
            } else {
                "#a89f8f"
            }
        };
        stat_cells.push((
            format!("DPS {:+.1}%", card.dps_pct),
            sign_col(card.dps_pct, 0.2),
        ));
        stat_cells.push((
            format!("EHP {:+.1}%", card.ehp_pct),
            sign_col(card.ehp_pct, 0.2),
        ));
        if card.life_delta.abs() >= 1.0 {
            stat_cells.push((
                format!("Life {:+.0}", card.life_delta),
                sign_col(card.life_delta, 1.0),
            ));
        }
        if card.es_delta.abs() >= 1.0 {
            stat_cells.push((
                format!("ES {:+.0}", card.es_delta),
                sign_col(card.es_delta, 1.0),
            ));
        }
        if card.spirit_delta.abs() >= 1.0 {
            stat_cells.push((
                format!("Sp {:+.0}", card.spirit_delta),
                if card.spirit_delta > 0.0 {
                    "#7ac7ff"
                } else {
                    "#d97c73"
                },
            ));
        }
        if let Some(ref ph) = card.price_headline {
            note_lines.push((ph.clone(), price_headline_color(ph)));
        }
        if let Some(ref pd) = card.price_detail
            && !pd.is_empty()
        {
            note_lines.push((pd.clone(), "#c9bea9"));
        }
    }
    for rf in card.red_flags.iter().take(2) {
        note_lines.push((rf.clone(), "#cfa760"));
    }
    (stat_cells, note_lines)
}
