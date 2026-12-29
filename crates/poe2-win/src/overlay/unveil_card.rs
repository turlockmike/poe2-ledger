//! The Well of Souls card: which revealed mod to pick, or whether to reroll.

use super::canvas::{Canvas, Font, HudRect, IconSource};
use super::craft_text::{sanitize_hud_single_line, split_unveil_mod_two_lines};
use poe2_core::models::HudUnveilCard;

pub fn draw(c: &mut Canvas, unveil: &HudUnveilCard, s: f32, icons: &mut dyn IconSource) {
    let hdr_h = 40.0 * s;
    let has_banner = !unveil.verdict_banner.is_empty();
    let banner_h = if has_banner { 32.0 * s } else { 0.0 };
    let row_h = 46.0 * s;
    let reroll_row_h = 36.0 * s;
    let pad = 10.0 * s;
    let reroll_display = format_unveil_reroll_row(unveil);
    let show_reroll_row = reroll_display.is_some();

    let card_rect = compute_unveil_card_rect(unveil, c.width, c.height, s);
    let rect = card_rect;

    let modal_label = if unveil.modal_title.is_empty() {
        "WELL OF SOULS"
    } else {
        unveil.modal_title.as_str()
    };
    let is_reforging = modal_label.eq_ignore_ascii_case("REFORGING BENCH");
    let header_icon = if is_reforging {
        icons
            .find(forgemark_icon_for_slot(&unveil.slot_key))
            .or_else(|| icons.find("Incurable Hide"))
    } else {
        icons.find("Preserved Rib")
    };

    // Dark stone obsidian frame + gold/amber/emerald border
    c.color("#0c0b10", 0.97);
    c.fill(rect);
    let frame_col = if unveil.recommend_reroll {
        "#d99b38"
    } else {
        "#9e7f42"
    };
    c.color(frame_col, 0.94);
    c.stroke(rect, 1.5 * s);

    // Header bar with Preserved Rib / Forgemark icon + Modal Title + Item Name + F8 Rescan hint
    let mut hx = rect.left + 10.0 * s;
    if let Some(ref icon) = header_icon {
        let isz = 24.0 * s;
        let iy = rect.top + (hdr_h - isz) * 0.5;
        c.icon(icon, HudRect::ltrb(hx, iy, hx + isz, iy + isz));
        hx += isz + 8.0 * s;
    }
    let item_disp = if unveil.item_name.is_empty() {
        unveil.base_type.to_ascii_uppercase()
    } else {
        unveil.item_name.to_ascii_uppercase()
    };
    let title = format!("{modal_label} · {item_disp}");
    c.color("#f0d394", 1.0);
    c.text(
        &title,
        Font::CardTitle,
        HudRect::ltrb(hx, rect.top, rect.right - 92.0 * s, rect.top + hdr_h),
    );

    // Subtle F8 Rescan hint pill on top-right (centered horizontally & vertically)
    let hint_rect = HudRect::ltrb(
        rect.right - 88.0 * s,
        rect.top + 9.0 * s,
        rect.right - 10.0 * s,
        rect.top + hdr_h - 9.0 * s,
    );
    c.color("#18161d", 0.95);
    c.fill(hint_rect);
    c.color("#4a3e28", 0.85);
    c.stroke(hint_rect, 0.9 * s);
    c.color("#b8aa90", 0.95);
    c.text("F8 Rescan", Font::HudSubline, hint_rect);

    // Hairline gold rule
    c.color("#6b522c", 0.85);
    c.fill(HudRect::ltrb(
        rect.left + 10.0 * s,
        rect.top + hdr_h,
        rect.right - 10.0 * s,
        rect.top + hdr_h + 1.0 * s,
    ));

    let mut cur_y = rect.top + hdr_h + 7.0 * s;

    // Prominent concise PICK #N (emerald) or REROLL w/ ECHOES (amber) verdict banner
    if has_banner {
        let brect = HudRect::ltrb(rect.left + pad, cur_y, rect.right - pad, cur_y + banner_h);
        let (b_bg, b_border, b_txt) = if unveil.recommend_reroll {
            ("#281d0b", "#f0b94a", "#ffd97d")
        } else {
            ("#0d281e", "#34d399", "#6ef2ba")
        };
        c.color(b_bg, 0.97);
        c.fill(brect);
        c.color(b_border, 0.94);
        c.stroke(brect, 1.3 * s);
        let concise_banner = format_unveil_verdict_banner_concise(unveil, show_reroll_row);
        let b_fmt = if concise_banner.chars().count() <= 40 {
            Font::CardStat
        } else {
            Font::HudBadge
        };
        c.color(b_txt, 1.0);
        c.text(
            &concise_banner,
            b_fmt,
            HudRect::ltrb(
                brect.left + 8.0 * s,
                brect.top,
                brect.right - 8.0 * s,
                brect.bottom,
            ),
        );
        cur_y += banner_h + 7.0 * s;
    }

    // 3 Choice rows in exact top-to-bottom order (#1, #2, #3 matching in-game boxes!)
    for (row_i, choice) in unveil.choices.iter().take(3).enumerate() {
        let box_num = if choice.box_index > 0 {
            choice.box_index
        } else {
            row_i + 1
        };
        let rrect = HudRect::ltrb(rect.left + pad, cur_y, rect.right - pad, cur_y + row_h);
        if choice.is_best {
            let (bg, brd) = if unveil.recommend_reroll {
                ("#1f1a10", "#c8aa6e")
            } else {
                ("#10261d", "#34d399")
            };
            c.color(bg, 0.96);
            c.fill(rrect);
            c.color(brd, 0.94);
            c.stroke(rrect, 1.4 * s);
        } else {
            c.color("#121116", 0.92);
            c.fill(rrect);
            c.color("#3a3228", 0.78);
            c.stroke(rrect, 0.9 * s);
        }

        // Box number `#1` / `#2` / `#3` (vertically & horizontally centered cleanly)
        let mut lx = rrect.left + 8.0 * s;
        let idx_s = format!("#{box_num}");
        let idx_col = if choice.is_best { "#f0d394" } else { "#7d7466" };
        c.color(idx_col, 1.0);
        c.text(
            &idx_s,
            Font::CardStat,
            HudRect::ltrb(lx, rrect.top, lx + 26.0 * s, rrect.bottom),
        );
        lx += 26.0 * s;

        // Tier Pill (`T1`, `T2`, ..., `T9`, `D`, `F`) — centered H & V!
        if !choice.tier_label.is_empty() {
            let pill_w = 28.0 * s;
            let pill_h = 20.0 * s;
            let py = rrect.top + (row_h - pill_h) * 0.5;
            let pill_rect = HudRect::ltrb(lx, py, lx + pill_w, py + pill_h);
            let (p_bg, p_brd, p_fg) = match choice.tier_label.as_str() {
                "T1" => ("#153324", "#34d399", "#6ef2ba"),
                "T2" | "T3" => ("#132638", "#60a5fa", "#93c5fd"),
                "D" => ("#122e24", "#5ce8ab", "#7de2a3"),
                "F" => ("#301818", "#f87171", "#fca5a5"),
                _ => ("#1e1c22", "#574f44", "#a89f91"),
            };
            c.color(p_bg, 0.96);
            c.fill(pill_rect);
            c.color(p_brd, 0.90);
            c.stroke(pill_rect, 1.0 * s);
            c.color(p_fg, 1.0);
            c.text(&choice.tier_label, Font::HudBadge, pill_rect);
            lx += pill_w + 7.0 * s;
        }

        // Clean mod text (renders 2-line hybrids, joins/ellipsizes 3+ line mods cleanly
        // into line 2, and wraps long single-line mods without clipping mid-word)
        let mod_right = rrect.right - 134.0 * s;
        let mod_col = if choice.is_best { "#f7f3e8" } else { "#a9a091" };
        let (line1, line2) = format_unveil_mod_lines(&choice.mod_text, 34);
        if let Some(l2) = line2 {
            c.color(mod_col, 1.0);
            c.text(
                &line1,
                Font::CardNote,
                HudRect::ltrb(lx, rrect.top + 4.0 * s, mod_right, rrect.top + 23.0 * s),
            );
            c.text(
                l2,
                Font::CardNote,
                HudRect::ltrb(lx, rrect.top + 23.0 * s, mod_right, rrect.bottom - 3.0 * s),
            );
        } else {
            c.color(mod_col, 1.0);
            c.text(
                &line1,
                Font::CardNote,
                HudRect::ltrb(lx, rrect.top, mod_right, rrect.bottom),
            );
        }

        // Right value column: Primary value + delta (and MDP EV subtitle if crafting adds value!)
        let rhs_top = if choice.is_best {
            format!("★ {} ({})", choice.list_price, choice.delta_label)
        } else {
            format!("{} ({})", choice.list_price, choice.delta_label)
        };
        let rhs_col = if choice.is_best {
            if unveil.recommend_reroll {
                "#f0d394"
            } else {
                "#5ce8ab"
            }
        } else {
            "#8f8576"
        };
        let has_mdp_upside = choice.mdp_ev_div > choice.sell_div + 0.05;
        c.color(rhs_col, 1.0);
        c.text(
            &rhs_top,
            Font::CardMeta,
            HudRect::ltrb(
                rrect.right - 130.0 * s,
                if has_mdp_upside {
                    rrect.top + 5.0 * s
                } else {
                    rrect.top
                },
                rrect.right - 8.0 * s,
                if has_mdp_upside {
                    rrect.top + 23.0 * s
                } else {
                    rrect.bottom
                },
            ),
        );
        if has_mdp_upside {
            let mdp_s = format!("MDP {:.2}d", choice.mdp_ev_div);
            c.color("#6be4ff", 0.92);
            c.text(
                &mdp_s,
                Font::CardMeta,
                HudRect::ltrb(
                    rrect.right - 130.0 * s,
                    rrect.top + 23.0 * s,
                    rrect.right - 8.0 * s,
                    rrect.bottom - 3.0 * s,
                ),
            );
        }

        cur_y += row_h + 6.0 * s;
    }

    // Dedicated 4th row: `⟳ Echoes Reroll (3 new options)` comparison row
    // (rendered whenever !is_forgemark && reroll_ev_div > 0.0)
    if let Some(reroll_row) = reroll_display {
        cur_y += 2.0 * s;
        let rrect = HudRect::ltrb(
            rect.left + pad,
            cur_y,
            rect.right - pad,
            cur_y + reroll_row_h,
        );
        let (rr_bg, rr_brd, badge_bg, badge_brd, badge_fg, lbl_fg, rhs_fg) =
            if reroll_row.highlight_amber {
                (
                    "#261b0a", "#f0b94a", "#3d290d", "#f0b94a", "#ffd97d", "#ffe8a3", "#ffd97d",
                )
            } else {
                (
                    "#131319", "#4a4030", "#1c1a22", "#594e3c", "#a89878", "#9e9484", "#8f8576",
                )
            };
        c.color(rr_bg, 0.96);
        c.fill(rrect);
        c.color(rr_brd, 0.92);
        c.stroke(
            rrect,
            if reroll_row.highlight_amber {
                1.4 * s
            } else {
                1.0 * s
            },
        );

        // Left `⟳` badge pill
        let badge_w = 24.0 * s;
        let badge_h = 22.0 * s;
        let badge_rect = HudRect::ltrb(
            rrect.left + 8.0 * s,
            rrect.top + (reroll_row_h - badge_h) * 0.5,
            rrect.left + 8.0 * s + badge_w,
            rrect.top + (reroll_row_h + badge_h) * 0.5,
        );
        c.color(badge_bg, 0.98);
        c.fill(badge_rect);
        c.color(badge_brd, 0.92);
        c.stroke(badge_rect, 1.0 * s);
        c.color(badge_fg, 1.0);
        c.text("⟳", Font::HudBadge, badge_rect);

        // Left label: `Echoes Reroll (3 new options)`
        c.color(lbl_fg, 1.0);
        c.text(
            &reroll_row.left_label,
            Font::CardNote,
            HudRect::ltrb(
                badge_rect.right + 8.0 * s,
                rrect.top,
                rrect.right - 166.0 * s,
                rrect.bottom,
            ),
        );

        // Right value: `Avg <reroll_ev> (+Xd)` / `Avg <reroll_ev> (-Xd)`
        c.color(rhs_fg, 1.0);
        c.text(
            &reroll_row.right_value,
            Font::CardMeta,
            HudRect::ltrb(
                rrect.right - 164.0 * s,
                rrect.top,
                rrect.right - 8.0 * s,
                rrect.bottom,
            ),
        );
    }
}

