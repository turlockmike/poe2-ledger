//! Native GPUI (`gpui 0.2.2`) Precursor Tablet Crafting Regexes page for `PoE2 Crafting Bench`.
//!
//! 100% data-driven from `data/tablets/mods.json` via [`poe2_core::waystones::TabletCatalog`]
//! and [`compile_tablet_craft_regex`], providing 1-click copyable, Thompson-NFA-verified
//! `0`-false-positive PoE2 stash-search regexes (`<= 250` chars) for all 8 Precursor Tablet
//! kinds plus a universal Mixed Quad-Tab All-8 Jackpot Combo and live mod toggles.

#![cfg(windows)]

use crate::gpui_app::{
    AMBER, BORDER, BORDER_HI, CARD_2, DIM, GOLD, GOLD_DARK, GOLD_HI, GREEN, LedgerApp, MUTED,
    RECESS_BG, RED, TEXT, TEXT_SOFT, card_heading, poe_btn, poe_card, poe_seg, seg_btn,
    status_pill,
};
use crate::gpui_primitives::poe_primary_btn;
use gpui::{ClipboardItem, Context, Div, FontWeight, SharedString, div, prelude::*, px, rgb, rgba};
use poe2_core::waystones::{
    TABLET_CRAFT_KIND_ORDER, TabletCatalog, TabletCraftRegexOutput, TabletModInfo,
    compile_mixed_tablet_jackpot_regex, compile_tablet_craft_regex, default_tablet_craft_preset,
    tablet_mod_high_roll_floor,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const MAX_STASH_REGEX_LEN: usize = 250;

/// Per-tablet customizable selection & lazy-loaded `TabletCatalog` cache.
pub(crate) struct TabletsUiState {
    catalog: Option<TabletCatalog>,
    catalog_loaded_from: Option<PathBuf>,
    catalog_error: Option<String>,
    selected_kind: String,
    high_rolls_only: bool,
    selected_prefixes: HashMap<String, HashSet<String>>,
    selected_suffixes: HashMap<String, HashSet<String>>,
    live_dirty: bool,
    cached_live_mods: Vec<TabletModInfo>,
    cached_live_out: TabletCraftRegexOutput,
    cached_mixed: Option<TabletCraftRegexOutput>,
    cached_all_presets: Vec<(String, String, TabletCraftRegexOutput, TabletCraftRegexOutput)>,
}

impl Default for TabletsUiState {
    fn default() -> Self {
        let mut s = Self {
            catalog: None,
            catalog_loaded_from: None,
            catalog_error: None,
            selected_kind: "Ritual Tablet".to_string(),
            high_rolls_only: true,
            selected_prefixes: HashMap::new(),
            selected_suffixes: HashMap::new(),
            live_dirty: true,
            cached_live_mods: Vec::new(),
            cached_live_out: TabletCraftRegexOutput::default(),
            cached_mixed: None,
            cached_all_presets: Vec::new(),
        };
        for &kind in TABLET_CRAFT_KIND_ORDER {
            s.reset_kind_to_default(kind);
        }
        s
    }
}

impl TabletsUiState {
    fn reset_kind_to_default(&mut self, kind: &str) {
        let preset = default_tablet_craft_preset(kind);
        let prefs: HashSet<String> = preset.prefix_stats.iter().map(|s| (*s).to_string()).collect();
        let sufs_src = if self.high_rolls_only {
            preset.jackpot_suffix_stats
        } else {
            preset.roll_suffix_stats
        };
        let sufs: HashSet<String> = sufs_src.iter().map(|s| (*s).to_string()).collect();
        self.selected_prefixes.insert(kind.to_string(), prefs);
        self.selected_suffixes.insert(kind.to_string(), sufs);
        self.live_dirty = true;
    }

    fn resolve_tablets_mods_path(data_dir: Option<&Path>) -> Option<PathBuf> {
        let mut cands: Vec<PathBuf> = Vec::new();
        if let Some(d) = data_dir {
            cands.push(d.join("tablets").join("mods.json"));
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            cands.push(dir.join("data").join("tablets").join("mods.json"));
            if let Some(p2) = dir.parent().and_then(|p| p.parent()) {
                cands.push(p2.join("data").join("tablets").join("mods.json"));
            }
        }
        cands.push(PathBuf::from("data").join("tablets").join("mods.json"));
        cands.into_iter().find(|p| p.is_file())
    }

    fn ensure_loaded(&mut self, data_dir: Option<&Path>) {
        if self.catalog.is_some() {
            return;
        }
        let Some(path) = Self::resolve_tablets_mods_path(data_dir) else {
            self.catalog_error = Some(
                "Could not locate data/tablets/mods.json — launch with --data-dir pointing to the app data folder."
                    .to_string(),
            );
            return;
        };
        match TabletCatalog::load(&path) {
            Ok(cat) => {
                let mixed = compile_mixed_tablet_jackpot_regex(&cat);
                let mut all_presets = Vec::with_capacity(TABLET_CRAFT_KIND_ORDER.len());
                for &kind in TABLET_CRAFT_KIND_ORDER {
                    let preset = default_tablet_craft_preset(kind);
                    let prefs: Vec<String> =
                        preset.prefix_stats.iter().map(|s| (*s).to_string()).collect();
                    let roll_sufs: Vec<String> = preset
                        .roll_suffix_stats
                        .iter()
                        .map(|s| (*s).to_string())
                        .collect();
                    let jack_sufs: Vec<String> = preset
                        .jackpot_suffix_stats
                        .iter()
                        .map(|s| (*s).to_string())
                        .collect();
                    let roll = compile_tablet_craft_regex(
                        &cat,
                        kind,
                        &prefs,
                        &roll_sufs,
                        false,
                        MAX_STASH_REGEX_LEN,
                    );
                    let combo = compile_tablet_craft_regex(
                        &cat,
                        kind,
                        &prefs,
                        &jack_sufs,
                        true,
                        MAX_STASH_REGEX_LEN,
                    );
                    all_presets.push((
                        kind.to_string(),
                        preset.summary.to_string(),
                        roll,
                        combo,
                    ));
                }
                self.cached_mixed = Some(mixed);
                self.cached_all_presets = all_presets;
                self.catalog_loaded_from = Some(path);
                self.catalog_error = None;
                self.catalog = Some(cat);
                self.live_dirty = true;
            }
            Err(e) => {
                self.catalog_error = Some(format!("Failed to load {}: {e}", path.display()));
            }
        }
    }

    fn toggle_prefix(&mut self, kind: &str, stat: &str) {
        let set = self.selected_prefixes.entry(kind.to_string()).or_default();
        if !set.remove(stat) {
            set.insert(stat.to_string());
        }
        self.live_dirty = true;
    }

    fn toggle_suffix(&mut self, kind: &str, stat: &str) {
        let set = self.selected_suffixes.entry(kind.to_string()).or_default();
        if !set.remove(stat) {
            set.insert(stat.to_string());
        }
        self.live_dirty = true;
    }

    fn select_kind(&mut self, kind: String) {
        if self.selected_kind != kind {
            self.selected_kind = kind;
            self.live_dirty = true;
        }
    }

    fn ensure_live_compiled(&mut self) {
        if !self.live_dirty {
            return;
        }
        let Some(cat) = self.catalog.as_ref() else {
            return;
        };
        let mods = cat.mods_for_kind(&self.selected_kind);
        let pref_set = self
            .selected_prefixes
            .get(&self.selected_kind)
            .cloned()
            .unwrap_or_default();
        let suf_set = self
            .selected_suffixes
            .get(&self.selected_kind)
            .cloned()
            .unwrap_or_default();
        let pref_list: Vec<String> = mods
            .iter()
            .filter(|m| m.is_prefix && pref_set.contains(&m.stat))
            .map(|m| m.stat.clone())
            .collect();
        let suf_list: Vec<String> = mods
            .iter()
            .filter(|m| !m.is_prefix && suf_set.contains(&m.stat))
            .map(|m| m.stat.clone())
            .collect();
        self.cached_live_out = compile_tablet_craft_regex(
            cat,
            &self.selected_kind,
            &pref_list,
            &suf_list,
            self.high_rolls_only,
            MAX_STASH_REGEX_LEN,
        );
        self.cached_live_mods = mods;
        self.live_dirty = false;
    }
}

fn short_kind_label(kind: &str) -> &str {
    kind.strip_suffix(" Tablet").unwrap_or(kind)
}

fn format_mod_label(m: &TabletModInfo, high_rolls_only: bool) -> String {
    let base = match (m.min, m.max) {
        (Some(lo), Some(hi)) if lo == hi => m.text.replace('#', &lo.to_string()),
        (Some(lo), Some(hi)) => m.text.replace('#', &format!("({lo}-{hi})")),
        _ => m.text.clone(),
    };
    if high_rolls_only && let Some(floor) = tablet_mod_high_roll_floor(&m.stat) {
        format!("{base}  [>={floor}]")
    } else {
        base
    }
}

struct RegexBoxSpec<'a> {
    id_prefix: &'a str,
    title: &'a str,
    subtitle: &'a str,
    regex_str: &'a str,
    len: usize,
    fp: usize,
    copy_label: &'a str,
    toast_label: &'a str,
}

