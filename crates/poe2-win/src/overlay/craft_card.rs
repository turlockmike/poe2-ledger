//! The craft card: what to do with the copied item, what it is worth and which mods are at stake.
//!
//! [`CraftCard::plan`] decides everything that affects the size of the card, then each section
//! draws itself into the space it was given.

use super::canvas::{Canvas, Font, HudRect, Icon, IconSource, RoundRect};
use super::craft_geometry::{
    HudPedestalLayout, compute_centered_hero_x, compute_hud_action_height,
    compute_hud_footer_layout, compute_hud_pedestal_layout_with_badge_lines,
};
use super::craft_text::{
    format_hud_fast_sale_caption, format_hud_market_badge, format_hud_omen_short_badge_for_card,
    format_hud_snipe_banner, format_hud_split_strip, parse_hud_hit_miss_parts,
    resolve_hud_craft_socket_border, resolve_hud_craft_subline, resolve_hud_no_omen_pill,
    sanitize_hud_single_line, should_show_hud_hit_miss, split_hud_omen_badge_lines,
};
use poe2_core::models::{HudCraftCard, HudCraftModRow, PixelBox};

/// Draw the card next to `anchor`, a point on the desktop.
pub fn draw(
    c: &mut Canvas,
    ch: &HudCraftCard,
    anchor: (i32, i32),
    screen: PixelBox,
    s: f32,
    icons: &mut dyn IconSource,
) {
    let card = CraftCard::plan(ch, anchor, screen, (c.width, c.height), s, icons);
    card.frame(c);
    card.header(c);
    card.snipe_banner(c);
    card.pick_banner(c);
    card.columns(c);
    card.pedestal(c);
    card.action(c);
    card.hero(c);
    card.details(c);
    card.mod_map(c);
    card.odds(c);
    card.footer(c);
}

/// The contents and measurements every section of the card shares. Heights end in `_h`.
struct CraftCard<'a> {
    ch: &'a HudCraftCard,
    s: f32,
    rect: HudRect,
    card_w: f32,
    left_w: f32,
    right_w: f32,

    is_locked: bool,
    is_magic: bool,
    show_odds: bool,
    /// Text, background, border and text colour.
    snipe_banner: Option<(String, &'static str, &'static str, &'static str)>,
    unveil_pick_banner: Option<String>,
    fast_sale_caption: Option<String>,

    prefixes: Vec<&'a HudCraftModRow>,
    suffixes: Vec<&'a HudCraftModRow>,
    has_mod_map: bool,

    /// One entry per omen, `None` when its picture is missing.
    omen_icons: Vec<Option<Icon>>,
    currency_icon: Option<Icon>,
    divine_icon: Option<Icon>,
    chaos_icon: Option<Icon>,
    runner_up_icon: Option<Icon>,

    pedestal: HudPedestalLayout,
    pedestal_badge_lines: Option<(String, Option<String>)>,
    pedestal_badge_is_no_omen: bool,
    act_txt: String,
    act_use_small_font: bool,
    subline_txt: Option<String>,
    subline_col: &'static str,

    hdr_h: f32,
    snipe_h: f32,
    pick_h: f32,
    act_h: f32,
    sub_h: f32,
    hero_h: f32,
    odds_h: f32,
    mod_row_h: f32,
    mod_gap: f32,
    div_h: f32,

    body_top: f32,
    body_bot: f32,
    /// Where the left column ends.
    col_div_x: f32,
    act_y: f32,
    hero_y: f32,
}