/// Where the card goes, in overlay pixels. `hud_worker` uses it too, to tell clicks on the card
/// from clicks beside it.
pub fn compute_unveil_card_rect(
    unveil: &HudUnveilCard,
    screen_w: f32,
    screen_h: f32,
    s: f32,
) -> HudRect {
    let n = unveil.choices.len().clamp(1, 3);
    let card_w = 516.0 * s;
    let hdr_h = 40.0 * s;
    let has_banner = !unveil.verdict_banner.is_empty();
    let banner_h = if has_banner { 32.0 * s } else { 0.0 };
    let row_h = 46.0 * s;
    let reroll_extra = if should_show_unveil_reroll_row(unveil) {
        36.0 * s + 8.0 * s
    } else {
        0.0
    };
    let pad = 10.0 * s;
    let card_h = hdr_h
        + (if has_banner { banner_h + 8.0 * s } else { 0.0 })
        + (n as f32) * (row_h + 6.0 * s)
        + reroll_extra
        + pad * 1.4;

    let right_of_modal = unveil
        .modal_right_x
        .map(|rx| (rx as f32) + 18.0 * s)
        .unwrap_or_else(|| screen_w * 0.5 + 360.0 * s);
    let desired_top = if let Some(&first_choice_y) = unveil.choice_y_centers.first() {
        let rows_offset = hdr_h
            + (if has_banner {
                banner_h + 14.0 * s
            } else {
                7.0 * s
            });
        ((first_choice_y as f32) - rows_offset - row_h * 0.5).max(32.0 * s)
    } else {
        (screen_h * 0.36).max(48.0 * s)
    };
    let clamped_top = desired_top.min((screen_h - card_h - 16.0 * s).max(20.0 * s));
    let (left, top) = if right_of_modal + card_w + 16.0 * s <= screen_w {
        (right_of_modal.max(16.0 * s), clamped_top)
    } else {
        ((screen_w - card_w) * 0.5, 24.0 * s)
    };

    HudRect {
        left,
        top,
        right: left + card_w,
        bottom: top + card_h,
    }
}

