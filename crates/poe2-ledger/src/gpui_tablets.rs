//! Native GPUI (`gpui 0.2.2`) Precursor Tablet Crafting Workflow & Regexes page for
//! `PoE2 Crafting Bench`.
//!
//! Implements the verified PoE2 1.0 (`Conquerors of Wraeclast`) 4-stage tablet crafting workflow:
//!   1. **Prep (`10 uses remaining`):** Arbiter + both 4-mod Atlas passives · `Transmute + Augment`
//!      Normal bases to 2-mod Magic (or buy cheaper 1-Prefix Magic Rituals).
//!   2. **Magic Check → `Regal + Exalt` hits:** Run Magic Pass(es); **STOP** on highlights
//!      (do NOT Alch hits!) and `Regal + Exalt` to 4 mods.
//!   3. **`Orb of Alchemy` misses → Sequential Rare Passes:** `Orb of Alchemy` wipes dark Magic
//!      tablets into 4 brand-new Rare mods (= **6 total mod rolls per base** for `< 2 ex`!), then
//!      click through the short `0`-FP sequential Rare passes (`Singles`, `S+S`, `P+P`, `P+S`).
//!   4. **Bricks & Finishing:** Stair-step dump tab for high-floor tablets (`Delirium`/`Abyss`/`Ritual`),
//!      `3:1 Reforge -> ID -> Exalt` for cheap `~1c` bricks, and **Divine Orb** `1–2` Ritual rerolls -> `3`.
//!
//! 100% data-driven from `data/tablets/mods.json` via [`TabletCatalog`] and Thompson-NFA verified
//! for **0 false positives** against PoE2's `VALUE(MIN-MAX)%` stash search strings!

#![cfg(windows)]

use crate::gpui_app::{
    AMBER, BLUE, BORDER, BORDER_HI, CARD_2, DIM, GOLD, GOLD_DARK, GOLD_HI, GREEN, LedgerApp, MUTED,
    RECESS_BG, RED, TEXT, TEXT_SOFT, card_heading, poe_btn, poe_card, poe_seg, seg_btn,
    status_pill,
};
use crate::gpui_primitives::poe_primary_btn;
use gpui::{ClipboardItem, Context, Div, FontWeight, SharedString, div, prelude::*, px, rgb, rgba};
use poe2_core::waystones::{
    TABLET_CRAFT_KIND_ORDER, TabletCatalog, TabletCraftPass, TabletCraftRegexOutput,
    TabletCraftWorkflow, TabletModInfo, compile_tablet_craft_regex, compile_tablet_craft_workflow,
    default_tablet_craft_preset, tablet_mod_high_roll_floor,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const MAX_STASH_REGEX_LEN: usize = 250;

/// Lazy-loaded `TabletCatalog`, compiled 4-stage workflows, pass completion checkmarks,
/// and collapsible custom mod-pool builder state.
pub(crate) struct TabletsUiState {
    catalog: Option<TabletCatalog>,
    catalog_loaded_from: Option<PathBuf>,
    catalog_error: Option<String>,
    selected_kind: String,
    completed_passes: HashSet<String>,
    customizer_open: bool,
    high_rolls_only: bool,
    selected_prefixes: HashMap<String, HashSet<String>>,
    selected_suffixes: HashMap<String, HashSet<String>>,
    live_dirty: bool,
    cached_live_mods: Vec<TabletModInfo>,
    cached_live_out: TabletCraftRegexOutput,
    cached_workflows: HashMap<String, TabletCraftWorkflow>,
}

impl Default for TabletsUiState {
    fn default() -> Self {
        let mut s = Self {
            catalog: None,
            catalog_loaded_from: None,
            catalog_error: None,
            selected_kind: "Ritual Tablet".to_string(),
            completed_passes: HashSet::new(),
            customizer_open: false,
            high_rolls_only: true,
            selected_prefixes: HashMap::new(),
            selected_suffixes: HashMap::new(),
            live_dirty: true,
            cached_live_mods: Vec::new(),
            cached_live_out: TabletCraftRegexOutput::default(),
            cached_workflows: HashMap::new(),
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
                let mut workflows = HashMap::with_capacity(TABLET_CRAFT_KIND_ORDER.len());
                for &kind in TABLET_CRAFT_KIND_ORDER {
                    workflows.insert(kind.to_string(), compile_tablet_craft_workflow(&cat, kind));
                }
                self.cached_workflows = workflows;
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
        if !self.live_dirty || !self.customizer_open {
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

fn tag_colors(tag: &str) -> (u32, u32, u32) {
    match tag {
        "REGAL+EX" => (BLUE, 0x0b1826, 0x1e4066),
        "SINGLE" => (GOLD_HI, 0x261d0f, 0x665236),
        "S+S" => (GREEN, 0x0b1f12, 0x1d4d2c),
        "P+P" | "P+S" => (AMBER, 0x24170a, 0x66411c),
        "CHAOS" => (RED, 0x240c0c, 0x5c1f1f),
        _ => (TEXT_SOFT, CARD_2, BORDER),
    }
}

fn render_step_tile(step_num: &str, title: &str, body: &str, accent: u32) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .flex_1()
        .min_w(px(210.0))
        .p(px(10.0))
        .rounded(px(4.0))
        .bg(rgb(RECESS_BG))
        .border_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(3.0))
                        .bg(rgb(GOLD_DARK))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(accent))
                        .child(step_num.to_string()),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEXT))
                        .child(title.to_string()),
                ),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(MUTED))
                .child(body.to_string()),
        )
}

