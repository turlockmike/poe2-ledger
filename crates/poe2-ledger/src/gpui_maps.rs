//! Map Runs Ledger tab for `PoE2 Crafting Bench` (`gpui 0.2.2`).
//!
//! Extracted from `gpui_app.rs` — owns the 4-KPI summary strip, aligned
//! 8-column Map Runs table, and expandable Waystone/Tablets/Loot-Delta drawer.

#![cfg(windows)]

use crate::gpui_app::{
    BLUE, BORDER, BORDER_HI, CARD_2, DIM, GOLD, GOLD_DARK, GOLD_DIM, GOLD_HI, GREEN, LedgerApp,
    MUTED, RED, TEXT, TEXT_SOFT, card_heading, kpi_rich_card, poe_card, resolve_tier_index,
    status_pill,
};
use crate::theme_presets::{fmt_div, fmt_div_signed, parse_hex_u32};
use chrono::Local;
use gpui::{AnyElement, Context, Div, FontWeight, div, prelude::*, px, rgb, rgba};

// Strict shared column widths for Map Runs table
const RUN_CHEV_W: f32 = 24.0;
const RUN_TIER_W: f32 = 74.0;
const RUN_TIME_W: f32 = 72.0;
const RUN_GROSS_W: f32 = 88.0;
const RUN_COST_W: f32 = 78.0;
const RUN_NET_W: f32 = 100.0;
const RUN_PACE_W: f32 = 96.0;