/// Formatted 4th `⟳ Echoes Reroll` comparison row for the Direct2D Unveil HUD card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnveilRerollRowDisplay {
    pub left_label: String,
    pub right_value: String,
    pub highlight_amber: bool,
}

/// Pick the matching PoE2 1.0 Forgemark icon for Reforging Bench cards (`Auric Gold` on
/// Rings/Amulets, `Raw Bloodstone` on Jewels, `Incurable Hide` on Armour/Focus/Shields/Belts,
/// `Sanguine Iron` on Weapons/Quivers).
fn forgemark_icon_for_slot(slot_key: &str) -> &'static str {
    let low = slot_key.to_ascii_lowercase();
    if low == "ring" || low == "amulet" {
        "Auric Gold"
    } else if low.contains("jewel") {
        "Raw Bloodstone"
    } else if low.is_empty()
        || low.starts_with("helmet")
        || low.starts_with("body armour")
        || low.starts_with("gloves")
        || low.starts_with("boots")
        || low == "focus"
        || low == "belt"
        || low.contains("shield")
        || low == "buckler"
        || low == "targe"
    {
        "Incurable Hide"
    } else {
        "Sanguine Iron"
    }
}

/// Returns `true` iff the dedicated `⟳ Echoes Reroll` row should be shown on the Unveil HUD.
pub fn should_show_unveil_reroll_row(unveil: &HudUnveilCard) -> bool {
    unveil.reroll_ev_div.is_finite()
        && unveil.reroll_ev_div > 0.0
        && !unveil.modal_title.eq_ignore_ascii_case("REFORGING BENCH")
}