fn render_pass_row(
    pass_key: String,
    pass: &TabletCraftPass,
    done: bool,
    cx: &mut Context<LedgerApp>,
) -> Div {
    let (fg, bg, brd) = tag_colors(&pass.tag);
    let ok_len = pass.len <= MAX_STASH_REGEX_LEN;
    let ok_fp = pass.fp == 0;
    let copy_rx = pass.regex.clone();
    let toast_msg = format!("Copied {} ({}/250 chars)", pass.label, pass.len);
    let key_copy = pass_key.clone();
    let key_toggle = pass_key.clone();

    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .p(px(10.0))
        .rounded(px(4.0))
        .border_1()
        .bg(if done { rgba(0x4df2730d) } else { rgb(RECESS_BG) })
        .border_color(if done {
            rgba(0x4df27355)
        } else {
            rgb(BORDER)
        })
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
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("pass-done-{pass_key}")))
                                .cursor_pointer()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(3.0))
                                .border_1()
                                .bg(if done { rgb(0x0b1f12) } else { rgb(CARD_2) })
                                .border_color(if done { rgb(GREEN) } else { rgb(BORDER) })
                                .text_size(px(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(if done { rgb(GREEN) } else { rgb(DIM) })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.tablets_ui.completed_passes.remove(&key_toggle) {
                                        this.tablets_ui
                                            .completed_passes
                                            .insert(key_toggle.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(if done { "✓" } else { "○" }),
                        )
                        .child(status_pill(&pass.tag, None, fg, bg, brd))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if done { rgb(MUTED) } else { rgb(TEXT) })
                                .child(pass.label.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(status_pill(
                            &format!("{}c", pass.len),
                            None,
                            if ok_len { GREEN } else { RED },
                            if ok_len { 0x0b1f12 } else { 0x240c0c },
                            if ok_len { 0x1d4d2c } else { 0x5c1f1f },
                        ))
                        .child(status_pill(
                            if ok_fp { "0 FP" } else { "FP!" },
                            None,
                            if ok_fp { GREEN } else { RED },
                            if ok_fp { 0x0b1f12 } else { 0x240c0c },
                            if ok_fp { 0x1d4d2c } else { 0x5c1f1f },
                        ))
                        .child(
                            poe_primary_btn(
                                SharedString::from(format!("copy-pass-{pass_key}")),
                                "Copy & Mark",
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_rx.clone()));
                                this.tablets_ui.completed_passes.insert(key_copy.clone());
                                this.show_toast(toast_msg.clone(), GREEN);
                                cx.notify();
                            })),
                        ),
                ),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(MUTED))
                .child(pass.why.clone()),
        )
        .child(
            div()
                .bg(rgb(0x090807))
                .border_1()
                .border_color(rgb(BORDER))
                .rounded(px(3.0))
                .px(px(10.0))
                .py(px(6.0))
                .font_family("Consolas")
                .text_size(px(12.0))
                .text_color(rgb(GOLD_HI))
                .child(pass.regex.clone()),
        )
}

