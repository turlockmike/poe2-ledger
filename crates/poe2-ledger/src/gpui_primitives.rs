//! Shared native GPUI (`gpui 0.2.2`) PoE2 dark-gold palette constants and reusable UI primitives
//! shared across `gpui_merchant.rs`, `gpui_playbook.rs`, `gpui_craft_stash.rs`, and
//! `gpui_craft_lab.rs`.

#![cfg(windows)]

use gpui::{
    BoxShadow, Div, ElementId, FontWeight, SharedString, Stateful, div, linear_color_stop,
    linear_gradient, point, prelude::*, px, rgb, rgba,
};

// Shared PoE2 Typography (SIL OFL Cinzel + Inter embedded on startup; Consolas for code/regex only)
pub(crate) const FONT_DISPLAY: &str = "Cinzel";
pub(crate) const FONT_UI: &str = "Inter";
pub(crate) const FONT_MONO: &str = "Consolas";

// Shared PoE2 Matte Obsidian, Stone & Antique-Gold Palette
pub(crate) const CARD_TOP: u32 = 0x14120f;
pub(crate) const CARD_BOT: u32 = 0x110f0c;
pub(crate) const CARD_2: u32 = 0x1b1814;
pub(crate) const RECESS_BG: u32 = 0x0c0b09;
pub(crate) const BORDER: u32 = 0x24201a;
pub(crate) const BORDER_HI: u32 = 0x544530;
pub(crate) const GOLD: u32 = 0xc8aa6e;
pub(crate) const GOLD_HI: u32 = 0xf0d79e;
pub(crate) const GOLD_DARK: u32 = 0x2b2318;
pub(crate) const TEXT: u32 = 0xece6da;
pub(crate) const TEXT_SOFT: u32 = 0xcfc6b6;
pub(crate) const MUTED: u32 = 0x93897a;
pub(crate) const DIM: u32 = 0x6c6356;
pub(crate) const GREEN: u32 = 0x4df273;
pub(crate) const RED_BRIGHT: u32 = 0xff6b63;
pub(crate) const AMBER: u32 = 0xf0b94a;
pub(crate) const BLUE: u32 = 0x7ab8e8;

pub(crate) fn poe_card() -> Div {
    div()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(CARD_TOP), 0.0),
            linear_color_stop(rgb(CARD_BOT), 1.0),
        ))
        .border_1()
        .border_color(rgba(0xc8aa6e18))
        .rounded(px(6.0))
        .p(px(16.0))
        .shadow(vec![BoxShadow {
            color: rgba(0x00000038).into(),
            offset: point(px(0.0), px(4.0)),
            blur_radius: px(14.0),
            spread_radius: px(0.0),
        }])
}

/// Borderless elevated matte obsidian surface for clean, card-soup-free panels and tables.
pub(crate) fn poe_surface() -> Div {
    div()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(CARD_TOP), 0.0),
            linear_color_stop(rgb(CARD_BOT), 1.0),
        ))
        .rounded(px(6.0))
        .p(px(14.0))
}

/// Whisper-soft 1px horizontal divider for modern list and table rows.
pub(crate) fn row_divider() -> Div {
    div().h(px(1.0)).w_full().bg(rgba(0xffffff0b))
}

pub(crate) fn card_heading(title: &str) -> Div {
    div()
        .font_family(FONT_DISPLAY)
        .text_size(px(15.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(title.to_string())
}

pub(crate) fn poe_seg() -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .bg(rgb(RECESS_BG))
        .border_1()
        .border_color(rgb(BORDER))
        .rounded(px(4.0))
}

pub(crate) fn seg_btn(id: impl Into<ElementId>, label: &str, active: bool) -> Stateful<Div> {
    let base = div()
        .id(id)
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(3.0))
        .cursor_pointer()
        .border_1()
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .child(SharedString::from(label.to_string()));
    if active {
        base.bg(rgb(GOLD_DARK))
            .border_color(rgba(0xc8aa6e73))
            .text_color(rgb(GOLD_HI))
    } else {
        base.border_color(rgba(0x00000000))
            .text_color(rgb(MUTED))
            .hover(|s| s.text_color(rgb(TEXT)).bg(rgba(0xffffff08)))
    }
}