impl<'a> CraftCard<'a> {
    fn plan(
        ch: &'a HudCraftCard,
        anchor: (i32, i32),
        screen: PixelBox,
        (view_w, view_h): (f32, f32),
        s: f32,
        icons: &mut dyn IconSource,
    ) -> Self {
        let show_odds = should_show_hud_hit_miss(ch);
        let snipe_banner = format_hud_snipe_banner(ch);
        let fast_sale_caption = format_hud_fast_sale_caption(ch);
        let has_cliff = ch
            .cliff_tip
            .as_deref()
            .is_some_and(|l| !l.trim().is_empty());
        let is_locked = ch.lock_reason.is_some();
        let is_normal = ch.rarity.eq_ignore_ascii_case("normal") && ch.mod_rows.is_empty();
        let is_magic = ch.rarity.eq_ignore_ascii_case("magic");
        let prefixes: Vec<&HudCraftModRow> =
            ch.mod_rows.iter().filter(|r| r.is_prefix).take(3).collect();
        let suffixes: Vec<&HudCraftModRow> = ch
            .mod_rows
            .iter()
            .filter(|r| !r.is_prefix)
            .take(3)
            .collect();
        let has_mod_map = !prefixes.is_empty() || !suffixes.is_empty();

        // Up to three omens/catalysts are shown (e.g. Catalyst + Catalysing + Greater Exaltation)
        let omen_names: Vec<&str> = if !ch.omen_icon_names.is_empty() {
            ch.omen_icon_names
                .iter()
                .map(String::as_str)
                .take(3)
                .collect()
        } else if let Some(ref o) = ch.omen_icon_name {
            vec![o.as_str()]
        } else {
            Vec::new()
        };
        let omen_icons: Vec<Option<Icon>> = omen_names.iter().map(|n| icons.find(n)).collect();
        let omen_badge_txt = format_hud_omen_short_badge_for_card(ch, &omen_names);
        let no_omen_pill = resolve_hud_no_omen_pill(ch, &omen_names);
        let (pedestal_badge_lines, pedestal_badge_is_no_omen): (
            Option<(String, Option<String>)>,
            bool,
        ) = if let Some(ref badge) = omen_badge_txt {
            (Some(split_hud_omen_badge_lines(badge, 26)), false)
        } else if let Some(pill) = no_omen_pill {
            (Some((pill.to_string(), None)), true)
        } else {
            (None, false)
        };
        let pedestal_badge_line_count = match &pedestal_badge_lines {
            Some((_, Some(_))) => 2,
            Some((_, None)) => 1,
            None => 0,
        };
        let unveil_pick_banner = ch
            .unveil_pick_hint
            .as_deref()
            .map(sanitize_hud_single_line)
            .filter(|t| !t.is_empty());
        let currency_icon = ch.currency_icon_name.as_deref().and_then(|n| icons.find(n));
        let divine_icon = icons.find("Divine Orb");
        let chaos_icon = icons.find("Chaos Orb");
        let runner_up_icon = ch
            .runner_up_icon_name
            .as_deref()
            .and_then(|n| icons.find(n));

        let act_txt = if let Some(ref reason) = ch.lock_reason {
            format!("{reason} · LOCKED")
        } else if ch.is_stop {
            if ch.vendor_for_gold {
                "VENDOR FOR GOLD".to_string()
            } else {
                "SELL AS-IS".to_string()
            }
        } else {
            ch.move_name.to_ascii_uppercase()
        };

        // Optional concise subline under Action Name (Min-net skipped note, Echo YES/NO, 2x Forgemark target, or Normal/Magic base cue)
        let (subline_txt, subline_col) =
            resolve_hud_craft_subline(ch, is_normal, is_magic, has_mod_map);

        let left_w = if has_mod_map { 224.0 * s } else { 260.0 * s };
        let right_w = if has_mod_map { 304.0 * s } else { 0.0 };
        let card_w = left_w + right_w;
        let hdr_h = 34.0 * s;
        let snipe_h = if snipe_banner.is_some() {
            26.0 * s
        } else {
            0.0
        };
        let pick_h = if unveil_pick_banner.is_some() {
            if has_mod_map { 26.0 * s } else { 36.0 * s }
        } else {
            0.0
        };
        let mod_row_h = 26.0 * s;
        let mod_gap = 4.0 * s;
        let div_h = 18.0 * s;
        let n_p = prefixes.len().max(1);
        let n_s = suffixes.len().max(1);
        let right_content_h = if has_mod_map {
            10.0 * s
                + (n_p as f32) * mod_row_h
                + ((n_p.saturating_sub(1)) as f32) * mod_gap
                + div_h
                + (n_s as f32) * mod_row_h
                + ((n_s.saturating_sub(1)) as f32) * mod_gap
                + 10.0 * s
        } else {
            0.0
        };

        let pedestal_h = compute_hud_pedestal_layout_with_badge_lines(
            0.0,
            left_w,
            0.0,
            omen_names.len(),
            pedestal_badge_line_count,
            s,
        )
        .total_height;
        let (act_h, act_use_small_font) = compute_hud_action_height(&act_txt, left_w, s);
        let sub_h = if subline_txt.is_some() { 16.0 * s } else { 0.0 };
        let hero_h = 30.0 * s;
        let strip_extra = if ch.is_stop {
            if fast_sale_caption.is_some() {
                18.0 * s
            } else {
                0.0
            }
        } else {
            34.0 * s
        };
        let cliff_extra = if has_cliff { 20.0 * s } else { 0.0 };
        let left_min_h = 8.0 * s
            + pedestal_h
            + 5.0 * s
            + act_h
            + sub_h
            + 3.0 * s
            + hero_h
            + strip_extra
            + cliff_extra
            + 10.0 * s;
        let body_h = right_content_h.max(left_min_h);
        let odds_h = if show_odds { 24.0 * s } else { 0.0 };
        let footer_preview = compute_hud_footer_layout(
            0.0,
            card_w,
            0.0,
            ch.runner_up_name.is_some(),
            ch.warning_short.is_some(),
            s,
        );
        let footer_h = footer_preview.footer_height;
        let card_h = hdr_h + snipe_h + pick_h + body_h + odds_h + footer_h;

        // Keep exact existing overlay anchor/position logic
        let local_x = (anchor.0 - screen.x) as f32;
        let local_y = (anchor.1 - screen.y) as f32;
        let mut left = local_x + 28.0 * s;
        if left + card_w + 14.0 * s > view_w {
            left = (local_x - card_w - 28.0 * s).max(14.0 * s);
        }
        let top =
            (local_y - card_h * 0.5).clamp(14.0 * s, (view_h - card_h - 14.0 * s).max(14.0 * s));

        let rect = HudRect::ltrb(left, top, left + card_w, top + card_h);

        // Positions inside the card, from top to bottom.
        let body_top = rect.top + hdr_h + 1.0 * s + snipe_h + pick_h;
        let ped_top = body_top + 8.0 * s;
        let pedestal = compute_hud_pedestal_layout_with_badge_lines(
            rect.left,
            left_w,
            ped_top,
            omen_names.len(),
            pedestal_badge_line_count,
            s,
        );
        let act_y = ped_top + pedestal.total_height + 5.0 * s;
        let hero_y = act_y + act_h + sub_h + 3.0 * s;

        Self {
            ch,
            s,
            rect,
            card_w,
            left_w,
            right_w,
            is_locked,
            is_magic,
            show_odds,
            snipe_banner,
            unveil_pick_banner,
            fast_sale_caption,
            prefixes,
            suffixes,
            has_mod_map,
            omen_icons,
            currency_icon,
            divine_icon,
            chaos_icon,
            runner_up_icon,
            pedestal,
            pedestal_badge_lines,
            pedestal_badge_is_no_omen,
            act_txt,
            act_use_small_font,
            subline_txt,
            subline_col,
            hdr_h,
            snipe_h,
            pick_h,
            act_h,
            sub_h,
            hero_h,
            odds_h,
            mod_row_h,
            mod_gap,
            div_h,
            body_top,
            body_bot: body_top + body_h,
            col_div_x: rect.left + left_w,
            act_y,
            hero_y,
        }
    }

