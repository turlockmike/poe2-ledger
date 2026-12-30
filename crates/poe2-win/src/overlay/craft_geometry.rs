//! Where the parts of the craft card go that depend on how many there are or how long they are.

use super::canvas::HudRect;

/// Compute a visually centered `(text_right_x, orb_left_x)` pair for the hero value + currency
/// icon inside the left action pedestal, clamping cleanly for both short (`5d`) and wide
/// (`+124.5d`) values.
pub fn compute_centered_hero_x(
    col_left: f32,
    col_w: f32,
    text_chars: usize,
    has_orb: bool,
    s: f32,
) -> (f32, Option<f32>) {
    let horb_sz = 24.0 * s;
    let orb_gap = 5.0 * s;
    let est_text_w = ((text_chars.clamp(1, 10) as f32) * 12.2 * s).min(col_w - 46.0 * s);
    if has_orb {
        let group_w = est_text_w + orb_gap + horb_sz;
        let group_left = col_left + ((col_w - group_w) * 0.5).max(8.0 * s);
        let max_text_right = col_left + col_w - 8.0 * s - horb_sz - orb_gap;
        let text_right = (group_left + est_text_w).clamp(col_left + 44.0 * s, max_text_right);
        (text_right, Some(text_right + orb_gap))
    } else {
        let text_right = (col_left + (col_w + est_text_w) * 0.5)
            .clamp(col_left + 44.0 * s, col_left + col_w - 8.0 * s);
        (text_right, None)
    }
}

/// Estimate wrapped line count (`1..=3`) and exact height budget `(act_h, use_small_font)`
/// for the HUD action title so 2–3 line uppercase titles like `"CHAYULA'S CATALYSING PERF EXALT"`
/// never clip top or bottom.
pub fn compute_hud_action_height(act_txt: &str, left_w: f32, s: f32) -> (f32, bool) {
    let trimmed = act_txt.trim();
    let char_count = trimmed.chars().count();
    let avail_unscaled = ((left_w / s.max(0.01)) - 16.0).max(120.0);
    // 15px uppercase bold serif fits ~18 chars in 208px; 11.8px bold serif fits ~19 chars/line.
    let max_large_chars = ((avail_unscaled / 11.4).floor() as usize).max(14);
    if char_count <= max_large_chars {
        return (22.0 * s, false);
    }
    let max_sm_chars_per_line = ((avail_unscaled / 10.6).floor() as usize).max(14);
    let mut lines = 1usize;
    let mut cur = 0usize;
    for word in trimmed.split_whitespace() {
        let wlen = word.chars().count();
        if cur == 0 {
            cur = wlen;
        } else if cur + 1 + wlen <= max_sm_chars_per_line {
            cur += 1 + wlen;
        } else {
            lines += 1;
            cur = wlen;
        }
    }
    let h = match lines {
        0 | 1 => 24.0 * s,
        2 => 36.0 * s,
        _ => 50.0 * s,
    };
    (h, true)
}

/// Resolved non-overlapping footer geometry for `#2` runner-up chip and `⚠ warning_short`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HudFooterLayout {
    pub footer_height: f32,
    pub chips_rect: Option<HudRect>,
    pub warn_rect: Option<HudRect>,
    pub stacked: bool,
}