pub(crate) fn poe_btn(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(11.0))
        .py(px(5.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(0x211c16), 0.0),
            linear_color_stop(rgb(0x171410), 1.0),
        ))
        .border_1()
        .border_color(rgb(BORDER))
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .hover(|s| s.border_color(rgb(GOLD)).text_color(rgb(GOLD_HI)))
}

pub(crate) fn poe_primary_btn(id: impl Into<ElementId>, label: &str) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(12.5))
        .py(px(5.5))
        .rounded(px(4.0))
        .cursor_pointer()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(0x3b2f1c), 0.0),
            linear_color_stop(rgb(0x261e12), 1.0),
        ))
        .border_1()
        .border_color(rgb(GOLD))
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(GOLD_HI))
        .hover(|s| {
            s.bg(linear_gradient(
                180.0,
                linear_color_stop(rgb(0x4b3b23), 0.0),
                linear_color_stop(rgb(0x312617), 1.0),
            ))
        })
        .child(SharedString::from(label.to_string()))
}

pub(crate) fn trade_link_btn(
    id: impl Into<ElementId>,
    label: &str,
    fg: u32,
    bg_hex: u32,
    border_hex: u32,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .bg(rgb(bg_hex))
        .border_1()
        .border_color(rgb(border_hex))
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .hover(move |s| s.border_color(rgb(GOLD_HI)).text_color(rgb(GOLD_HI)))
        .child(SharedString::from(label.to_string()))
}

pub(crate) fn glow_dot(color: u32) -> Div {
    div()
        .size(px(7.5))
        .rounded_full()
        .flex_shrink_0()
        .bg(rgb(color))
        .shadow(vec![BoxShadow {
            color: rgba((color << 8) | 0x99).into(),
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(7.0),
            spread_radius: px(0.0),
        }])
}

pub(crate) fn status_pill(
    text: &str,
    dot_color: Option<u32>,
    fg: u32,
    bg_hex: u32,
    border_hex: u32,
) -> Div {
    div()
        .px(px(9.0))
        .py(px(3.0))
        .rounded_full()
        .bg(rgb(bg_hex))
        .border_1()
        .border_color(rgb(border_hex))
        .flex()
        .items_center()
        .gap(px(6.0))
        .when_some(dot_color, |d, dc| d.child(glow_dot(dc)))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(fg))
                .child(text.to_string()),
        )
}

pub(crate) fn badge_chip(text: &str, fg: u32, bg: u32, bdr: u32) -> Div {
    div()
        .flex_shrink_0()
        .px(px(6.5))
        .py(px(2.0))
        .rounded(px(3.5))
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(bdr))
        .font_family(FONT_UI)
        .text_size(px(10.5))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(fg))
        .child(text.to_string())
}

pub(crate) fn section_kicker(text: &str) -> Div {
    div()
        .font_family(FONT_UI)
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(GOLD))
        .child(text.to_string())
}

pub(crate) fn gold_hairline() -> Div {
    div().w_full().h(px(1.0)).bg(rgba(0xc8aa6e38))
}

/// Sleek, low-profile single-line keyboard shortcut hint strip for the bottom of active tabs.
pub(crate) fn shortcut_hint_strip(items: &[(&str, &str)]) -> Div {
    let mut row = div()
        .w_full()
        .min_w_0()
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(5.0))
        .bg(rgba(0x0c0b09cc))
        .border_1()
        .border_color(rgba(0xffffff0c))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.0));

    for (idx, &(key, desc)) in items.iter().enumerate() {
        if idx > 0 {
            row = row.child(div().text_size(px(11.0)).text_color(rgb(0x473c2e)).child("·"));
        }
        row = row.child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(3.0))
                        .bg(rgb(0x1b1814))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .font_family(FONT_MONO)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(GOLD_HI))
                        .child(key.to_string()),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(MUTED))
                        .child(desc.to_string()),
                ),
        );
    }
    row
}