/// Render the native GPUI **Tablets** crafting workflow & regexes tab.
pub(crate) fn render_tablets_tab(app: &mut LedgerApp, cx: &mut Context<LedgerApp>) -> Div {
    let data_dir = app.data_dir.clone();
    app.tablets_ui.ensure_loaded(data_dir.as_deref());

    if let Some(ref err) = app.tablets_ui.catalog_error {
        return div().flex().flex_col().gap(px(14.0)).child(
            poe_card()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(card_heading("Precursor Tablet Crafting"))
                .child(div().text_size(px(12.5)).text_color(rgb(RED)).child(err.clone())),
        );
    }

    let selected_kind = app.tablets_ui.selected_kind.clone();
    let Some(workflow) = app.tablets_ui.cached_workflows.get(&selected_kind).cloned() else {
        return div();
    };
    let completed = app.tablets_ui.completed_passes.clone();
    let customizer_open = app.tablets_ui.customizer_open;
    let high_rolls_only = app.tablets_ui.high_rolls_only;

    // 1. Canonical 4-Stage PoE2 1.0 Method Banner
    let method_card = poe_card()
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
                .child(card_heading("PoE2 1.0 Tablet Crafting Method (6 Mod Rolls per Base)"))
                .child(status_pill(
                    "Requires 4-Mod Atlas Passives + 10-Use Bases",
                    Some(GOLD),
                    GOLD_HI,
                    0x261d0f,
                    0x665236,
                )),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(render_step_tile(
                    "STEP 1",
                    "Transmute + Augment",
                    "Roll Normal tablets to 2-mod Magic (1P + 1S). On Ritual, 1-Prefix Magic bases save even more.",
                    GOLD_HI,
                ))
                .child(render_step_tile(
                    "STEP 2",
                    "Magic Pass -> Regal + Exalt",
                    "Paste Magic Pass(es). STOP on highlights (do NOT Alch hits!) -> Regal + Exalt to 4 mods.",
                    BLUE,
                ))
                .child(render_step_tile(
                    "STEP 3",
                    "Alch Misses -> Rare Passes",
                    "Slam Orb of Alchemy on every dark Magic tablet (wipes bad mods -> 4 brand-new Rare mods!). Click through Rare Passes 1..N.",
                    GREEN,
                ))
                .child(render_step_tile(
                    "STEP 4",
                    "Sell Bricks / 3:1 / Divine",
                    "Dump high-floor bricks (Delirium/Abyss/Ritual) instead of 3:1! Only 3:1 cheap ~1c bricks (-> ID -> Exalt). Divine 1–2 Ritual Rerolls -> 3.",
                    AMBER,
                )),
        );

    // 2. Tablet Kind Picker (Ranked #1..#8) + Strategy Notes
    let mut kind_pills = div().flex().flex_wrap().items_center().gap(px(6.0));
    for &kind in TABLET_CRAFT_KIND_ORDER {
        let active = kind == selected_kind;
        let kind_owned = kind.to_string();
        let short_lbl = short_kind_label(kind).to_string();
        let badge = app
            .tablets_ui
            .cached_workflows
            .get(kind)
            .map(|w| w.rank_badge.clone())
            .unwrap_or_default();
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
            .border_color(if active { rgb(GOLD) } else { rgb(BORDER) })
            .text_size(px(12.0))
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
            .child(short_lbl)
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(if active { rgb(GOLD) } else { rgb(DIM) })
                    .child(badge.split_whitespace().next().unwrap_or("").to_string()),
            );
        kind_pills = kind_pills.child(pill);
    }

    let kind_for_clear = selected_kind.clone();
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
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(app.icon_raw(&selected_kind, 24.0))
                        .child(card_heading(&format!(
                            "{}  ·  {}",
                            workflow.kind_name, workflow.rank_badge
                        ))),
                )
                .child(
                    poe_btn("reset-pass-checks")
                        .child("Reset Checkmarks")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let pfx = format!("{kind_for_clear}::");
                            this.tablets_ui
                                .completed_passes
                                .retain(|k| !k.starts_with(&pfx));
                            this.show_toast("Cleared pass checkmarks", GOLD);
                            cx.notify();
                        })),
                ),
        )
        .child(kind_pills)
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(GOLD_HI))
                .child(workflow.summary.clone()),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(10.0))
                .child(render_step_tile(
                    "BASES",
                    "What to Buy",
                    &workflow.base_tip,
                    GOLD,
                ))
                .child(render_step_tile(
                    "BRICKS",
                    "Dump vs. 3:1",
                    &workflow.brick_strategy,
                    AMBER,
                ))
                .child(render_step_tile(
                    "FINISH",
                    "Pricing & Divining",
                    &workflow.finish_tip,
                    GREEN,
                )),
        );

    // 3. Stage 2 — Magic Check Passes (BEFORE Alch!)
    let mut magic_rows = div().flex().flex_col().gap(px(8.0));
    for (idx, pass) in workflow.magic_passes.iter().enumerate() {
        let key = format!("{selected_kind}::magic::{idx}");
        let done = completed.contains(&key);
        magic_rows = magic_rows.child(render_pass_row(key, pass, done, cx));
    }
    let magic_card = poe_card()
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
                .child(card_heading(
                    "Stage 2 — Magic Check Passes (After Transmute + Augment)",
                ))
                .child(status_pill(
                    "Pull Hits -> Regal + Exalt · Alch Everything Dark!",
                    Some(BLUE),
                    BLUE,
                    0x0b1826,
                    0x1e4066,
                )),
        )
        .child(magic_rows);

    // 4. Stage 3 — Sequential Rare Check Passes (After Alch + Regal/Exalt!)
    let mut rare_rows = div().flex().flex_col().gap(px(8.0));
    for (idx, pass) in workflow.rare_passes.iter().enumerate() {
        let key = format!("{selected_kind}::rare::{idx}");
        let done = completed.contains(&key);
        rare_rows = rare_rows.child(render_pass_row(key, pass, done, cx));
    }
    if let Some(ref chaos_pass) = workflow.chaos_spam_pass {
        let key = format!("{selected_kind}::chaos::0");
        let done = completed.contains(&key);
        rare_rows = rare_rows.child(render_pass_row(key, chaos_pass, done, cx));
    }
    let rare_card = poe_card()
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
                .child(card_heading(&format!(
                    "Stage 3 — Sequential Rare Check Passes ({} passes, run in order)",
                    workflow.rare_passes.len()
                )))
                .child(status_pill(
                    "Matches PoE2 VALUE(MIN-MAX)% Ranges · 0 False Positives",
                    Some(GREEN),
                    GREEN,
                    0x0b1f12,
                    0x1d4d2c,
                )),
        )
        .child(rare_rows);

    // 5. Optional Custom Mod-Pool Regex Builder (Collapsed by default so workflow stays razor-clean)
    let mut custom_card = poe_card()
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
                .child(card_heading(&format!(
                    "Custom {} Mod-Pool Regex Builder (Optional)",
                    workflow.kind_name
                )))
                .child(
                    poe_btn("toggle-customizer")
                        .child(if customizer_open {
                            "Hide Custom Builder"
                        } else {
                            "Open Custom Builder"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.tablets_ui.customizer_open = !this.tablets_ui.customizer_open;
                            if this.tablets_ui.customizer_open {
                                this.tablets_ui.live_dirty = true;
                            }
                            cx.notify();
                        })),
                ),
        );

    if customizer_open {
        app.tablets_ui.ensure_live_compiled();
        let kind_mods = app.tablets_ui.cached_live_mods.clone();
        let live_out = app.tablets_ui.cached_live_out.clone();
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
        let kind_for_high = selected_kind.clone();
        let kind_for_any = selected_kind.clone();
        let kind_for_reset = selected_kind.clone();
        let roll_copy = live_out.roll_regex.clone();
        let combo_copy = live_out.combo_regex.clone();

        custom_card = custom_card
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        poe_seg()
                            .child(
                                seg_btn("cust-high", "High-Roll Floors", high_rolls_only)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.tablets_ui.high_rolls_only {
                                            this.tablets_ui.high_rolls_only = true;
                                            this.tablets_ui.reset_kind_to_default(&kind_for_high);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                seg_btn("cust-any", "Any Roll", !high_rolls_only).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if this.tablets_ui.high_rolls_only {
                                            this.tablets_ui.high_rolls_only = false;
                                            this.tablets_ui.reset_kind_to_default(&kind_for_any);
                                            cx.notify();
                                        }
                                    }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                poe_btn("cust-copy-or")
                                    .child(format!("Copy Suffix OR ({}c)", live_out.roll_len))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            roll_copy.clone(),
                                        ));
                                        this.show_toast("Copied custom Suffix OR regex", GREEN);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                poe_primary_btn(
                                    "cust-copy-and",
                                    &format!("Copy P AND S ({}c)", live_out.combo_len),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        combo_copy.clone(),
                                    ));
                                    this.show_toast("Copied custom Prefix AND Suffix regex", GREEN);
                                    cx.notify();
                                })),
                            )
                            .child(
                                poe_btn("cust-reset")
                                    .child("Reset")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.tablets_ui.reset_kind_to_default(&kind_for_reset);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .bg(rgb(RECESS_BG))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .rounded(px(4.0))
                    .px(px(10.0))
                    .py(px(7.0))
                    .font_family("Consolas")
                    .text_size(px(11.5))
                    .text_color(rgb(GOLD_HI))
                    .child(live_out.combo_regex.clone()),
            );

        let mut prefix_col = div().flex().flex_col().gap(px(4.0)).flex_1().min_w(px(300.0));
        let mut suffix_col = div().flex().flex_col().gap(px(4.0)).flex_1().min_w(px(300.0));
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
            prefix_col = prefix_col.child(
                div()
                    .id(SharedString::from(format!("tpref-{idx}")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(3.0))
                    .border_1()
                    .bg(if on { rgba(0xc8aa6e1c) } else { rgb(RECESS_BG) })
                    .border_color(if on { rgb(GOLD) } else { rgb(BORDER) })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tablets_ui.toggle_prefix(&kind_owned, &stat_owned);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(if on { rgb(GREEN) } else { rgb(DIM) })
                            .child(if on { "✓" } else { "○" }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(if on { rgb(TEXT) } else { rgb(MUTED) })
                            .child(format_mod_label(m, high_rolls_only)),
                    ),
            );
        }

        for (idx, m) in suffixes.iter().enumerate() {
            let on = suf_selected.contains(&m.stat);
            let is_mech = m.tablet.is_some();
            let stat_owned = m.stat.clone();
            let kind_owned = selected_kind.clone();
            suffix_col = suffix_col.child(
                div()
                    .id(SharedString::from(format!("tsuf-{idx}")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(3.0))
                    .border_1()
                    .bg(if on { rgba(0xc8aa6e1c) } else { rgb(RECESS_BG) })
                    .border_color(if on {
                        rgb(GOLD)
                    } else if is_mech {
                        rgba(0x7ab8e840)
                    } else {
                        rgb(BORDER)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tablets_ui.toggle_suffix(&kind_owned, &stat_owned);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(if on { rgb(GREEN) } else { rgb(DIM) })
                            .child(if on { "✓" } else { "○" }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(if on { rgb(TEXT) } else { rgb(MUTED) })
                            .child(format_mod_label(m, high_rolls_only)),
                    ),
            );
        }

        custom_card = custom_card.child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(12.0))
                .child(prefix_col)
                .child(suffix_col),
        );
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(method_card)
        .child(selector_card)
        .child(magic_card)
        .child(rare_card)
        .child(custom_card)
}