    /// Background, header plate, borders and corner pips. Red when locked, gold for a jackpot.
    fn frame(&self, c: &mut Canvas) {
        let &Self {
            ch,
            s,
            rect,
            is_locked,
            hdr_h,
            ..
        } = self;
        // Subtle molten-gold outer glow halo for high-value Jackpot items
        if ch.is_jackpot && !is_locked {
            let halo = HudRect::ltrb(
                rect.left - 2.5 * s,
                rect.top - 2.5 * s,
                rect.right + 2.5 * s,
                rect.bottom + 2.5 * s,
            );
            c.color("#ffd466", 0.34);
            c.stroke(halo, 3.0 * s);
        }

        // Obsidian body + crimson (Locked) / molten-gold (Jackpot) / antique-gold frame
        c.color("#0a090d", 0.97);
        c.fill(rect);

        // Header bar plate
        let hdr_bg = if is_locked {
            "#261012"
        } else if ch.is_jackpot {
            "#241a0b"
        } else {
            "#14110f"
        };
        c.color(hdr_bg, 0.98);
        c.fill(HudRect::ltrb(
            rect.left + 1.0 * s,
            rect.top + 1.0 * s,
            rect.right - 1.0 * s,
            rect.top + hdr_h,
        ));

        // Outer & inner borders
        let (outer_bdr, inner_bdr, pip_col, hdr_rule_col) = if is_locked {
            ("#d94b4b", "#662024", "#ff7b7b", "#8a2b2b")
        } else if ch.is_jackpot {
            ("#ffd466", "#c99a32", "#ffe48a", "#d9ae4a")
        } else {
            ("#b39150", "#3a2f1d", "#e8c55a", "#6b522c")
        };
        c.color(
            outer_bdr,
            if ch.is_jackpot || is_locked {
                1.0
            } else {
                0.92
            },
        );
        c.stroke(
            rect,
            if ch.is_jackpot || is_locked {
                2.0 * s
            } else {
                1.4 * s
            },
        );
        c.color(
            inner_bdr,
            if ch.is_jackpot || is_locked {
                0.85
            } else {
                0.80
            },
        );
        c.stroke(
            HudRect::ltrb(
                rect.left + 3.0 * s,
                rect.top + 3.0 * s,
                rect.right - 3.0 * s,
                rect.bottom - 3.0 * s,
            ),
            0.85 * s,
        );

        let pip = if ch.is_jackpot { 4.5 * s } else { 3.5 * s };
        c.color(pip_col, 0.98);
        for (px_c, py_c) in [
            (rect.left, rect.top),
            (rect.right - pip, rect.top),
            (rect.left, rect.bottom - pip),
            (rect.right - pip, rect.bottom - pip),
        ] {
            c.fill(HudRect::ltrb(px_c, py_c, px_c + pip, py_c + pip));
        }

        // Header hairline
        c.color(
            hdr_rule_col,
            if ch.is_jackpot || is_locked {
                0.92
            } else {
                0.85
            },
        );
        c.fill(HudRect::ltrb(
            rect.left + 4.0 * s,
            rect.top + hdr_h,
            rect.right - 4.0 * s,
            rect.top + hdr_h + 1.0 * s,
        ));
    }

    /// Item name on the left, how fresh its price is on the right.
    fn header(&self, c: &mut Canvas) {
        let &Self {
            ch,
            s,
            rect,
            is_locked,
            hdr_h,
            ..
        } = self;
        // Compact Market Confidence Badge (`5 live` / `7h old` / `Est. only`) + golden `★` title prefix
        let (conf_lbl, conf_col) = format_hud_market_badge(ch);
        let conf_reserve = 92.0 * s;
        let raw_title = if ch.item_name.is_empty() {
            ch.base_type.to_ascii_uppercase()
        } else {
            ch.item_name.to_ascii_uppercase()
        };
        let title_txt = if ch.is_jackpot && !is_locked {
            format!("★ {raw_title}")
        } else {
            raw_title
        };
        c.color(
            if is_locked {
                "#ffb4b4"
            } else if ch.is_jackpot {
                "#ffe8a3"
            } else {
                "#f2d596"
            },
            1.0,
        );
        c.text(
            &title_txt,
            Font::CardTitle,
            HudRect::ltrb(
                rect.left + 12.0 * s,
                rect.top + 1.0 * s,
                (rect.right - conf_reserve - 4.0 * s).max(rect.left + 90.0 * s),
                rect.top + hdr_h,
            ),
        );

        c.color(conf_col, 0.98);
        c.text(
            &conf_lbl,
            Font::CardMeta,
            HudRect::ltrb(
                rect.right - conf_reserve,
                rect.top + 1.0 * s,
                rect.right - 22.0 * s,
                rect.top + hdr_h,
            ),
        );
        let dot_sz = 7.0 * s;
        c.fill_round(RoundRect::new(
            HudRect::ltrb(
                rect.right - 16.0 * s,
                rect.top + (hdr_h - dot_sz) * 0.5,
                rect.right - 16.0 * s + dot_sz,
                rect.top + (hdr_h + dot_sz) * 0.5,
            ),
            dot_sz * 0.5,
        ));
    }

