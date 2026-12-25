//! Build & PoB2 Upgrade Sim tab for `PoE2 Crafting Bench` (`gpui 0.2.2`).
//!
//! Extracted from `gpui_app.rs` — owns active character card, GGG OAuth PKCE
//! character sync, local PoB2 build picker, passive tree preview, equipped gear,
//! opt-in PoB2 Ctrl+C HUD mode toggle, and last Ctrl+C sim card.

#![cfg(windows)]

use crate::gpui_app::{
    AMBER, ActiveTab, BORDER, BORDER_HI, DIM, GOLD, GOLD_HI, GREEN, LedgerApp, MUTED, TEXT,
    TEXT_SOFT, card_heading, handle_text_input_key, poe_btn, poe_card, poe_primary_btn,
    tier_filter_pill,
};
use crate::gpui_charts::render_passive_tree_canvas;
use crate::theme_presets::fmt_comma_int;
use crate::web::WebCmd;
use gpui::{Context, Div, FontWeight, KeyDownEvent, Window, div, prelude::*, px, rgb};

impl LedgerApp {
    pub(crate) fn save_oauth_pob_inputs(&mut self, cx: &mut Context<Self>) {
        let mut p = self.current_settings_payload();
        let cid = self.oauth_client_id_buf.trim().to_string();
        p.oauth_client_id = if cid.is_empty() { None } else { Some(cid) };
        let parsed_port = self
            .oauth_port_buf
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|&port| port >= 1024)
            .unwrap_or(47822);
        p.oauth_redirect_port = parsed_port;
        self.oauth_port_buf = parsed_port.to_string();
        let raw_path = self.oauth_path_buf.trim().to_string();
        p.oauth_redirect_path = if raw_path.is_empty() || raw_path.starts_with('/') {
            raw_path
        } else {
            format!("/{raw_path}")
        };
        self.oauth_path_buf = p.oauth_redirect_path.clone();
        let exe = self.pob2_exe_buf.trim().to_string();
        p.pob2_exe = if exe.is_empty() { None } else { Some(exe) };
        self.push_settings(p, Some("Saved OAuth & PoB2 settings"), cx);
    }

    pub(crate) fn render_build_tab(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let s = &self.snap.settings;
        let has_client_id = s
            .oauth_client_id
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty());
        let code_focused = self.build_code_focus.is_focused(window);
        let pob2_hud_on = self.snap.hud_pob2_upgrade_enabled;

        // Left Top Card: Active Character, Live Stats & Import Sources
        let mut char_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(card_heading("Active Character & Build Sources"))
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(rgb(0x100e0b))
                            .border_1()
                            .border_color(rgb(if self.snap.pob2_exe_detected.is_some() {
                                0x3b6e44
                            } else {
                                BORDER
                            }))
                            .text_size(px(11.0))
                            .text_color(rgb(if self.snap.pob2_exe_detected.is_some() {
                                0x6ae682
                            } else {
                                MUTED
                            }))
                            .child(if self.snap.pob2_exe_detected.is_some() {
                                "pob2-core Ready"
                            } else {
                                "pob2.exe Not Found"
                            }),
                    ),
            );

        if let Some(ref b) = self.snap.active_build {
            let asc = if b.ascendancy.is_empty() || b.ascendancy == "None" {
                b.class.clone()
            } else {
                format!("{} ({})", b.ascendancy, b.class)
            };
            let stat_chip = |label: &str, val: String, accent: u32| {
                div()
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(4.0))
                    .bg(rgb(0x100e0b))
                    .border_1()
                    .border_color(rgb(0x282118))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(rgb(DIM))
                            .child(label.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(accent))
                            .child(val),
                    )
            };
            char_card = char_card.child(
                div()
                    .p(px(10.0))
                    .rounded(px(5.0))
                    .bg(rgb(0x110f0c))
                    .border_1()
                    .border_color(rgb(BORDER_HI))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(15.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(GOLD_HI))
                                            .child(format!("{}  ·  Lv {}", b.name, b.level)),
                                    )
                                    .child(
                                        div().text_size(px(11.5)).text_color(rgb(MUTED)).child(
                                            format!(
                                                "{asc}  ·  {}  ·  {} passives",
                                                b.main_skill.as_deref().unwrap_or("No main skill"),
                                                b.allocated_nodes
                                            ),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(3.0))
                                    .bg(rgb(0x1e1912))
                                    .border_1()
                                    .border_color(rgb(BORDER))
                                    .text_size(px(10.5))
                                    .text_color(rgb(GOLD))
                                    .child(b.source.to_ascii_uppercase()),
                            ),
                    )
                    .child(
                        div()
                            .grid()
                            .grid_cols(4)
                            .gap(px(6.0))
                            .child(stat_chip(
                                &b.dps_label,
                                fmt_comma_int(b.dps.round() as i64),
                                GOLD_HI,
                            ))
                            .child(stat_chip(
                                "Total EHP",
                                fmt_comma_int(b.ehp.round() as i64),
                                0x6ae682,
                            ))
                            .child(stat_chip(
                                "Life / ES",
                                format!(
                                    "{} / {}",
                                    b.life.round() as i64,
                                    b.energy_shield.round() as i64
                                ),
                                TEXT,
                            ))
                            .child(stat_chip(
                                "Spirit",
                                format!("{}", b.spirit.round() as i64),
                                0x7ac7ff,
                            ))
                            .child(stat_chip(
                                "Fire Res",
                                format!("{}%", b.fire_res.round() as i64),
                                if b.fire_res >= 75.0 { 0x6ae682 } else { 0xf26464 },
                            ))
                            .child(stat_chip(
                                "Cold Res",
                                format!("{}%", b.cold_res.round() as i64),
                                if b.cold_res >= 75.0 { 0x6ae682 } else { 0xf26464 },
                            ))
                            .child(stat_chip(
                                "Light Res",
                                format!("{}%", b.lightning_res.round() as i64),
                                if b.lightning_res >= 75.0 {
                                    0x6ae682
                                } else {
                                    0xf26464
                                },
                            ))
                            .child(stat_chip(
                                "Chaos Res",
                                format!("{}%", b.chaos_res.round() as i64),
                                if b.chaos_res >= 50.0 {
                                    0x6ae682
                                } else {
                                    0xc8aa6e
                                },
                            )),
                    ),
            );
        } else {
            char_card = char_card.child(
                div()
                    .p(px(12.0))
                    .rounded(px(4.0))
                    .bg(rgb(0x100e0b))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .text_size(px(12.0))
                    .text_color(rgb(MUTED))
                    .child("No build loaded yet. Select a local PoB2 build below, paste a share code, or connect GGG OAuth to inspect gear and optional PoB2 upgrade sims."),
            );
        }

        if let Some(ref st) = self.snap.build_status {
            char_card = char_card.child(
                div()
                    .px(px(9.0))
                    .py(px(5.0))
                    .rounded(px(4.0))
                    .bg(rgb(0x13100c))
                    .border_1()
                    .border_color(rgb(0x2d251b))
                    .text_size(px(11.0))
                    .text_color(rgb(TEXT_SOFT))
                    .child(st.clone()),
            );
        }

        // GGG OAuth Character Sync block
        let mut oauth_box = div()
            .p(px(10.0))
            .rounded(px(4.0))
            .bg(rgb(0x100e0b))
            .border_1()
            .border_color(rgb(0x282118))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child("GGG Character API (OAuth 2.1 PKCE)"),
                            )
                            .child(div().text_size(px(11.0)).text_color(rgb(DIM)).child(
                                if self.snap.oauth_connected {
                                    format!(
                                        "Connected{} · {} PoE2 character(s)",
                                        self.snap
                                            .oauth_username
                                            .as_deref()
                                            .map(|u| format!(" as {u}"))
                                            .unwrap_or_default(),
                                        self.snap.oauth_characters.len()
                                    )
                                } else if has_client_id {
                                    format!(
                                        "Ready (redirect: {})",
                                        poe2_core::oauth::build_redirect_uri(
                                            s.oauth_redirect_port,
                                            &s.oauth_redirect_path
                                        )
                                    )
                                } else {
                                    "Set your OAuth Client ID in Settings to sync characters directly"
                                        .into()
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when(!has_client_id && !self.snap.oauth_connected, |d| {
                                d.child(poe_btn("bld-cfg-oauth").child("Set Client ID →").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.active_tab = ActiveTab::Settings;
                                        cx.notify();
                                    }),
                                ))
                            })
                            .when(has_client_id && !self.snap.oauth_connected, |d| {
                                d.child(
                                    poe_primary_btn(
                                        "bld-oauth-connect",
                                        if self.snap.oauth_busy {
                                            "Waiting for Browser…"
                                        } else {
                                            "Connect GGG OAuth"
                                        },
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let _ = this.cmd_tx.send(WebCmd::OAuthConnect);
                                        this.show_toast("Launching GGG OAuth in browser…", GOLD);
                                        cx.notify();
                                    })),
                                )
                            })
                            .when(self.snap.oauth_connected, |d| {
                                d.child(poe_btn("bld-oauth-refresh").child("Refresh").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        let _ = this.cmd_tx.send(WebCmd::OAuthRefreshCharacters);
                                        this.show_toast("Refreshing GGG characters…", GOLD);
                                        cx.notify();
                                    }),
                                ))
                                .child(poe_btn("bld-oauth-disc").child("Disconnect").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        let _ = this.cmd_tx.send(WebCmd::OAuthDisconnect);
                                        cx.notify();
                                    }),
                                ))
                            }),
                    ),
            );
        if !self.snap.oauth_characters.is_empty() {
            let active_name = self
                .snap
                .active_build
                .as_ref()
                .map(|b| b.name.as_str())
                .unwrap_or("");
            oauth_box = oauth_box.child(div().flex().flex_wrap().gap(px(6.0)).children(
                self.snap.oauth_characters.iter().enumerate().map(|(i, ch)| {
                    let cname = ch.name.clone();
                    let label = format!("{} (Lv{} {})", ch.name, ch.level, ch.class);
                    let is_active = ch.name == active_name;
                    tier_filter_pill(("ochar", i), &label, GOLD_HI, is_active).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let _ = this
                                .cmd_tx
                                .send(WebCmd::OAuthImportCharacter(cname.clone()));
                            this.show_toast(format!("Syncing {cname}…"), GOLD);
                            cx.notify();
                        }),
                    )
                }),
            ));
        }
        char_card = char_card.child(oauth_box);

        // Local Builds + PoB2 Share Code import
        let active_path = self
            .snap
            .active_build
            .as_ref()
            .and_then(|b| b.source_path.as_deref())
            .unwrap_or("");
        char_card = char_card
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(MUTED))
                                    .child(format!(
                                        "Local PoB2 Builds ({} found):",
                                        self.snap.local_builds.len()
                                    )),
                            )
                            .child(poe_btn("bld-rescan-local").child("Rescan").on_click(
                                cx.listener(|this, _, _, _| {
                                    let _ = this.cmd_tx.send(WebCmd::RefreshLocalBuilds);
                                }),
                            )),
                    )
                    .child(if self.snap.local_builds.is_empty() {
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(DIM))
                            .child("No .xml / .json / .build files found in Documents\\Path of Building (PoE2)\\Builds\\ or %LOCALAPPDATA%\\poe2-crafting-bench\\builds\\")
                    } else {
                        div().flex().flex_wrap().gap(px(6.0)).children(
                            self.snap.local_builds.iter().take(12).enumerate().map(|(i, bf)| {
                                let p = bf.path.clone();
                                let nm = bf.name.clone();
                                let is_active = bf.path.to_string_lossy() == active_path;
                                tier_filter_pill(("lbld", i), &bf.name, GOLD, is_active).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        let _ = this.cmd_tx.send(WebCmd::LoadBuildFile(p.clone()));
                                        this.show_toast(format!("Loading {nm}…"), GOLD);
                                        cx.notify();
                                    }),
                                )
                            }),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("bld-code-input")
                            .track_focus(&self.build_code_focus)
                            .flex_1()
                            .h(px(30.0))
                            .px(px(10.0))
                            .rounded(px(4.0))
                            .bg(rgb(0x0d0b09))
                            .border_1()
                            .border_color(rgb(if code_focused { GOLD } else { BORDER }))
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .cursor_text()
                            .on_click(cx.listener(|this, _, window, cx| {
                                window.focus(&this.build_code_focus);
                                cx.notify();
                            }))
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                                if handle_text_input_key(ev, &mut this.build_code_buf, window, cx)
                                    && !this.build_code_buf.trim().is_empty()
                                {
                                    let code = std::mem::take(&mut this.build_code_buf);
                                    let _ = this.cmd_tx.send(WebCmd::LoadBuildCode {
                                        code,
                                        name: Some("Pasted Build".into()),
                                    });
                                    this.show_toast("Importing share code…", GOLD);
                                    cx.notify();
                                }
                            }))
                            .child(if self.build_code_buf.is_empty() {
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(DIM))
                                    .child("Paste PoB2 share code (Ctrl+V) and press Enter…")
                            } else {
                                let preview = if self.build_code_buf.len() > 48 {
                                    format!(
                                        "{}… ({} chars)",
                                        &self.build_code_buf[..48],
                                        self.build_code_buf.len()
                                    )
                                } else {
                                    self.build_code_buf.clone()
                                };
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(TEXT))
                                    .child(preview)
                            }),
                    )
                    .child(poe_btn("bld-import-code").child("Import Code").on_click(
                        cx.listener(|this, _, _, cx| {
                            if !this.build_code_buf.trim().is_empty() {
                                let code = std::mem::take(&mut this.build_code_buf);
                                let _ = this.cmd_tx.send(WebCmd::LoadBuildCode {
                                    code,
                                    name: Some("Pasted Build".into()),
                                });
                                this.show_toast("Importing share code…", GOLD);
                                cx.notify();
                            }
                        }),
                    )),
            );

        // Right Top Card: Lightweight Passive Tree Preview
        let mut tree_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(card_heading("Passive Skill Tree Preview"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .text_size(px(10.5))
                            .text_color(rgb(MUTED))
                            .child("● Keystone")
                            .child("● Notable")
                            .child("● Jewel"),
                    ),
            );
        if let Some(tree) = self
            .snap
            .active_build
            .as_ref()
            .and_then(|b| b.tree.clone())
        {
            let keystones: Vec<String> = tree
                .nodes
                .iter()
                .filter(|n| n.allocated && n.kind == 2 && !n.name.is_empty())
                .map(|n| n.name.clone())
                .take(8)
                .collect();
            let notables_cnt = tree
                .nodes
                .iter()
                .filter(|n| n.allocated && n.kind == 1)
                .count();
            tree_card = tree_card
                .child(
                    div()
                        .w_full()
                        .h(px(340.0))
                        .rounded(px(5.0))
                        .bg(rgb(0x090806))
                        .border_1()
                        .border_color(rgb(0x282118))
                        .overflow_hidden()
                        .child(render_passive_tree_canvas(tree)),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(rgb(MUTED))
                                .child(format!("{notables_cnt} Notables")),
                        )
                        .children(keystones.into_iter().map(|ks| {
                            div()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(3.0))
                                .bg(rgb(0x1f1910))
                                .border_1()
                                .border_color(rgb(0x735b2c))
                                .text_size(px(10.5))
                                .text_color(rgb(GOLD_HI))
                                .child(ks)
                        })),
                );
        } else {
            tree_card = tree_card.child(
                div()
                    .w_full()
                    .h(px(340.0))
                    .rounded(px(5.0))
                    .bg(rgb(0x090806))
                    .border_1()
                    .border_color(rgb(0x282118))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(rgb(DIM))
                    .child("Load a build to view its allocated passive tree"),
            );
        }

        // Bottom Left Card: Equipped Items + In-Session Undo / Save XML Toolbar
        let pending_swaps = self
            .snap
            .active_build
            .as_ref()
            .map(|b| b.pending_swaps.as_slice())
            .unwrap_or(&[]);
        let has_disk_source = self
            .snap
            .active_build
            .as_ref()
            .and_then(|b| b.source_path.as_ref())
            .is_some();

        let mut gear_header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(card_heading("Equipped Gear"))
                    .when(!pending_swaps.is_empty(), |d| {
                        let n = pending_swaps.len();
                        d.child(
                            div()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(3.0))
                                .bg(rgb(0x281f0f))
                                .border_1()
                                .border_color(rgb(AMBER))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(AMBER))
                                .child(format!(
                                    "{n} UNSAVED SWAP{}",
                                    if n == 1 { "" } else { "S" }
                                )),
                        )
                    }),
            );

        if !pending_swaps.is_empty() || has_disk_source {
            let last_slot = pending_swaps
                .last()
                .map(|sw| format!("Undo ({})", sw.slot))
                .unwrap_or_else(|| "Undo".to_string());
            gear_header = gear_header.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .when(!pending_swaps.is_empty(), |d| {
                        d.child(
                            poe_primary_btn("bld-save-xml", "Save XML").on_click(cx.listener(
                                |this, _, _, cx| {
                                    let _ = this.cmd_tx.send(WebCmd::SaveBuildXml);
                                    this.show_toast("Saving build XML to disk…", GREEN);
                                    cx.notify();
                                },
                            )),
                        )
                        .child(poe_btn("bld-undo-swap").child(last_slot).on_click(
                            cx.listener(|this, _, _, cx| {
                                let _ = this.cmd_tx.send(WebCmd::UndoBuildSwap);
                                this.show_toast("Undoing last in-session swap…", AMBER);
                                cx.notify();
                            }),
                        ))
                        .child(poe_btn("bld-undo-all").child("Undo All").on_click(
                            cx.listener(|this, _, _, cx| {
                                let _ = this.cmd_tx.send(WebCmd::UndoAllBuildSwaps);
                                this.show_toast("Reverting all unsaved swaps…", AMBER);
                                cx.notify();
                            }),
                        ))
                    })
                    .when(has_disk_source, |d| {
                        d.child(
                            poe_btn("bld-reload-disk")
                                .child("Reload from Disk")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let _ = this.cmd_tx.send(WebCmd::ReloadBuildFromDisk);
                                    this.show_toast("Reloading build from disk…", GOLD);
                                    cx.notify();
                                })),
                        )
                    }),
            );
        }

        let mut gear_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(gear_header);
        if let Some(ref b) = self.snap.active_build {
            if b.items.is_empty() {
                gear_card = gear_card.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(DIM))
                        .child("No equipped gear in this build (e.g. .build planner skeleton). Press Ctrl+C on items in-game and click Equip to stage swaps in-session."),
                );
            } else {
                gear_card = gear_card.children(b.items.iter().enumerate().map(|(idx, it)| {
                    let is_dirty = b.dirty_slots.iter().any(|s| s == &it.slot);
                    let r_col = match it.rarity.to_ascii_uppercase().as_str() {
                        "UNIQUE" | "RELIC" => 0xd47635,
                        "RARE" => 0xf2e16b,
                        "MAGIC" => 0x7ea6ff,
                        _ => TEXT_SOFT,
                    };
                    let can_weight = matches!(
                        it.slot.as_str(),
                        "Amulet"
                            | "Helmet"
                            | "Gloves"
                            | "Boots"
                            | "Body Armour"
                            | "Belt"
                            | "Ring 1"
                            | "Ring 2"
                            | "Weapon 1"
                            | "Weapon 2"
                    );
                    let slot_for_btn = it.slot.clone();
                    div()
                        .px(px(9.0))
                        .py(px(5.0))
                        .rounded(px(4.0))
                        .bg(rgb(if is_dirty { 0x1a150c } else { 0x100e0b }))
                        .border_1()
                        .border_color(rgb(if is_dirty { AMBER } else { 0x241e16 }))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w(px(96.0))
                                .text_size(px(11.0))
                                .text_color(rgb(if is_dirty { AMBER } else { MUTED }))
                                .child(it.slot.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(rgb(r_col))
                                        .child(if it.name.is_empty() {
                                            it.base.clone()
                                        } else {
                                            it.name.clone()
                                        }),
                                )
                                .when(is_dirty, |d| {
                                    d.child(
                                        div()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(3.0))
                                            .bg(rgb(0x2d220e))
                                            .border_1()
                                            .border_color(rgb(0x7d5d22))
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(AMBER))
                                            .child("MODIFIED"),
                                    )
                                }),
                        )
                        .when(can_weight, |d| {
                            d.child(
                                poe_btn(("bld-wtrade", idx))
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .text_size(px(10.5))
                                    .child("Trade2 ⚡")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = this.cmd_tx.send(WebCmd::OpenWeightedTrade {
                                            slot: slot_for_btn.clone(),
                                            max_price: None,
                                        });
                                        this.show_toast(
                                            format!(
                                                "Computing Flux-aware Trade2 for {slot_for_btn} (all prices)…"
                                            ),
                                            GOLD,
                                        );
                                        cx.notify();
                                    })),
                            )
                        })
                }));
            }
        } else {
            gear_card = gear_card.child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(DIM))
                    .child("Equipped slots will appear here once a character is loaded."),
            );
        }

        // Bottom Right Card: Last Ctrl+C Card + Opt-in PoB2 HUD Toggle
        let mut sim_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(card_heading("Last Ctrl+C Card"))
                    .child(
                        tier_filter_pill(
                            "bld-pob2-hud-toggle",
                            if pob2_hud_on {
                                "Ctrl+C HUD: PoB2 DPS/EHP ON"
                            } else {
                                "Ctrl+C HUD: Craft Solver (Default)"
                            },
                            if pob2_hud_on { AMBER } else { GREEN },
                            pob2_hud_on,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let next = !this.snap.hud_pob2_upgrade_enabled;
                            this.snap.hud_pob2_upgrade_enabled = next;
                            let _ = this.cmd_tx.send(WebCmd::SetHudPob2Mode(next));
                            this.show_toast(
                                if next {
                                    "Enabled PoB2 DPS/EHP Ctrl+C HUD popup"
                                } else {
                                    "Switched Ctrl+C HUD back to Live Craft Solver"
                                },
                                if next { AMBER } else { GREEN },
                            );
                            cx.notify();
                        })),
                    ),
            );
        if let Some(ref sim) = self.snap.last_item_sim {
            let c = &sim.card;
            let (v_txt, pill_bg, pill_bdr, pill_fg, accent_bar) = match c.verdict {
                poe2_core::models::UpgradeVerdict::Upgrade => {
                    ("UPGRADE", 0x16261b, 0x356143, 0x8be0a4, 0x4da66a)
                }
                poe2_core::models::UpgradeVerdict::Sidegrade => {
                    ("SIDEGRADE", 0x261f12, 0x6b5830, 0xf0d79e, 0xc8aa6e)
                }
                poe2_core::models::UpgradeVerdict::Downgrade => {
                    ("DOWNGRADE", 0x291818, 0x633532, 0xe09892, 0xb85d56)
                }
                poe2_core::models::UpgradeVerdict::Equipped => {
                    ("EQUIPPED", 0x14242b, 0x335e6e, 0x9ad8eb, 0x5da8bf)
                }
                poe2_core::models::UpgradeVerdict::PriceCheck => {
                    ("CRAFT / PRICE", 0x261f12, 0x7a643e, 0xf2d488, 0xd4ad5a)
                }
            };
            let delta_col = |v: f64, eps: f64| -> u32 {
                if v >= eps {
                    0x8be0a4
                } else if v <= -eps {
                    0xe09892
                } else {
                    MUTED
                }
            };
            let sim_chip = |label: &str, val: String, col: u32| {
                div()
                    .px(px(9.0))
                    .py(px(5.0))
                    .rounded(px(4.0))
                    .bg(rgb(0x14120e))
                    .border_1()
                    .border_color(rgb(0x2a2319))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(rgb(DIM))
                            .child(label.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(col))
                            .child(val),
                    )
            };

            let is_price_or_craft =
                matches!(c.verdict, poe2_core::models::UpgradeVerdict::PriceCheck);
            let mut metrics_row = div().flex().flex_wrap().gap(px(8.0));
            if !is_price_or_craft {
                metrics_row = metrics_row
                    .child(sim_chip(
                        "DPS",
                        format!("{:+.1}%", c.dps_pct),
                        delta_col(c.dps_pct, 0.2),
                    ))
                    .child(sim_chip(
                        "EHP",
                        format!("{:+.1}%", c.ehp_pct),
                        delta_col(c.ehp_pct, 0.2),
                    ));
                if c.life_delta.abs() >= 1.0 {
                    metrics_row = metrics_row.child(sim_chip(
                        "Life",
                        format!("{:+.0}", c.life_delta),
                        delta_col(c.life_delta, 1.0),
                    ));
                }
                if c.es_delta.abs() >= 1.0 {
                    metrics_row = metrics_row.child(sim_chip(
                        "Energy Shield",
                        format!("{:+.0}", c.es_delta),
                        delta_col(c.es_delta, 1.0),
                    ));
                }
                if c.spirit_delta.abs() >= 1.0 {
                    metrics_row = metrics_row.child(sim_chip(
                        "Spirit",
                        format!("{:+.0}", c.spirit_delta),
                        if c.spirit_delta > 0.0 {
                            0x7ac7ff
                        } else {
                            0xe09892
                        },
                    ));
                }
            }

            sim_card = sim_card
                .child(
                    div()
                        .rounded(px(5.0))
                        .bg(rgb(0x100e0b))
                        .border_1()
                        .border_color(rgb(0x30281d))
                        .overflow_hidden()
                        .flex()
                        .child(div().w(px(3.5)).bg(rgb(accent_bar)))
                        .child(
                            div()
                                .flex_1()
                                .p(px(12.0))
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .px(px(8.0))
                                                        .py(px(2.0))
                                                        .rounded(px(3.0))
                                                        .bg(rgb(pill_bg))
                                                        .border_1()
                                                        .border_color(rgb(pill_bdr))
                                                        .text_size(px(11.0))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(rgb(pill_fg))
                                                        .child(v_txt),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(12.5))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(rgb(TEXT))
                                                        .child(c.slot.clone()),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(rgb(DIM))
                                                .child(format!("{} ms", c.elapsed_ms)),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(rgb(GOLD_HI))
                                        .child(format!("{} — {}", c.item_title, c.build_name)),
                                )
                                .when(!is_price_or_craft, |d| d.child(metrics_row))
                                .when(c.price_headline.is_some(), |d| {
                                    let ph = c.price_headline.clone().unwrap_or_default();
                                    let pd = c.price_detail.clone().unwrap_or_default();
                                    d.child(
                                        div()
                                            .px(px(9.0))
                                            .py(px(6.0))
                                            .rounded(px(4.0))
                                            .bg(rgb(0x19150d))
                                            .border_1()
                                            .border_color(rgb(0x524226))
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(GOLD_HI))
                                                    .child(ph),
                                            )
                                            .when(!pd.is_empty(), |inner| {
                                                inner.child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(rgb(TEXT_SOFT))
                                                        .child(pd),
                                                )
                                            }),
                                    )
                                })
                                .when(!c.red_flags.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .px(px(9.0))
                                            .py(px(6.0))
                                            .rounded(px(4.0))
                                            .bg(rgb(0x18130d))
                                            .border_1()
                                            .border_color(rgb(0x3b2f1d))
                                            .flex()
                                            .flex_col()
                                            .gap(px(3.0))
                                            .children(c.red_flags.iter().map(|rf| {
                                                div()
                                                    .text_size(px(11.5))
                                                    .text_color(rgb(0xd4a65a))
                                                    .child(rf.clone())
                                            })),
                                    )
                                }),
                        ),
                )
                .child({
                    let can_equip = self.snap.active_build.is_some() && !is_price_or_craft;
                    let tip = if can_equip {
                        "Non-destructive: Equip stages in-session (stack slots freely, then Save XML or Undo)"
                    } else {
                        "Live Craft Solver / GBDT price card (toggle PoB2 HUD above for DPS/EHP diffs)"
                    };
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(rgb(DIM))
                                .child(tip),
                        )
                        .when(can_equip, |el| {
                            el.child(
                                poe_primary_btn("bld-equip-sim", &format!("Equip into {}", c.slot))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let _ = this.cmd_tx.send(WebCmd::EquipLastSimItem);
                                        this.show_toast(
                                            "Staging item in-session (click Save XML to write disk)…",
                                            GOLD,
                                        );
                                        cx.notify();
                                    })),
                            )
                        })
                });
        } else {
            sim_card = sim_card.child(
                div()
                    .p(px(12.0))
                    .rounded(px(4.0))
                    .bg(rgb(0x100e0b))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .text_size(px(12.0))
                    .text_color(rgb(MUTED))
                    .child("Hover any gear item in Path of Exile 2 and press Ctrl+C. PoE2 Crafting Bench reads the clipboard once, runs the Craft Lab solver, and shows the optimal crafting suggestion next to your cursor (toggle PoB2 HUD mode above for DPS/EHP upgrade diffs)."),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap(px(16.0))
                    .child(char_card)
                    .child(tree_card),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap(px(16.0))
                    .child(gear_card)
                    .child(sim_card),
            )
    }
}