fn fmt_unveil_div_compact(val_d: f64) -> String {
    let abs = val_d.abs();
    if abs >= 10.0 {
        format!("{abs:.1}d")
    } else {
        format!("{abs:.2}d")
    }
}

/// Format the dedicated `⟳ Echoes Reroll (3 new options)` comparison row with `Avg <ev>` and
/// signed delta vs the best current unveil choice (`+Xd` when recommended, `-Xd` otherwise).
pub fn format_unveil_reroll_row(unveil: &HudUnveilCard) -> Option<UnveilRerollRowDisplay> {
    if !should_show_unveil_reroll_row(unveil) {
        return None;
    }
    let best_ev = unveil
        .choices
        .iter()
        .find(|c| c.is_best)
        .map(|c| c.ev_div)
        .unwrap_or_else(|| {
            unveil
                .choices
                .iter()
                .map(|c| c.ev_div)
                .fold(0.0_f64, f64::max)
        });
    let delta = unveil.reroll_ev_div - best_ev;
    let sign = if unveil.recommend_reroll || delta > 1e-4 {
        "+"
    } else {
        "-"
    };
    let avg_s = fmt_unveil_div_compact(unveil.reroll_ev_div);
    let delta_s = format!("{sign}{}", fmt_unveil_div_compact(delta));
    Some(UnveilRerollRowDisplay {
        left_label: "Echoes Reroll (3 new options)".to_string(),
        right_value: format!("Avg {avg_s} ({delta_s})"),
        highlight_amber: unveil.recommend_reroll,
    })
}