fn render_regex_box(spec: RegexBoxSpec<'_>, cx: &mut Context<LedgerApp>) -> Div {
    let RegexBoxSpec {
        id_prefix,
        title,
        subtitle,
        regex_str,
        len,
        fp,
        copy_label,
        toast_label,
    } = spec;
    let ok_len = len <= MAX_STASH_REGEX_LEN;
    let ok_fp = fp == 0;
    let len_color = if ok_len { GREEN } else { RED };
    let fp_color = if ok_fp { GREEN } else { RED };
    let copy_val = regex_str.to_string();
    let toast_msg = format!("Copied {toast_label} ({len}/{MAX_STASH_REGEX_LEN} chars)");
    let has_regex = !regex_str.is_empty();

    poe_card()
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
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(card_heading(title))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(MUTED))
                                .child(subtitle.to_string()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(status_pill(
                            &format!("{len}/{MAX_STASH_REGEX_LEN}"),
                            Some(len_color),
                            len_color,
                            if ok_len { 0x0b1f12 } else { 0x240c0c },
                            if ok_len { 0x1d4d2c } else { 0x5c1f1f },
                        ))
                        .child(status_pill(
                            if ok_fp { "0 FP" } else { "FP!" },
                            Some(fp_color),
                            fp_color,
                            if ok_fp { 0x0b1f12 } else { 0x240c0c },
                            if ok_fp { 0x1d4d2c } else { 0x5c1f1f },
                        ))
                        .when(has_regex, |d| {
                            d.child(
                                poe_primary_btn(
                                    SharedString::from(format!("copy-{id_prefix}")),
                                    copy_label,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy_val.clone(),
                                        ));
                                        this.show_toast(toast_msg.clone(), GREEN);
                                        cx.notify();
                                    },
                                )),
                            )
                        }),
                ),
        )
        .child(
            div()
                .bg(rgb(RECESS_BG))
                .border_1()
                .border_color(if ok_len && ok_fp {
                    rgb(BORDER)
                } else {
                    rgb(RED)
                })
                .rounded(px(4.0))
                .px(px(12.0))
                .py(px(9.0))
                .font_family("Consolas")
                .text_size(px(12.0))
                .text_color(if has_regex { rgb(GOLD_HI) } else { rgb(DIM) })
                .child(if has_regex {
                    regex_str.to_string()
                } else {
                    "(Select at least one mod below to compile a regex)".to_string()
                }),
        )
}