impl LedgerApp {
    pub(crate) fn render_runs_tab(&self, cx: &mut Context<Self>) -> Div {
        let runs = &self.snap.recent_runs;
        let tiers = self.snap.theme.effective_tiers();
        let total_net: f64 = runs.iter().map(|r| r.net_div).sum();
        let total_gross: f64 = runs.iter().map(|r| r.gross_div).sum();
        let total_cost: f64 = runs.iter().map(|r| r.cost_div).sum();
        let profitable = runs.iter().filter(|r| r.net_div > 0.0).count();
        let total_active_s: f64 = runs.iter().map(|r| r.active_s).sum();
        let avg_active_m = if runs.is_empty() {
            0.0
        } else {
            (total_active_s / runs.len() as f64) / 60.0
        };
        let pace = self.snap.session_div_per_hr;

        let kpis = div()
            .grid()
            .grid_cols(4)
            .gap(px(12.0))
            .child(kpi_rich_card(
                "SESSION PACE",
                format!("{} d/hr", fmt_div(pace)),
                if pace < 0.0 { RED } else { GOLD_HI },
                "Active map time only".into(),
            ))
            .child(kpi_rich_card(
                "TOTAL NET",
                format!("{} d", fmt_div_signed(total_net)),
                if total_net >= 0.0 { GREEN } else { RED },
                format!(
                    "Gross {}d · Cost {}d",
                    fmt_div(total_gross),
                    fmt_div(total_cost)
                ),
            ))
            .child(kpi_rich_card(
                "MAPS COMPLETED",
                runs.len().to_string(),
                TEXT,
                if runs.is_empty() {
                    "No maps recorded yet".into()
                } else {
                    format!(
                        "Profitable: {}/{} ({:.0}%)",
                        profitable,
                        runs.len(),
                        (profitable as f64 / runs.len() as f64) * 100.0
                    )
                },
            ))
            .child(kpi_rich_card(
                "AVG ACTIVE TIME",
                format!("{:.1}m", avg_active_m),
                GOLD_HI,
                format!("Total active: {:.1}m", total_active_s / 60.0),
            ));

        // Aligned 8-column Map Runs table
        let run_header = div()
            .w_full()
            .px(px(12.0))
            .py(px(9.0))
            .bg(rgb(0x171410))
            .border_b_1()
            .border_color(rgb(BORDER))
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(11.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(MUTED))
            .child(div().w(px(RUN_CHEV_W)).flex_shrink_0())
            .child(div().flex_1().min_w(px(160.0)).child("Area"))
            .child(div().w(px(RUN_TIER_W)).flex_shrink_0().child("Waystone"))
            .child(
                div()
                    .w(px(RUN_TIME_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Active"),
            )
            .child(
                div()
                    .w(px(RUN_GROSS_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Gross"),
            )
            .child(
                div()
                    .w(px(RUN_COST_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Cost"),
            )
            .child(
                div()
                    .w(px(RUN_NET_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Net"),
            )
            .child(
                div()
                    .w(px(RUN_PACE_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child("Pace"),
            );

        let table_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(card_heading("Recent Map Runs"))
            .child(
                div()
                    .w_full()
                    .rounded(px(5.0))
                    .bg(rgb(0x0f0d0b))
                    .border_1()
                    .border_color(rgb(0x262018))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(run_header)
                    .child(if runs.is_empty() {
                        div()
                            .py(px(36.0))
                            .flex()
                            .justify_center()
                            .text_size(px(13.0))
                            .text_color(rgb(MUTED))
                            .child(
                                "Complete a map and return to your Hideout to record your first run.",
                            )
                    } else {
                        div().flex().flex_col().children(
                            runs.iter().rev().take(60).enumerate().map(|(i, run)| {
                                let expanded =
                                    self.expanded_run_id.as_deref() == Some(run.run_id.as_str());
                                let run_id = run.run_id.clone();
                                let total_s = run.active_s.round().max(0.0) as u64;
                                let mins = total_s / 60;
                                let secs = total_s % 60;
                                let net_col = if run.net_div < 0.0 {
                                    RED
                                } else {
                                    parse_hex_u32(
                                        &tiers[resolve_tier_index(&tiers, run.net_div)].color,
                                    )
                                };
                                let ws_label = run
                                    .waystone
                                    .as_ref()
                                    .and_then(|w| {
                                        w.tier.map(|t| format!("T{t} · {}m", w.mods.len()))
                                    })
                                    .unwrap_or_else(|| "—".into());
                                let corrupted =
                                    run.waystone.as_ref().is_some_and(|w| w.corrupted);
                                let ended_local = run
                                    .ended_at
                                    .with_timezone(&Local)
                                    .format("%H:%M")
                                    .to_string();

                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .id(("mrun", i))
                                            .w_full()
                                            .px(px(12.0))
                                            .py(px(9.0))
                                            .cursor_pointer()
                                            .bg(if expanded {
                                                rgb(CARD_2)
                                            } else {
                                                rgba(0x00000000)
                                            })
                                            .border_b_1()
                                            .border_color(rgba(0xfff0d20c))
                                            .hover(|s| s.bg(rgba(0xc8aa6e0e)))
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.expanded_run_id =
                                                    if this.expanded_run_id.as_deref()
                                                        == Some(run_id.as_str())
                                                    {
                                                        None
                                                    } else {
                                                        Some(run_id.clone())
                                                    };
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .w(px(RUN_CHEV_W))
                                                    .flex_shrink_0()
                                                    .text_size(px(12.0))
                                                    .text_color(rgb(GOLD))
                                                    .child(if expanded { "▾" } else { "▸" }),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w(px(160.0))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(7.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(13.0))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(rgb(TEXT))
                                                            .truncate()
                                                            .child(run.area.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(11.0))
                                                            .text_color(rgb(DIM))
                                                            .child(format!(
                                                                "L{} · {}",
                                                                run.area_level, ended_local
                                                            )),
                                                    )
                                                    .when(corrupted, |d| {
                                                        d.child(status_pill(
                                                            "Corrupted",
                                                            None,
                                                            RED,
                                                            0x261212,
                                                            0x692929,
                                                        ))
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .w(px(RUN_TIER_W))
                                                    .flex_shrink_0()
                                                    .text_size(px(12.0))
                                                    .text_color(rgb(GOLD_HI))
                                                    .child(ws_label),
                                            )
                                            .child(
                                                div()
                                                    .w(px(RUN_TIME_W))
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .justify_end()
                                                    .text_size(px(12.0))
                                                    .text_color(rgb(TEXT_SOFT))
                                                    .child(format!("{mins}m {secs:02}s")),
                                            )
                                            .child(
                                                div()
                                                    .w(px(RUN_GROSS_W))
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .justify_end()
                                                    .text_size(px(12.0))
                                                    .text_color(rgb(MUTED))
                                                    .child(format!("{}d", fmt_div(run.gross_div))),
                                            )
                                            .child(
                                                div()
                                                    .w(px(RUN_COST_W))
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .justify_end()
                                                    .text_size(px(12.0))
                                                    .text_color(rgb(DIM))
                                                    .child(format!("{}d", fmt_div(run.cost_div))),
                                            )
                                            .child(
                                                div()
                                                    .w(px(RUN_NET_W))
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .justify_end()
                                                    .gap(px(3.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(12.5))
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(rgb(net_col))
                                                            .child(fmt_div_signed(run.net_div)),
                                                    )
                                                    .child(self.div_icon(14.0)),
                                            )
                                            .child(
                                                div()
                                                    .w(px(RUN_PACE_W))
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .justify_end()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(GOLD_HI))
                                                    .child(format!("{} d/hr", fmt_div(run.div_per_hr))),
                                            ),
                                    )
                                    // 2-Column Expanded Drawer (Waystone/Tablets left | Iconized Loot Delta right)
                                    .when(expanded, |d| d.child(self.render_run_drawer(run)))
                            }),
                        )
                    }),
            );

        div().flex().flex_col().gap(px(16.0)).child(kpis).child(table_card)
    }

    fn render_run_drawer(&self, run: &poe2_core::state::MapRunRecord) -> Div {
        let mut ws_pills: Vec<AnyElement> = Vec::new();
        let mut ws_mods: Vec<String> = Vec::new();
        for biome in &run.biomes {
            ws_pills.push(
                status_pill(biome, None, GREEN, 0x101c15, 0x264834).into_any_element(),
            );
        }
        if let Some(ref ov) = run.map_overlay {
            if let Some(r) = ov.rarity_inc_pct {
                ws_pills.push(
                    status_pill(&format!("+{r}% inc IIR"), None, BLUE, 0x131b24, 0x2c4257)
                        .into_any_element(),
                );
            }
            if let Some(r) = ov.rarity_more_pct {
                ws_pills.push(
                    status_pill(&format!("+{r}% more IIR"), None, BLUE, 0x131b24, 0x2c4257)
                        .into_any_element(),
                );
            }
            if let Some(p) = ov.pack_size_inc_pct {
                ws_pills.push(
                    status_pill(&format!("+{p}% Pack"), None, TEXT_SOFT, 0x171410, BORDER)
                        .into_any_element(),
                );
            }
            if let Some(m) = ov.rare_monsters_inc_pct {
                ws_pills.push(
                    status_pill(&format!("+{m}% Rares"), None, GOLD_HI, 0x171410, BORDER)
                        .into_any_element(),
                );
            }
            for mech in &ov.mechanics {
                ws_pills.push(
                    status_pill(mech, None, GOLD_HI, GOLD_DARK, GOLD).into_any_element(),
                );
            }
            let summary = ov.mods_summary();
            if !summary.is_empty() && ws_mods.is_empty() {
                for part in summary.split("; ") {
                    ws_mods.push(part.to_string());
                }
            }
        }
        if let Some(ref ws) = run.waystone {
            if let Some(t) = ws.tier {
                ws_pills.push(
                    status_pill(&format!("Tier {t}"), None, GOLD_HI, GOLD_DARK, GOLD)
                        .into_any_element(),
                );
            }
            if let Some(r) = ws.item_rarity {
                ws_pills.push(
                    status_pill(&format!("+{r}% IIR"), None, BLUE, 0x131b24, 0x2c4257)
                        .into_any_element(),
                );
            }
            if let Some(p) = ws.pack_size {
                ws_pills.push(
                    status_pill(&format!("+{p}% Pack"), None, TEXT_SOFT, 0x171410, BORDER)
                        .into_any_element(),
                );
            }
            if let Some(m) = ws.monster_rarity {
                ws_pills.push(
                    status_pill(&format!("+{m}% Rares"), None, GOLD_HI, 0x171410, BORDER)
                        .into_any_element(),
                );
            }
            if let Some(rev) = ws.revives {
                ws_pills.push(
                    status_pill(&format!("{rev} Revives"), None, MUTED, 0x171410, BORDER)
                        .into_any_element(),
                );
            }
            for m in &ws.mods {
                ws_mods.push(m.text.clone());
            }
        }

        let has_pills = !ws_pills.is_empty();
        div()
            .p(px(14.0))
            .bg(rgb(0x100e0b))
            .border_b_1()
            .border_color(rgb(BORDER))
            .grid()
            .grid_cols(2)
            .gap(px(16.0))
            // Left: Waystone & Tablets
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .font_family("Georgia")
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(GOLD_HI))
                            .child("Waystone & Tablets"),
                    )
                    .when(has_pills, |d| {
                        d.child(div().flex().flex_wrap().gap(px(5.0)).children(ws_pills))
                    })
                    .when(ws_mods.is_empty() && !has_pills && run.tablets.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(DIM))
                                .child("No staged waystone or tablet mods captured for this run."),
                        )
                    })
                    .children(ws_mods.into_iter().take(10).map(|m| {
                        div()
                            .pl(px(8.0))
                            .border_l_2()
                            .border_color(rgb(GOLD_DIM))
                            .text_size(px(11.5))
                            .text_color(rgb(TEXT_SOFT))
                            .child(m)
                    }))
                    .children(run.tablets.iter().map(|tab| {
                        let title = tab.kind.as_deref().unwrap_or("Tablet");
                        let uses = tab
                            .uses_remaining
                            .map(|u| format!(" ({u} uses)"))
                            .unwrap_or_default();
                        div()
                            .mt(px(4.0))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(GOLD))
                                    .child(format!("{title}{uses}")),
                            )
                            .children(tab.mods.iter().take(4).map(|m| {
                                div()
                                    .pl(px(8.0))
                                    .border_l_2()
                                    .border_color(rgb(BORDER_HI))
                                    .text_size(px(11.0))
                                    .text_color(rgb(MUTED))
                                    .child(m.text.clone())
                            }))
                    })),
            )
            // Right: Itemized Loot Delta
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_family("Georgia")
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(GOLD_HI))
                            .child(format!("Itemized Loot Delta ({})", run.loot_delta.len())),
                    )
                    .when(run.loot_delta.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(DIM))
                                .child("No inventory bag delta recorded for this map."),
                        )
                    })
                    .children(run.loot_delta.iter().take(16).map(|ld| {
                        let gain = ld.value_div >= 0.0;
                        div()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .bg(rgb(0x15120f))
                            .border_l_2()
                            .border_color(rgb(if gain { GREEN } else { RED }))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w_0()
                                    .child(self.icon_framed(&ld.name, 26.0))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(rgb(TEXT))
                                            .truncate()
                                            .child(ld.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(rgb(MUTED))
                                            .child(format!("{:+}", ld.count_delta)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(3.0))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(if gain { GREEN } else { RED }))
                                                    .child(fmt_div_signed(ld.value_div)),
                                            )
                                            .child(self.div_icon(13.0)),
                                    ),
                            )
                    })),
            )
    }
}