/// Compute guaranteed non-overlapping footer geometry for wide (`528*s`) and narrow
/// single-column (`260*s`) cards. Wide cards place `#2` and `⚠` side-by-side with an explicit
/// horizontal gap (`chips.right <= warn.left`); narrow cards stack `⚠` cleanly onto its own
/// compact second row (`chips.bottom <= warn.top`).
pub fn compute_hud_footer_layout(
    rect_left: f32,
    card_w: f32,
    f_top: f32,
    has_runner: bool,
    has_warn: bool,
    s: f32,
) -> HudFooterLayout {
    if !has_runner && !has_warn {
        return HudFooterLayout {
            footer_height: 0.0,
            chips_rect: None,
            warn_rect: None,
            stacked: false,
        };
    }
    let pad = 10.0 * s;
    let inner_left = rect_left + pad;
    let inner_right = rect_left + card_w - pad;
    match (has_runner, has_warn) {
        (true, false) => {
            let h = 32.0 * s;
            HudFooterLayout {
                footer_height: h,
                chips_rect: Some(HudRect {
                    left: inner_left,
                    top: f_top + 4.0 * s,
                    right: inner_right,
                    bottom: f_top + h - 4.0 * s,
                }),
                warn_rect: None,
                stacked: false,
            }
        }
        (false, true) => {
            let h = 32.0 * s;
            HudFooterLayout {
                footer_height: h,
                chips_rect: None,
                warn_rect: Some(HudRect {
                    left: inner_left,
                    top: f_top + 3.0 * s,
                    right: inner_right,
                    bottom: f_top + h - 3.0 * s,
                }),
                stacked: false,
            }
        }
        (true, true) => {
            // Wide 2-column cards (>= 380*s) place #2 chip and warning side-by-side with a hard gap.
            // Narrow single-column cards (< 380*s) stack warning onto its own clean second row.
            let warn_w = 174.0 * s;
            let gap = 8.0 * s;
            let min_chip_w = 136.0 * s;
            if card_w >= 2.0 * pad + min_chip_w + gap + warn_w {
                let h = 32.0 * s;
                let warn_left = inner_right - warn_w;
                let chips_right = (warn_left - gap).max(inner_left);
                HudFooterLayout {
                    footer_height: h,
                    chips_rect: Some(HudRect {
                        left: inner_left,
                        top: f_top + 4.0 * s,
                        right: chips_right,
                        bottom: f_top + h - 4.0 * s,
                    }),
                    warn_rect: Some(HudRect {
                        left: warn_left,
                        top: f_top + 2.0 * s,
                        right: inner_right,
                        bottom: f_top + h - 2.0 * s,
                    }),
                    stacked: false,
                }
            } else {
                let row1_top = f_top + 4.0 * s;
                let row1_bot = f_top + 28.0 * s;
                let row2_top = f_top + 30.0 * s;
                let row2_bot = f_top + 50.0 * s;
                let h = 54.0 * s;
                HudFooterLayout {
                    footer_height: h,
                    chips_rect: Some(HudRect {
                        left: inner_left,
                        top: row1_top,
                        right: inner_right,
                        bottom: row1_bot,
                    }),
                    warn_rect: Some(HudRect {
                        left: inner_left,
                        top: row2_top,
                        right: inner_right,
                        bottom: row2_bot,
                    }),
                    stacked: true,
                }
            }
        }
        (false, false) => unreachable!(),
    }
}

/// Resolved side-by-side Omen + Primary socket pedestal geometry inside the left HUD column.
#[derive(Debug, Clone, PartialEq)]
pub struct HudPedestalLayout {
    pub omen_sockets: Vec<HudRect>,
    pub omen_icons: Vec<HudRect>,
    pub plus_rects: Vec<HudRect>,
    pub primary_socket: HudRect,
    pub primary_icon: HudRect,
    pub omen_badge_rect: Option<HudRect>,
    pub total_height: f32,
}