    /// `BUY` or `PASS` with the asking price, when the item is a listing in a hideout.
    fn snipe_banner(&self, c: &mut Canvas) {
        let &Self {
            s,
            rect,
            hdr_h,
            snipe_h,
            ..
        } = self;
        // Promoted Top Hideout Snipe Banner (`BUY · asks 5d, worth 24d` / `PASS · asks 25d, worth 14d`)
        if let Some((ref sb_txt, bg_hex, bdr_hex, txt_hex)) = self.snipe_banner {
            let sb_top = rect.top + hdr_h + 1.0 * s;
            let sb_rect = HudRect::ltrb(
                rect.left + 4.0 * s,
                sb_top,
                rect.right - 4.0 * s,
                sb_top + snipe_h - 1.0 * s,
            );
            c.color(bg_hex, 0.98);
            c.fill(sb_rect);
            c.color(bdr_hex, 0.90);
            c.fill(HudRect::ltrb(
                sb_rect.left,
                sb_rect.bottom,
                sb_rect.right,
                sb_rect.bottom + 1.0 * s,
            ));
            c.color(txt_hex, 1.0);
            c.text(
                sb_txt,
                Font::HudBadge,
                HudRect::ltrb(
                    sb_rect.left + 8.0 * s,
                    sb_rect.top,
                    sb_rect.right - 8.0 * s,
                    sb_rect.bottom,
                ),
            );
        }
    }

    /// Which mod to pick when a hidden mod is about to be revealed.
    fn pick_banner(&self, c: &mut Canvas) {
        let &Self {
            s,
            rect,
            has_mod_map,
            hdr_h,
            snipe_h,
            pick_h,
            ..
        } = self;
        // Promoted Unveil / Reveal Target Pick Banner (`PICK: Flat ES (~31d) > %ES (~22d) · Reroll if miss`)
        if let Some(ref pick_txt) = self.unveil_pick_banner {
            let pk_top = rect.top + hdr_h + 1.0 * s + snipe_h;
            let pk_rect = HudRect::ltrb(
                rect.left + 4.0 * s,
                pk_top,
                rect.right - 4.0 * s,
                pk_top + pick_h - 1.0 * s,
            );
            c.color("#0a291d", 0.98);
            c.fill(pk_rect);
            // Left gold accent pip + emerald bottom hairline
            c.color("#f0c76e", 0.96);
            c.fill(HudRect::ltrb(
                pk_rect.left,
                pk_rect.top,
                pk_rect.left + 3.0 * s,
                pk_rect.bottom,
            ));
            c.color("#34d399", 0.92);
            c.fill(HudRect::ltrb(
                pk_rect.left,
                pk_rect.bottom,
                pk_rect.right,
                pk_rect.bottom + 1.0 * s,
            ));
            c.color("#c6ffdf", 1.0);
            let pk_fmt = if has_mod_map {
                Font::HudBadge
            } else {
                Font::HudActionSm
            };
            c.text(
                pick_txt,
                pk_fmt,
                HudRect::ltrb(
                    pk_rect.left + 8.0 * s,
                    pk_rect.top,
                    pk_rect.right - 8.0 * s,
                    pk_rect.bottom,
                ),
            );
        }
    }

    /// Backgrounds of the two columns: what to do on the left, the mods on the right.
    fn columns(&self, c: &mut Canvas) {
        let &Self {
            s,
            rect,
            has_mod_map,
            body_top,
            body_bot,
            col_div_x,
            ..
        } = self;
        // Subtle darker recess for Left Action Column
        c.color("#0f0d12", 0.96);
        c.fill(HudRect::ltrb(
            rect.left + 4.0 * s,
            body_top,
            col_div_x,
            body_bot,
        ));
        if has_mod_map {
            c.color("#4a3b24", 0.85);
            c.fill(HudRect::ltrb(
                col_div_x,
                body_top + 6.0 * s,
                col_div_x + 1.0 * s,
                body_bot - 6.0 * s,
            ));
        }
    }