/// Render the native GPUI **Tablets** crafting regexes tab.
pub(crate) fn render_tablets_tab(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let data_dir = app.data_dir.clone();
    app.tablets_ui.ensure_loaded(data_dir.as_deref());

    if let Some(ref err) = app.tablets_ui.catalog_error {
        return div().flex().flex_col().gap(px(14.0)).child(
            poe_card()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(card_heading("Precursor Tablet Crafting Regexes"))
                .child(div().text_size(px(12.5)).text_color(rgb(RED)).child(err.clone())),
        );
    }

    let selected_kind = app.tablets_ui.selected_kind.clone();
    let high_rolls_only = app.tablets_ui.high_rolls_only;
    let preset = default_tablet_craft_preset(&selected_kind);

    app.tablets_ui.ensure_live_compiled();
    let (kind_mods, live_out, mixed_out, all_presets) = {
        if app.tablets_ui.catalog.is_none() {
            return div();
        }
        (
            app.tablets_ui.cached_live_mods.clone(),
            app.tablets_ui.cached_live_out.clone(),
            app.tablets_ui.cached_mixed.clone().unwrap_or_default(),
            app.tablets_ui.cached_all_presets.clone(),
        )
    };

    let pref_selected = app
        .tablets_ui
        .selected_prefixes
        .get(&selected_kind)
        .cloned()
        .unwrap_or_default();
    let suf_selected = app
        .tablets_ui
        .selected_suffixes
        .get(&selected_kind)
        .cloned()
        .unwrap_or_default();

    // 1. Universal Mixed Quad-Tab Hero Card
    let mixed_card = render_regex_box(
        RegexBoxSpec {
            id_prefix: "mixed-all8",
            title: "Universal Mixed Quad-Tab Regex (All 8 Tablet Types)",
            subtitle: "Space-separated AND: lights up only tablets with a top juice prefix AND a top chase suffix across all 8 kinds.",
            regex_str: &mixed_out.combo_regex,
            len: mixed_out.combo_len,
            fp: mixed_out.combo_fp,
            copy_label: "Copy Mixed Regex",
            toast_label: "Mixed All-8 Tablet Combo",
        },
        cx,
    );

    // 2. Tablet Kind Selector Bar + Mode Controls
    let mut kind_pills = div().flex().flex_wrap().items_center().gap(px(6.0));
    for &kind in TABLET_CRAFT_KIND_ORDER {
        let active = kind == selected_kind;
        let kind_owned = kind.to_string();
        let short_lbl = short_kind_label(kind).to_string();
        let icon_el = app.icon_raw(kind, 18.0);
        let pill = div()
            .id(SharedString::from(format!("tablet-kind-{short_lbl}")))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(4.0))
            .border_1()
            .bg(if active { rgb(GOLD_DARK) } else { rgb(CARD_2) })
            .border_color(if active {
                rgb(GOLD)
            } else {
                rgb(BORDER)
            })
            .text_size(px(12.5))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(if active { rgb(GOLD_HI) } else { rgb(TEXT_SOFT) })
            .hover(|s| s.border_color(rgb(BORDER_HI)).text_color(rgb(GOLD_HI)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tablets_ui.select_kind(kind_owned.clone());
                cx.notify();
            }))
            .child(icon_el)
            .child(short_lbl);
        kind_pills = kind_pills.child(pill);
    }

    let kind_for_reset = selected_kind.clone();
    let kind_for_high = selected_kind.clone();
    let kind_for_any = selected_kind.clone();
    let selector_card = poe_card()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(app.icon_raw(&selected_kind, 24.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(card_heading(&format!(
                                    "{selected_kind} — Live Crafting Regex Builder"
                                )))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(rgb(GOLD))
                                        .child(preset.summary.to_string()),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            poe_seg()
                                .child(
                                    seg_btn("tablet-mode-high", "High Rolls", high_rolls_only)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.tablets_ui.high_rolls_only {
                                                this.tablets_ui.high_rolls_only = true;
                                                this.tablets_ui
                                                    .reset_kind_to_default(&kind_for_high);
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    seg_btn("tablet-mode-any", "Any Roll (Broad)", !high_rolls_only)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.tablets_ui.high_rolls_only {
                                                this.tablets_ui.high_rolls_only = false;
                                                this.tablets_ui
                                                    .reset_kind_to_default(&kind_for_any);
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                        .child(
                            poe_btn("tablet-reset-optimal")
                                .child("Reset Optimal")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.tablets_ui.reset_kind_to_default(&kind_for_reset);
                                    this.show_toast("Reset to optimal PoE2 1.0.1 defaults", GOLD);
                                    cx.notify();
                                })),
                        ),
                ),
        )
        .child(kind_pills);

    // 3. Step 1 (Roll/Stop OR) & Step 2 (Multi-Div Combo AND) Cards
    let step1_sub = format!(
        "Paste while rolling {}s ({} selected suffixes). Pull out highlighted hits; 3-to-1 Reforge or Chaos everything dark.",
        short_kind_label(&selected_kind),
        live_out.suffix_count
    );
    let step1_toast = format!("{} Roll Regex", short_kind_label(&selected_kind));
    let step1_card = render_regex_box(
        RegexBoxSpec {
            id_prefix: "step1-roll",
            title: "Step 1 — Roll / Stop (Suffix OR)",
            subtitle: &step1_sub,
            regex_str: &live_out.roll_regex,
            len: live_out.roll_len,
            fp: live_out.roll_fp,
            copy_label: "Copy Roll Regex",
            toast_label: &step1_toast,
        },
        cx,
    );

    let step2_sub = format!(
        "Highlights finished {}s hitting BOTH a selected juice prefix ({}) AND a selected chase suffix ({}).",
        short_kind_label(&selected_kind),
        live_out.prefix_count,
        live_out.suffix_count
    );
    let step2_toast = format!("{} Combo Regex", short_kind_label(&selected_kind));
    let step2_card = render_regex_box(
        RegexBoxSpec {
            id_prefix: "step2-combo",
            title: "Step 2 — Multi-Div Combo (Prefix AND Suffix)",
            subtitle: &step2_sub,
            regex_str: &live_out.combo_regex,
            len: live_out.combo_len,
            fp: live_out.combo_fp,
            copy_label: "Copy Combo Regex",
            toast_label: &step2_toast,
        },
        cx,
    );

    // 4. Interactive 2-Column Mod Checklist (Prefixes left, Mechanic + Generic Suffixes right)
    let mut prefix_col = div().flex().flex_col().gap(px(5.0)).flex_1().min_w(px(320.0));
    prefix_col = prefix_col.child(
        div()
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(GOLD))
            .pb(px(4.0))
            .child(format!(
                "GENERIC PREFIXES ({} selected) — click to toggle",
                pref_selected.len()
            )),
    );

    let mut suffix_col = div().flex().flex_col().gap(px(5.0)).flex_1().min_w(px(320.0));
    suffix_col = suffix_col.child(
        div()
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(GOLD))
            .pb(px(4.0))
            .child(format!(
                "{} & GENERIC SUFFIXES ({} selected) — click to toggle",
                short_kind_label(&selected_kind).to_ascii_uppercase(),
                suf_selected.len()
            )),
    );

    // Sort suffixes so mechanic-specific suffixes appear first above generic suffixes
    let mut prefixes: Vec<&TabletModInfo> = kind_mods.iter().filter(|m| m.is_prefix).collect();
    prefixes.sort_by(|a, b| a.text.cmp(&b.text));
    let mut suffixes: Vec<&TabletModInfo> = kind_mods.iter().filter(|m| !m.is_prefix).collect();
    suffixes.sort_by(|a, b| {
        b.tablet
            .is_some()
            .cmp(&a.tablet.is_some())
            .then_with(|| a.text.cmp(&b.text))
    });

    for (idx, m) in prefixes.iter().enumerate() {
        let on = pref_selected.contains(&m.stat);
        let stat_owned = m.stat.clone();
        let kind_owned = selected_kind.clone();
        let lbl = format_mod_label(m, high_rolls_only);
        let row = div()
            .id(SharedString::from(format!("tpref-{idx}")))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(9.0))
            .py(px(5.0))
            .rounded(px(4.0))
            .border_1()
            .bg(if on { rgba(0xc8aa6e1c) } else { rgb(RECESS_BG) })
            .border_color(if on { rgb(GOLD) } else { rgb(BORDER) })
            .hover(|s| s.border_color(rgb(BORDER_HI)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tablets_ui.toggle_prefix(&kind_owned, &stat_owned);
                cx.notify();
            }))
            .child(
                div()
                    .w(px(14.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(if on { rgb(GREEN) } else { rgb(DIM) })
                    .child(if on { "✓" } else { "○" }),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(if on { rgb(TEXT) } else { rgb(MUTED) })
                    .child(lbl),
            );
        prefix_col = prefix_col.child(row);
    }

    for (idx, m) in suffixes.iter().enumerate() {
        let on = suf_selected.contains(&m.stat);
        let is_mech = m.tablet.is_some();
        let stat_owned = m.stat.clone();
        let kind_owned = selected_kind.clone();
        let lbl = format_mod_label(m, high_rolls_only);
        let row = div()
            .id(SharedString::from(format!("tsuf-{idx}")))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(9.0))
            .py(px(5.0))
            .rounded(px(4.0))
            .border_1()
            .bg(if on {
                rgba(0xc8aa6e1c)
            } else if is_mech {
                rgba(0x7ab8e80d)
            } else {
                rgb(RECESS_BG)
            })
            .border_color(if on {
                rgb(GOLD)
            } else if is_mech {
                rgba(0x7ab8e840)
            } else {
                rgb(BORDER)
            })
            .hover(|s| s.border_color(rgb(BORDER_HI)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tablets_ui.toggle_suffix(&kind_owned, &stat_owned);
                cx.notify();
            }))
            .child(
                div()
                    .w(px(14.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(if on { rgb(GREEN) } else { rgb(DIM) })
                    .child(if on { "✓" } else { "○" }),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.0))
                    .text_color(if on {
                        rgb(TEXT)
                    } else if is_mech {
                        rgb(TEXT_SOFT)
                    } else {
                        rgb(MUTED)
                    })
                    .child(lbl),
            )
            .when(is_mech, |d| {
                d.child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(AMBER))
                        .child(short_kind_label(&selected_kind).to_ascii_uppercase()),
                )
            });
        suffix_col = suffix_col.child(row);
    }

    let customizer_card = poe_card()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(card_heading(&format!(
            "Customize {} Mod Pool (Live 0-FP Recompile)",
            selected_kind
        )))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(14.0))
                .child(prefix_col)
                .child(suffix_col),
        );

    // 5. All-8 Quick-Copy Cheat Sheet Card
    let mut sheet_rows = div().flex().flex_col().gap(px(6.0));
    for (idx, (kind, summary, roll_out, combo_out)) in all_presets.iter().enumerate() {
        let short_lbl = short_kind_label(kind).to_string();
        let roll_str = roll_out.roll_regex.clone();
        let combo_str = combo_out.combo_regex.clone();
        let roll_toast = format!("Copied {short_lbl} Roll Regex ({}/250)", roll_out.roll_len);
        let combo_toast = format!(
            "Copied {short_lbl} High-Roll Combo ({}/250)",
            combo_out.combo_len
        );
        let kind_select = kind.clone();
        let is_active = *kind == selected_kind;

        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(4.0))
            .border_1()
            .bg(if is_active {
                rgba(0xc8aa6e14)
            } else {
                rgb(RECESS_BG)
            })
            .border_color(if is_active {
                rgb(GOLD)
            } else {
                rgb(BORDER)
            })
            .child(
                div()
                    .id(SharedString::from(format!("quick-sel-{idx}")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tablets_ui.select_kind(kind_select.clone());
                        cx.notify();
                    }))
                    .child(app.icon_raw(kind, 20.0))
                    .child(
                        div()
                            .w(px(110.0))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child(short_lbl.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(MUTED))
                            .child(summary.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        poe_btn(SharedString::from(format!("quick-roll-{idx}")))
                            .child(format!("Copy Roll ({}c)", roll_out.roll_len))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(roll_str.clone()));
                                this.show_toast(roll_toast.clone(), GREEN);
                                cx.notify();
                            })),
                    )
                    .child(
                        poe_primary_btn(
                            SharedString::from(format!("quick-combo-{idx}")),
                            &format!("Copy Combo ({}c)", combo_out.combo_len),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(combo_str.clone()));
                            this.show_toast(combo_toast.clone(), GREEN);
                            cx.notify();
                        })),
                    ),
            );
        sheet_rows = sheet_rows.child(row);
    }

    let cheat_sheet_card = poe_card()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(card_heading(
            "All 8 Precursor Tablets — Instant 1-Click Copy Sheet",
        ))
        .child(sheet_rows);

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(mixed_card)
        .child(selector_card)
        .child(step1_card)
        .child(step2_card)
        .child(customizer_card)
        .child(cheat_sheet_card)
}