/// Keep the top Unveil verdict banner concise so it never clips horizontally, especially when
/// the dedicated `⟳ Echoes Reroll` row below already displays the exact reroll EV.
pub fn format_unveil_verdict_banner_concise(
    unveil: &HudUnveilCard,
    has_reroll_row: bool,
) -> String {
    let cleaned = sanitize_hud_single_line(&unveil.verdict_banner);
    if !has_reroll_row {
        return cleaned;
    }
    if let Some((lhs, _)) = cleaned.split_once(" — Beats Reroll") {
        return format!("{} · Beats Reroll", lhs.trim());
    }
    if let Some((lhs, rhs)) = cleaned.split_once(" — Best here ") {
        return format!("{} · Best {}", lhs.trim(), rhs.trim());
    }
    cleaned
}

/// Format unveiled mod text into at most 2 clean lines:
/// - 2+ explicit lines: line 1 stays intact, lines 2+ are joined with `" · "` and ellipsized
///   cleanly instead of silently dropping line 3+.
/// - Long single line (`> max_first_line` chars): wrapped at a clean word boundary into 2 lines.
pub fn format_unveil_mod_lines(mod_text: &str, max_first_line: usize) -> (String, Option<String>) {
    let explicit_lines: Vec<&str> = mod_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if explicit_lines.is_empty() {
        return (String::new(), None);
    }
    let ellipsize = |s: String, max_chars: usize| -> String {
        if s.chars().count() <= max_chars {
            s
        } else {
            let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
            while out.ends_with(' ') || out.ends_with('·') {
                out.pop();
            }
            out.push('…');
            out
        }
    };
    if explicit_lines.len() >= 2 {
        let l1 = explicit_lines[0].to_string();
        let rest = explicit_lines[1..].join(" · ");
        return (l1, Some(ellipsize(rest, 44)));
    }
    let single = explicit_lines[0];
    if single.chars().count() > max_first_line {
        let (l1, l2) = split_unveil_mod_two_lines(single, max_first_line);
        (l1, l2.map(|s| ellipsize(s, 44)))
    } else {
        (single.to_string(), None)
    }
}