    /// Omen icons, a plus sign and the currency, with the omen named underneath.
    fn pedestal(&self, c: &mut Canvas) {
        let &Self {
            ch,
            s,
            pedestal_badge_is_no_omen,
            ..
        } = self;
        let pedestal = &self.pedestal;
        let sock_bdr = resolve_hud_craft_socket_border(ch);

        // Draw enlarged Omen/Catalyst socket(s) with vivid amethyst-gold frame
        let omen_rad = if pedestal.omen_sockets.len() >= 3 {
            5.0 * s
        } else if pedestal.omen_sockets.len() == 2 {
            6.0 * s
        } else {
            7.0 * s
        };
        for (i, &orect) in pedestal.omen_sockets.iter().enumerate() {
            c.color("#1b1026", 0.98);
            c.fill_round(RoundRect::new(orect, omen_rad));
            c.color("#d49bff", 0.98);
            c.stroke_round(RoundRect::new(orect, omen_rad), 1.75 * s);
            if let Some(Some(icon)) = self.omen_icons.get(i) {
                c.icon(icon, pedestal.omen_icons[i]);
            }
        }

        // Draw antique-gold `+` connector(s) between Omen and Primary sockets
        let plus_fmt = if pedestal.omen_sockets.len() >= 2 {
            Font::HudBadge
        } else {
            Font::HudAction
        };
        c.color("#f0c76e", 0.98);
        for &pr in &pedestal.plus_rects {
            c.text("+", plus_fmt, pr);
        }

        // Draw primary Currency / Bone / Essence socket
        let sock_rect = pedestal.primary_socket;
        c.color("#17130f", 0.98);
        c.fill_round(RoundRect::new(sock_rect, 7.0 * s));
        c.color(sock_bdr, 0.92);
        c.stroke_round(RoundRect::new(sock_rect, 7.0 * s), 1.6 * s);
        if let Some(ref icon) = self.currency_icon {
            c.icon(icon, pedestal.primary_icon);
        }

        // Crisp Omen short-name badge pill (1 or 2 lines for stacked/catalysing omens)
        // or subtle `NO OMEN NEEDED` callout directly below the pedestal
        if let (Some(br), Some((b_line1, b_line2))) =
            (pedestal.omen_badge_rect, self.pedestal_badge_lines.as_ref())
        {
            let brr = RoundRect::new(br, 4.0 * s);
            let (b_bg, b_brd, b_fg) = if pedestal_badge_is_no_omen {
                ("#111f1b", "#4a7d6c", "#9de6c4")
            } else {
                ("#1d122b", "#b478f0", "#ecd1ff")
            };
            c.color(b_bg, 0.98);
            c.fill_round(brr);
            c.color(b_brd, 0.92);
            c.stroke_round(brr, 1.1 * s);
            c.color(b_fg, 1.0);
            if let Some(l2) = b_line2 {
                let mid_y = (br.top + br.bottom) * 0.5;
                c.text(
                    b_line1,
                    Font::HudSubline,
                    HudRect::ltrb(
                        br.left + 4.0 * s,
                        br.top + 1.0 * s,
                        br.right - 4.0 * s,
                        mid_y + 1.0 * s,
                    ),
                );
                c.text(
                    l2,
                    Font::HudSubline,
                    HudRect::ltrb(
                        br.left + 4.0 * s,
                        mid_y - 1.0 * s,
                        br.right - 4.0 * s,
                        br.bottom - 1.0 * s,
                    ),
                );
            } else {
                c.text(
                    b_line1,
                    Font::HudSubline,
                    HudRect::ltrb(br.left + 4.0 * s, br.top, br.right - 4.0 * s, br.bottom),
                );
            }
        }
    }

    /// What to do, and one line of detail.
    fn action(&self, c: &mut Canvas) {
        let &Self {
            ch,
            s,
            rect,
            is_locked,
            col_div_x,
            act_y,
            act_h,
            act_use_small_font,
            subline_col,
            sub_h,
            ..
        } = self;
        // Action Name (auto-steps down to 11.8px wrapped font with 2–3 line height budget; never clips top/bottom)
        c.color(
            if is_locked {
                "#ff8f8f"
            } else if ch.is_stop && ch.vendor_for_gold {
                "#f0b94a"
            } else {
                "#f5deb0"
            },
            1.0,
        );
        let act_fmt = if act_use_small_font {
            Font::HudActionSm
        } else {
            Font::HudAction
        };
        c.text(
            &self.act_txt,
            act_fmt,
            HudRect::ltrb(
                rect.left + 8.0 * s,
                act_y,
                col_div_x - 8.0 * s,
                act_y + act_h,
            ),
        );

        // Optional subline (Echo YES/NO, 2x Forgemark target, multi-omen stack, or Normal base cue)
        if let Some(ref sub_str) = self.subline_txt {
            let sub_y = act_y + act_h + 1.0 * s;
            c.color(subline_col, 0.98);
            c.text(
                sub_str,
                Font::HudSubline,
                HudRect::ltrb(
                    rect.left + 8.0 * s,
                    sub_y,
                    col_div_x - 8.0 * s,
                    sub_y + sub_h,
                ),
            );
        }
    }

    /// The big number: profit of the craft, or the price to ask.
    fn hero(&self, c: &mut Canvas) {
        let &Self {
            ch,
            s,
            rect,
            is_locked,
            left_w,
            hero_y,
            hero_h,
            ..
        } = self;
        // Giant Hero Value (+15.7d [Divine Orb] or 28d [Divine Orb]) — cleanly centered
        let hero_col = if is_locked {
            "#f2d596"
        } else if ch.is_stop {
            if ch.vendor_for_gold {
                "#f0b94a"
            } else {
                "#f2d596"
            }
        } else if ch.net_positive {
            "#5ce8ab"
        } else {
            "#ff7b7b"
        };
        let hero_val = if ch.is_stop {
            ch.list_price.clone()
        } else {
            ch.net_str.clone()
        };
        let hero_orb = if (ch.is_stop && ch.list_is_div) || (!ch.is_stop && ch.net_is_div) {
            self.divine_icon.as_ref()
        } else {
            self.chaos_icon.as_ref()
        };
        let horb_sz = 24.0 * s;
        let (hero_text_right, orb_left_opt) = compute_centered_hero_x(
            rect.left,
            left_w,
            hero_val.chars().count(),
            hero_orb.is_some(),
            s,
        );
        c.color(hero_col, 1.0);
        c.text(
            &hero_val,
            Font::HudHero,
            HudRect::ltrb(
                rect.left + 8.0 * s,
                hero_y,
                hero_text_right,
                hero_y + hero_h,
            ),
        );
        if let (Some(orb), Some(ox)) = (hero_orb, orb_left_opt) {
            let oy = hero_y + (hero_h - horb_sz) * 0.5;
            c.icon(orb, HudRect::ltrb(ox, oy, ox + horb_sz, oy + horb_sz));
        }
    }