/// Compute the left-column hero pedestal geometry for 0, 1, 2, or 3 stacked Omens/Catalysts
/// paired with a primary currency/bone/essence icon, plus a badge of `badge_lines` lines:
/// - `0` Omens: single `64px` socket (`50px` icon) centered (plus optional `NO OMEN NEEDED` pill).
/// - `1` Omen: side-by-side dual pedestal — `54px` Omen socket (`42px` icon, `>= 34px`) + `+`
///   + `60px` primary socket (`48px` icon), plus optional `+ OMEN` pill underneath.
/// - `2` Omens: side-by-side triple pedestal — two `46px` Omen sockets (`36px` icons, `>= 30px`)
///   + two `+` connectors + `50px` primary socket (`38px` icon), strictly inside `left_w`.
/// - `3` Omens/Catalysts: compact 4-socket pedestal — three `40px` sockets (`32px` icons,
///   `>= 30px`) + three `10px` `+` connectors + `44px` primary socket (`34px` icon), total `194px`
///   centered cleanly inside `left_w = 224px` with zero overlap.
pub fn compute_hud_pedestal_layout_with_badge_lines(
    col_left: f32,
    col_w: f32,
    top_y: f32,
    omen_count: usize,
    badge_lines: usize,
    s: f32,
) -> HudPedestalLayout {
    let clamped_omens = omen_count.min(3);
    let mk_icon = |sock: HudRect, isz: f32| -> HudRect {
        let px = (sock.width() - isz) * 0.5;
        let py = (sock.height() - isz) * 0.5;
        HudRect {
            left: sock.left + px,
            top: sock.top + py,
            right: sock.left + px + isz,
            bottom: sock.top + py + isz,
        }
    };

    let mut omen_sockets = Vec::with_capacity(clamped_omens);
    let mut omen_icons = Vec::with_capacity(clamped_omens);
    let mut plus_rects = Vec::with_capacity(clamped_omens);

    let (primary_socket, primary_icon, row_h) = match clamped_omens {
        0 => {
            let sock_sz = 64.0 * s;
            let icon_sz = 50.0 * s;
            let sx = col_left + (col_w - sock_sz) * 0.5;
            let ps = HudRect {
                left: sx,
                top: top_y,
                right: sx + sock_sz,
                bottom: top_y + sock_sz,
            };
            (ps, mk_icon(ps, icon_sz), sock_sz)
        }
        1 => {
            let osock_sz = 54.0 * s;
            let oicon_sz = 42.0 * s;
            let plus_w = 18.0 * s;
            let psock_sz = 60.0 * s;
            let picon_sz = 48.0 * s;
            let total_w = osock_sz + plus_w + psock_sz;
            let start_x = col_left + ((col_w - total_w) * 0.5).max(8.0 * s);
            let oy = top_y + (psock_sz - osock_sz) * 0.5;
            let os = HudRect {
                left: start_x,
                top: oy,
                right: start_x + osock_sz,
                bottom: oy + osock_sz,
            };
            omen_sockets.push(os);
            omen_icons.push(mk_icon(os, oicon_sz));

            let px0 = os.right;
            plus_rects.push(HudRect {
                left: px0,
                top: top_y,
                right: px0 + plus_w,
                bottom: top_y + psock_sz,
            });

            let ps_x = px0 + plus_w;
            let ps = HudRect {
                left: ps_x,
                top: top_y,
                right: ps_x + psock_sz,
                bottom: top_y + psock_sz,
            };
            (ps, mk_icon(ps, picon_sz), psock_sz)
        }
        2 => {
            let osock_sz = 46.0 * s;
            let oicon_sz = 36.0 * s;
            let plus_w = 13.0 * s;
            let psock_sz = 50.0 * s;
            let picon_sz = 38.0 * s;
            let total_w = osock_sz * 2.0 + plus_w * 2.0 + psock_sz;
            let start_x = col_left + ((col_w - total_w) * 0.5).max(8.0 * s);
            let oy = top_y + (psock_sz - osock_sz) * 0.5;

            let mut x = start_x;
            for _ in 0..2 {
                let os = HudRect {
                    left: x,
                    top: oy,
                    right: x + osock_sz,
                    bottom: oy + osock_sz,
                };
                omen_sockets.push(os);
                omen_icons.push(mk_icon(os, oicon_sz));
                x += osock_sz;
                plus_rects.push(HudRect {
                    left: x,
                    top: top_y,
                    right: x + plus_w,
                    bottom: top_y + psock_sz,
                });
                x += plus_w;
            }
            let ps = HudRect {
                left: x,
                top: top_y,
                right: x + psock_sz,
                bottom: top_y + psock_sz,
            };
            (ps, mk_icon(ps, picon_sz), psock_sz)
        }
        _ => {
            let osock_sz = 40.0 * s;
            let oicon_sz = 32.0 * s;
            let plus_w = 10.0 * s;
            let psock_sz = 44.0 * s;
            let picon_sz = 34.0 * s;
            let total_w = osock_sz * 3.0 + plus_w * 3.0 + psock_sz;
            let start_x = col_left + ((col_w - total_w) * 0.5).max(8.0 * s);
            let oy = top_y + (psock_sz - osock_sz) * 0.5;

            let mut x = start_x;
            for _ in 0..3 {
                let os = HudRect {
                    left: x,
                    top: oy,
                    right: x + osock_sz,
                    bottom: oy + osock_sz,
                };
                omen_sockets.push(os);
                omen_icons.push(mk_icon(os, oicon_sz));
                x += osock_sz;
                plus_rects.push(HudRect {
                    left: x,
                    top: top_y,
                    right: x + plus_w,
                    bottom: top_y + psock_sz,
                });
                x += plus_w;
            }
            let ps = HudRect {
                left: x,
                top: top_y,
                right: x + psock_sz,
                bottom: top_y + psock_sz,
            };
            (ps, mk_icon(ps, picon_sz), psock_sz)
        }
    };

    let (omen_badge_rect, total_height) = if badge_lines > 0 {
        let badge_h = if badge_lines >= 2 { 29.0 * s } else { 17.0 * s };
        let badge_top = top_y + row_h + 4.0 * s;
        (
            Some(HudRect {
                left: col_left + 10.0 * s,
                top: badge_top,
                right: col_left + col_w - 10.0 * s,
                bottom: badge_top + badge_h,
            }),
            row_h + 4.0 * s + badge_h,
        )
    } else {
        (None, row_h)
    };

    HudPedestalLayout {
        omen_sockets,
        omen_icons,
        plus_rects,
        primary_socket,
        primary_icon,
        omen_badge_rect,
        total_height,
    }
}