    /// Under the big number: average result and price now, a quick sale price, an armour hint.
    fn details(&self, c: &mut Canvas) {
        let &Self {
            ch,
            s,
            rect,
            left_w,
            col_div_x,
            hero_y,
            hero_h,
            ..
        } = self;
        let mut next_extra_y = hero_y + hero_h;
        if ch.is_stop {
            // Never repeat the exact sell price in a second pill; only show fast-sale hint if distinct.
            if let Some(ref fast_txt) = self.fast_sale_caption {
                let fy = next_extra_y + 2.0 * s;
                c.color("#a39987", 0.96);
                c.text(
                    fast_txt,
                    Font::HudSubline,
                    HudRect::ltrb(rect.left + 8.0 * s, fy, col_div_x - 8.0 * s, fy + 16.0 * s),
                );
                next_extra_y = fy + 16.0 * s;
            }
        } else {
            // Single clean split stat strip: `EV 24.7d (-18c) | Sell 9.0d`
            let strip_y = next_extra_y + 8.0 * s;
            let strip_h = 26.0 * s;
            let strip_x = rect.left + 10.0 * s;
            let strip_w = left_w - 20.0 * s;
            let strip_rect = HudRect::ltrb(strip_x, strip_y, strip_x + strip_w, strip_y + strip_h);
            let strip_rr = RoundRect::new(strip_rect, 4.5 * s);
            c.color("#15131a", 0.96);
            c.fill_round(strip_rr);
            c.color("#4a3c27", 0.82);
            c.stroke_round(strip_rr, 1.0 * s);

            let split_x = strip_x + strip_w * 0.60;
            c.color("#3f3526", 0.90);
            c.fill(HudRect::ltrb(
                split_x,
                strip_y + 4.0 * s,
                split_x + 1.0 * s,
                strip_y + strip_h - 4.0 * s,
            ));

            let (ev_txt, sell_txt) = format_hud_split_strip(ch);
            c.color("#ede4d3", 0.98);
            c.text(
                &ev_txt,
                Font::HudSubline,
                HudRect::ltrb(
                    strip_x + 4.0 * s,
                    strip_y,
                    split_x - 3.0 * s,
                    strip_y + strip_h,
                ),
            );
            c.color("#f2d596", 0.98);
            c.text(
                &sell_txt,
                Font::HudSubline,
                HudRect::ltrb(
                    split_x + 3.0 * s,
                    strip_y,
                    strip_x + strip_w - 4.0 * s,
                    strip_y + strip_h,
                ),
            );
            next_extra_y = strip_y + strip_h;
        }

        // Clean 1-line cyan ES cliff caption (no extra rounded pill box)
        if let Some(ref tip) = ch.cliff_tip
            && !tip.trim().is_empty()
        {
            let cy = next_extra_y + 4.0 * s;
            c.color("#6ce8ff", 0.98);
            c.text(
                format!("▲ {}", tip.trim()),
                Font::HudSubline,
                HudRect::ltrb(rect.left + 8.0 * s, cy, col_div_x - 8.0 * s, cy + 16.0 * s),
            );
        }
    }

    /// The item's prefixes and suffixes, with the ones this craft can change marked.
    fn mod_map(&self, c: &mut Canvas) {
        let &Self {
            s,
            is_magic,
            has_mod_map,
            right_w,
            mod_row_h,
            mod_gap,
            div_h,
            body_top,
            col_div_x,
            ..
        } = self;
        // RIGHT COLUMN: Live P1-P3 / S1-S3 Visual Mod Target Map (de-boxed passive rows!)
        if !has_mod_map {
            return;
        }
        let rx = col_div_x + 14.0 * s;
        let rw = right_w - 22.0 * s;
        let mut ry = body_top + 10.0 * s;

        for p in &self.prefixes {
            self.mod_row(c, rx, rw, ry, p);
            ry += mod_row_h + mod_gap;
        }

        // Gold centered PREFIXES / SUFFIXES hairline divider
        let div_mid = ry - mod_gap * 0.5 + div_h * 0.5;
        c.color("#5e4b2b", 0.85);
        c.fill(HudRect::ltrb(
            rx + 4.0 * s,
            div_mid,
            rx + rw * 0.27,
            div_mid + 1.0 * s,
        ));
        c.fill(HudRect::ltrb(
            rx + rw * 0.73,
            div_mid,
            rx + rw - 4.0 * s,
            div_mid + 1.0 * s,
        ));
        let div_txt = if is_magic {
            "MAGIC · 1P / 1S"
        } else {
            "PREFIXES / SUFFIXES"
        };
        c.color("#9c8760", 0.92);
        c.text(
            div_txt,
            Font::HudSubline,
            HudRect::ltrb(
                rx + rw * 0.24,
                div_mid - 9.0 * s,
                rx + rw * 0.76,
                div_mid + 9.0 * s,
            ),
        );
        ry = ry - mod_gap + div_h;

        for sf in &self.suffixes {
            self.mod_row(c, rx, rw, ry, sf);
            ry += mod_row_h + mod_gap;
        }
    }

    fn mod_row(&self, c: &mut Canvas, rx: f32, rw: f32, y: f32, row: &HudCraftModRow) {
        let &Self {
            s,
            mod_row_h,
            col_div_x,
            ..
        } = self;
        let rr = HudRect::ltrb(rx, y, rx + rw, y + mod_row_h);
        let is_active = row.is_target || row.is_random_candidate;
        let (bg_col, bg_a, bdr_col, bdr_w, txt_col) = if row.is_target && row.is_unveil {
            ("#0c2b1e", 0.98, "#45e69e", 1.75 * s, "#b8ffd9")
        } else if row.is_target && row.is_fill {
            ("#0e2e36", 0.96, "#38d9c0", 1.75 * s, "#aef7ec")
        } else if row.is_target {
            ("#3a1218", 0.98, "#ff4f5e", 1.75 * s, "#ffd0d4")
        } else if row.is_random_candidate {
            ("#261614", 0.95, "#c46b4b", 1.25 * s, "#f2c6b8")
        } else if row.empty {
            ("#0d0c11", 0.45, "#29231d", 0.0, "#6c6458")
        } else if row.crafted {
            ("#101b29", 0.58, "#3b6ea5", 0.0, "#9ecaff")
        } else if row.desecrated {
            ("#0e1f18", 0.58, "#2f7a58", 0.0, "#8be3b5")
        } else if row.fractured {
            ("#1c170e", 0.58, "#a6853c", 0.0, "#e8cb82")
        } else {
            ("#151319", 0.52, "#342c22", 0.0, "#d8d1c5")
        };

        // Pointer arrow strictly on TARGET / RANDOM candidate rows
        if is_active {
            c.color(bdr_col, 1.0);
            c.text(
                if row.is_target { "▶" } else { "•" },
                Font::HudBadge,
                HudRect::ltrb(col_div_x + 2.0 * s, y, rx, y + mod_row_h),
            );
        }

        let row_rr = RoundRect::new(rr, 4.0 * s);
        c.color(bg_col, bg_a);
        c.fill_round(row_rr);
        // De-box passive mods: draw border strokes strictly for active targets/candidates
        if is_active {
            c.color(bdr_col, 0.95);
            c.stroke_round(row_rr, bdr_w);
        }

        // Left slot badge (P1..S3)
        let tag_r = HudRect::ltrb(
            rx + 4.0 * s,
            y + 3.0 * s,
            rx + 28.0 * s,
            y + mod_row_h - 3.0 * s,
        );
        c.color(
            if row.is_target { bdr_col } else { "#241e18" },
            if row.is_target { 0.28 } else { 0.82 },
        );
        c.fill_round(RoundRect::new(tag_r, 3.0 * s));
        c.color(if row.is_target { "#ffffff" } else { "#a89778" }, 0.98);
        c.text(&row.slot_tag, Font::HudBadge, tag_r);

        // Right-side compact status / tier chip (F, D, C, T1)
        let mut badge_parts: Vec<&str> = Vec::new();
        if row.fractured {
            badge_parts.push("F");
        }
        if row.desecrated {
            badge_parts.push("D");
        }
        if row.crafted {
            badge_parts.push("C");
        }
        if !row.tier.is_empty() && !row.empty {
            badge_parts.push(row.tier.as_str());
        }
        let badge_txt = badge_parts.join(" ");
        let badge_reserve = if badge_txt.is_empty() {
            6.0 * s
        } else {
            46.0 * s
        };
        if !badge_txt.is_empty() {
            let bcol = if row.tier == "T1" || row.fractured {
                "#f0c76e"
            } else if row.desecrated {
                "#5ce8ab"
            } else if row.crafted {
                "#7cb8ff"
            } else {
                "#948a7a"
            };
            c.color(bcol, 0.96);
            c.text(
                &badge_txt,
                Font::CardMeta,
                HudRect::ltrb(rx + rw - 48.0 * s, y, rx + rw - 6.0 * s, y + mod_row_h),
            );
        }

        // Clean single-line mod text without redundant prefixes or embedded newlines
        let clean_mod = sanitize_hud_single_line(&row.text);
        c.color(txt_col, 0.98);
        c.text(
            &clean_mod,
            Font::HudMod,
            HudRect::ltrb(rx + 33.0 * s, y, rx + rw - badge_reserve, y + mod_row_h),
        );
    }

    /// Chance to hit and to miss, for crafts with a random result.
    fn odds(&self, c: &mut Canvas) {
        let &Self {
            ch,
            s,
            rect,
            body_bot: odds_top,
            odds_h,
            ..
        } = self;
        // HIT / MISS ODDS SUB-BAND (probabilistic moves; amber HIGH VAR tint when hit < 35%)
        if self.show_odds
            && let Some(ref odds) = ch.hit_miss_line
            && let Some(parts) = parse_hud_hit_miss_parts(odds)
        {
            let odds_bot = odds_top + odds_h;
            let high_var = ch.is_high_variance || parts.is_high_variance();
            let band_bg = if high_var { "#1a140d" } else { "#10131a" };
            let band_rule = if high_var { "#8a6824" } else { "#3d3324" };
            c.color(band_bg, 0.98);
            c.fill(HudRect::ltrb(
                rect.left + 4.0 * s,
                odds_top,
                rect.right - 4.0 * s,
                odds_bot,
            ));
            c.color(band_rule, 0.90);
            c.fill(HudRect::ltrb(
                rect.left + 4.0 * s,
                odds_top,
                rect.right - 4.0 * s,
                odds_top + 1.0 * s,
            ));

            // Optional compact amber `HIGH VAR` pill on the left edge when hit < 35%
            let mut left_edge = rect.left + 10.0 * s;
            if high_var {
                let hv_w_px = 68.0 * s;
                let hv_r = HudRect::ltrb(
                    left_edge,
                    odds_top + 3.5 * s,
                    left_edge + hv_w_px,
                    odds_bot - 3.5 * s,
                );
                let hv_rr = RoundRect::new(hv_r, 3.5 * s);
                c.color("#33220d", 0.98);
                c.fill_round(hv_rr);
                c.color("#f0b94a", 0.92);
                c.stroke_round(hv_rr, 1.0 * s);
                c.text("HIGH VAR", Font::HudSubline, hv_r);
                left_edge += hv_w_px + 6.0 * s;
            }

            let hit_col = if high_var { "#f0b94a" } else { "#5ce8ab" };
            if let Some(ref right_part) = parts.right {
                let avail_mid = left_edge + (rect.right - 10.0 * s - left_edge) * 0.5;
                c.color(hit_col, 1.0);
                c.text(
                    &parts.left,
                    Font::CardMeta,
                    HudRect::ltrb(
                        left_edge,
                        odds_top + 1.0 * s,
                        avail_mid - 10.0 * s,
                        odds_bot,
                    ),
                );

                c.color("#8f826c", 0.95);
                c.text(
                    "·",
                    Font::HudBadge,
                    HudRect::ltrb(
                        avail_mid - 9.0 * s,
                        odds_top + 1.0 * s,
                        avail_mid + 9.0 * s,
                        odds_bot,
                    ),
                );

                c.color("#ffae6b", 1.0);
                c.text(
                    right_part,
                    Font::CardNote,
                    HudRect::ltrb(
                        avail_mid + 10.0 * s,
                        odds_top + 1.0 * s,
                        rect.right - 10.0 * s,
                        odds_bot,
                    ),
                );
            } else {
                // Resilient single-line fallback when delimiter is absent
                c.color(hit_col, 1.0);
                c.text(
                    &parts.left,
                    Font::HudSubline,
                    HudRect::ltrb(
                        left_edge,
                        odds_top + 1.0 * s,
                        rect.right - 10.0 * s,
                        odds_bot,
                    ),
                );
            }
        }
    }

    /// The second best craft and a short warning.
    fn footer(&self, c: &mut Canvas) {
        let &Self {
            ch,
            s,
            rect,
            card_w,
            body_bot,
            odds_h,
            ..
        } = self;
        // FOOTER: ONLY #2 Runner-Up Chip + Optional Warning Badge (no #3 clutter)
        if ch.runner_up_name.is_none() && ch.warning_short.is_none() {
            return;
        }
        let f_top = body_bot + odds_h;
        c.color("#0c0b10", 0.98);
        c.fill(HudRect::ltrb(
            rect.left + 4.0 * s,
            f_top,
            rect.right - 4.0 * s,
            rect.bottom - 4.0 * s,
        ));
        c.color("#4a3b24", 0.85);
        c.fill(HudRect::ltrb(
            rect.left + 4.0 * s,
            f_top,
            rect.right - 4.0 * s,
            f_top + 1.0 * s,
        ));

        let footer_lay = compute_hud_footer_layout(
            rect.left,
            card_w,
            f_top,
            ch.runner_up_name.is_some(),
            ch.warning_short.is_some(),
            s,
        );

        if let (Some(r2_name), Some(cr)) = (ch.runner_up_name.as_ref(), footer_lay.chips_rect) {
            c.color("#15131b", 0.96);
            c.fill_round(RoundRect::new(cr, 4.0 * s));
            c.color("#3a3023", 0.88);
            c.stroke_round(RoundRect::new(cr, 4.0 * s), 0.9 * s);

            let mut cx = cr.left + 5.0 * s;
            c.color("#a18b64", 0.96);
            c.text(
                "#2",
                Font::HudBadge,
                HudRect::ltrb(cx, cr.top, cx + 20.0 * s, cr.bottom),
            );
            cx += 21.0 * s;

            if let Some(ref icon) = self.runner_up_icon {
                let isz = 16.0 * s;
                let iy = cr.top + ((cr.bottom - cr.top) - isz) * 0.5;
                c.icon(icon, HudRect::ltrb(cx, iy, cx + isz, iy + isz));
                cx += isz + 5.0 * s;
            }

            let net = ch.runner_up_net.as_deref();
            let txt = if let Some(n) = net {
                format!("{r2_name} {n}")
            } else {
                r2_name.to_string()
            };
            let tcol = if net.is_some_and(|n| n.starts_with('+')) {
                "#8ee6c2"
            } else {
                "#cfc5b2"
            };
            c.color(tcol, 0.96);
            c.text(
                &txt,
                Font::CardNote,
                HudRect::ltrb(cx, cr.top, cr.right - 5.0 * s, cr.bottom),
            );
        }

        if let (Some(warn), Some(wr)) = (ch.warning_short.as_ref(), footer_lay.warn_rect) {
            c.color("#ff9b9b", 0.98);
            let warn_fmt = if footer_lay.stacked || ch.runner_up_name.is_none() {
                Font::HudSubline
            } else {
                Font::CardMeta
            };
            c.text(format!("⚠ {warn}"), warn_fmt, wr);
        }
    }
}
