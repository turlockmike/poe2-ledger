//! Native GPUI "Item Filter" visual rule builder, live HUD badge preview, and interactive item tester.

use super::*;
use poe2_core::item_filter::{
    AffixSideFilter, DefenseFilter, FilterIcon, ItemFilterRule, ItemRarity, ModCategory,
    ModCondition, SAMPLE_ES_MAGIC_HELM, TriState, built_in_filter_presets, diagnose_rule,
    parse_clipboard_for_filter,
};

const QUICK_ITEM_CLASSES: &[&str] = &[
    "Helmet",
    "Body Armour",
    "Boots",
    "Gloves",
    "Shield",
    "Focus",
    "Buckler",
    "Ring",
    "Amulet",
    "Belt",
    "Wand",
    "Bow",
    "Crossbow",
    "Warstaff",
    "Spear",
    "One Hand Mace",
    "Two Hand Mace",
    "Sceptre",
    "Staff",
    "Quiver",
    "Jewel",
];

const QUICK_MOD_CATEGORIES: &[(ModCategory, &str)] = &[
    (ModCategory::AnyResistance, "Any Res"),
    (ModCategory::ElementalResistance, "Ele Res"),
    (ModCategory::FireResistance, "Fire"),
    (ModCategory::ColdResistance, "Cold"),
    (ModCategory::LightningResistance, "Light"),
    (ModCategory::ChaosResistance, "Chaos"),
    (ModCategory::AnyDefence, "Any Def"),
    (ModCategory::EnergyShield, "ES"),
    (ModCategory::Armour, "Armour"),
    (ModCategory::Evasion, "Evasion"),
    (ModCategory::Life, "Life"),
    (ModCategory::Mana, "Mana"),
    (ModCategory::Speed, "Speed"),
    (ModCategory::Attribute, "Attr"),
    (ModCategory::Critical, "Crit"),
    (ModCategory::Caster, "Caster"),
    (ModCategory::Attack, "Attack"),
    (ModCategory::GemLevel, "+Gem"),
    (ModCategory::ItemRarity, "Rarity"),
    (ModCategory::Spirit, "Spirit"),
    (ModCategory::CustomText, "Custom"),
];

const FILTER_COLOR_SWATCHES: &[(&str, &str)] = &[
    ("#38bdf8", "#091826"), // Ice Cyan
    ("#f59e0b", "#201507"), // PoE Gold
    ("#22c55e", "#091e12"), // Emerald
    ("#a855f7", "#180d24"), // Breach Violet
    ("#ff4fd8", "#240a1e"), // Mirror Pink
    ("#ef4444", "#240c0c"), // Vaal Red
    ("#fb923c", "#241307"), // Solar Orange
    ("#f8fafc", "#14161a"), // Pure White
];

const SAMPLE_NON_MATCH_AR_ES_HELM: &str = "\
Item Class: Helmets
Rarity: Magic
Unassailable Greathelm of Haast
--------
Armour: 142 (augmented)
Energy Shield: 64 (augmented)
--------
Item Level: 81
--------
95% increased Armour and Energy Shield
+43% to Cold Resistance";

impl LedgerApp {
    fn push_item_filters(
        &mut self,
        mut cfg: ItemFilterConfig,
        toast_msg: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        cfg.normalize();
        self.snap.item_filters = cfg.clone();
        if let Ok(mut guard) = self.snap_shared.lock() {
            guard.item_filters = cfg.clone();
        }
        self.last_fp = SnapshotFingerprint::from_snap(&self.snap);
        let _ = self.cmd_tx.send(WebCmd::UpdateItemFilters(cfg));
        if let Some(m) = toast_msg {
            self.show_toast(m, GOLD);
        }
        cx.notify();
    }

    fn mutate_selected_rule(
        &mut self,
        f: impl FnOnce(&mut ItemFilterRule),
        toast_msg: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let mut cfg = self.snap.item_filters.clone();
        if let Some(rule) = cfg.rules.get_mut(self.selected_filter_idx) {
            f(rule);
            self.push_item_filters(cfg, toast_msg, cx);
        }
    }

    fn run_filter_test(&mut self, raw: String, cx: &mut Context<Self>) {
        self.filter_test_parsed = parse_clipboard_for_filter(&raw, &self.filter_db);
        self.filter_test_raw = raw;
        cx.notify();
    }

    fn handle_filter_text_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.filter_input_target else {
            return;
        };
        let ks = &ev.keystroke;
        let mut cfg = self.snap.item_filters.clone();
        let Some(rule) = cfg.rules.get_mut(self.selected_filter_idx) else {
            return;
        };
        let field: &mut String = match target {
            FilterTextTarget::RuleName => &mut rule.name,
            FilterTextTarget::BadgeLabel => &mut rule.style.label_text,
            FilterTextTarget::BaseFilter => &mut rule.base_name_contains,
            FilterTextTarget::CustomMod(ci) => {
                if let Some(c) = rule.mod_conditions.get_mut(ci) {
                    &mut c.custom_text
                } else {
                    return;
                }
            }
        };

        let mut changed = false;
        if ks.modifiers.control && ks.key.eq_ignore_ascii_case("a") {
            field.clear();
            changed = true;
        } else if ks.modifiers.control && ks.key.eq_ignore_ascii_case("v") {
            if let Some(txt) = cx.read_from_clipboard().and_then(|c| c.text()) {
                field.push_str(txt.trim());
                changed = true;
            }
        } else {
            match ks.key.as_str() {
                "backspace" => {
                    if ks.modifiers.control {
                        field.clear();
                    } else {
                        field.pop();
                    }
                    changed = true;
                }
                "escape" | "enter" => {
                    self.filter_input_target = None;
                    window.blur();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                _ => {
                    if !ks.modifiers.control
                        && !ks.modifiers.alt
                        && let Some(ch) = ks.key_char.as_deref()
                        && !ch.chars().any(|c| c.is_control())
                    {
                        field.push_str(ch);
                        changed = true;
                    }
                }
            }
        }

        if changed {
            self.push_item_filters(cfg, None, cx);
            cx.stop_propagation();
        }
    }

    pub(super) fn render_item_filter_tab(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let cfg = self.snap.item_filters.clone();
        if !cfg.rules.is_empty() && self.selected_filter_idx >= cfg.rules.len() {
            self.selected_filter_idx = cfg.rules.len() - 1;
        }
        let sel_idx = self.selected_filter_idx;
        let db_bases = self.filter_db.bases.len();
        let db_mods: usize = self.filter_db.mod_groups.values().map(Vec::len).sum();
        let active_count = cfg.rules.iter().filter(|r| r.enabled).count();

        // Top master toolbar
        let toolbar = poe_card()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .id("filter-master-toggle")
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let mut next = this.snap.item_filters.clone();
                                next.enabled = !next.enabled;
                                let msg = if next.enabled {
                                    "Item Filter Overlay enabled"
                                } else {
                                    "Item Filter Overlay paused"
                                };
                                this.push_item_filters(next, Some(msg), cx);
                            }))
                            .child(poe_toggle_switch(cfg.enabled))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(TEXT))
                                            .child(if cfg.enabled {
                                                "Item Filter Overlay: ACTIVE"
                                            } else {
                                                "Item Filter Overlay: PAUSED"
                                            }),
                                    )
                                    .child(div().text_size(px(11.0)).text_color(rgb(MUTED)).child(
                                        format!(
                                            "{active_count}/{} rules active · PoE2 {} DB ({db_bases} bases, {db_mods} mod tiers)",
                                            cfg.rules.len(),
                                            if self.filter_db.patch.is_empty() {
                                                "0.5.5"
                                            } else {
                                                &self.filter_db.patch
                                            }
                                        ),
                                    )),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        poe_primary_btn("filter-add-rule", "+ New Rule").on_click(cx.listener(
                            |this, _, _, cx| {
                                let mut next = this.snap.item_filters.clone();
                                let n = next.rules.len() + 1;
                                let mut r = ItemFilterRule {
                                    id: format!("custom-rule-{n}"),
                                    name: format!("Custom Filter #{n}"),
                                    ..Default::default()
                                };
                                r.style.label_text = format!("MATCH #{n}");
                                next.rules.push(r);
                                this.selected_filter_idx = next.rules.len() - 1;
                                this.push_item_filters(next, Some("Added new filter rule"), cx);
                            },
                        )),
                    )
                    .child(
                        poe_btn("filter-clear-pins")
                            .child("Clear Slot Pins")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let _ = this.cmd_tx.send(WebCmd::ClearFilterPins);
                                this.show_toast("Cleared HUD slot pins", GOLD);
                                cx.notify();
                            })),
                    )
                    .child(
                        poe_btn("filter-reset-presets")
                            .child("Load Presets")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let mut next = this.snap.item_filters.clone();
                                next.rules = built_in_filter_presets();
                                next.enabled = true;
                                this.selected_filter_idx = 0;
                                this.push_item_filters(
                                    next,
                                    Some("Loaded PoE2 starter filter presets"),
                                    cx,
                                );
                            })),
                    ),
            );

        // Left Column: Priority-ordered Rules List
        let rules_sidebar = poe_card()
            .w(px(330.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(card_heading("Filter Rules"))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(DIM))
                            .child("Top match wins"),
                    ),
            )
            .children(cfg.rules.iter().enumerate().map(|(idx, rule)| {
                let is_sel = idx == sel_idx;
                let accent = parse_hex_u32(&rule.style.color);
                let total_rules = cfg.rules.len();
                let summary = summarize_rule_short(rule);
                let glyph = rule.style.icon.glyph();

                div()
                    .id(("filter-rule-row", idx))
                    .p(px(10.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .bg(if is_sel { rgb(0x211b13) } else { rgb(0x100e0b) })
                    .border_1()
                    .border_color(if is_sel { rgb(GOLD) } else { rgb(0x2a2219) })
                    .hover(|s| s.border_color(rgb(BORDER_HI)))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_filter_idx = idx;
                        this.filter_input_target = None;
                        cx.notify();
                    }))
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
                                    .gap(px(7.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .w(px(22.0))
                                            .h(px(22.0))
                                            .rounded(px(4.0))
                                            .bg(rgb(parse_hex_u32(&rule.style.bg_color)))
                                            .border_1()
                                            .border_color(rgb(accent))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(12.0))
                                            .text_color(rgb(accent))
                                            .child(if glyph.is_empty() { "•" } else { glyph }),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if rule.enabled {
                                                rgb(TEXT)
                                            } else {
                                                rgb(DIM)
                                            })
                                            .child(rule.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("filter-rule-toggle", idx))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let mut next = this.snap.item_filters.clone();
                                        if let Some(r) = next.rules.get_mut(idx) {
                                            r.enabled = !r.enabled;
                                        }
                                        this.push_item_filters(next, None, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(poe_toggle_switch(rule.enabled)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(MUTED))
                            .child(summary),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt(px(2.0))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(accent))
                                    .child(format!("Badge: {}", rule.style.label_text)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .when(idx > 0, |d| {
                                        d.child(
                                            tiny_icon_btn(("fr-up", idx), "▲").on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    let mut next = this.snap.item_filters.clone();
                                                    if idx > 0 && idx < next.rules.len() {
                                                        next.rules.swap(idx, idx - 1);
                                                        this.selected_filter_idx = idx - 1;
                                                        this.push_item_filters(next, None, cx);
                                                    }
                                                    cx.stop_propagation();
                                                }),
                                            ),
                                        )
                                    })
                                    .when(idx + 1 < total_rules, |d| {
                                        d.child(
                                            tiny_icon_btn(("fr-dn", idx), "▼").on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    let mut next = this.snap.item_filters.clone();
                                                    if idx + 1 < next.rules.len() {
                                                        next.rules.swap(idx, idx + 1);
                                                        this.selected_filter_idx = idx + 1;
                                                        this.push_item_filters(next, None, cx);
                                                    }
                                                    cx.stop_propagation();
                                                }),
                                            ),
                                        )
                                    })
                                    .child(tiny_icon_btn(("fr-dup", idx), "⧉").on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            let mut next = this.snap.item_filters.clone();
                                            if let Some(mut copy) = next.rules.get(idx).cloned() {
                                                copy.id =
                                                    format!("{}-copy-{}", copy.id, next.rules.len() + 1);
                                                copy.name = format!("{} (Copy)", copy.name);
                                                next.rules.insert(idx + 1, copy);
                                                this.selected_filter_idx = idx + 1;
                                                this.push_item_filters(
                                                    next,
                                                    Some("Duplicated filter rule"),
                                                    cx,
                                                );
                                            }
                                            cx.stop_propagation();
                                        }),
                                    ))
                                    .child(tiny_icon_btn(("fr-del", idx), "×").on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            let mut next = this.snap.item_filters.clone();
                                            if idx < next.rules.len() {
                                                next.rules.remove(idx);
                                                if this.selected_filter_idx >= next.rules.len()
                                                    && !next.rules.is_empty()
                                                {
                                                    this.selected_filter_idx = next.rules.len() - 1;
                                                }
                                                this.push_item_filters(
                                                    next,
                                                    Some("Removed filter rule"),
                                                    cx,
                                                );
                                            }
                                            cx.stop_propagation();
                                        }),
                                    )),
                            ),
                    )
            }));

        // Right Column: Selected Rule Editor + Live Tester
        let right_col = if let Some(rule) = cfg.rules.get(sel_idx).cloned() {
            self.render_selected_rule_editor(&rule, window, cx)
        } else {
            poe_card()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .py(px(48.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(rgb(MUTED))
                        .child("No filter rules yet. Click '+ New Rule' or 'Load Presets' above."),
                )
        };

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .track_focus(&self.filter_input_focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.handle_filter_text_key(ev, window, cx);
            }))
            .child(toolbar)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(14.0))
                    .child(rules_sidebar)
                    .child(right_col),
            )
    }

    fn render_selected_rule_editor(
        &mut self,
        rule: &ItemFilterRule,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let accent = parse_hex_u32(&rule.style.color);
        let bg_hex = parse_hex_u32(&rule.style.bg_color);
        let focus_active = self.filter_input_focus.is_focused(window);
        let glyph = rule.style.icon.glyph();
        let preview_title = if glyph.is_empty() {
            rule.style.label_text.clone()
        } else {
            format!("{glyph} {}", rule.style.label_text)
        };

        // --- Card 1: Live Overlay Preview & Visual Style ---
        let visual_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(card_heading("1. Overlay Icon, Text & Visual Style"))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(MUTED))
                            .child("Changes auto-save to HUD live"),
                    ),
            )
            // Live Direct2D preview mockup
            .child(
                div()
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(5.0))
                    .bg(rgb(0x090807))
                    .border_1()
                    .border_color(rgb(0x282118))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(14.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(rgb(DIM))
                                    .child("TOOLTIP BANNER PREVIEW"),
                            )
                            .child(
                                div()
                                    .px(px(12.0))
                                    .py(px(7.0))
                                    .rounded(px(6.0))
                                    .bg(rgb(bg_hex))
                                    .border_2()
                                    .border_color(rgb(accent))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .when(rule.style.icon == FilterIcon::Divine, |d| {
                                                d.child(self.div_icon(
                                                    (rule.style.font_size as f32).clamp(12.0, 22.0),
                                                ))
                                            })
                                            .child(
                                                div()
                                                    .text_size(px(
                                                        (rule.style.font_size as f32)
                                                            .clamp(11.0, 24.0),
                                                    ))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(accent))
                                                    .child(if rule.style.icon == FilterIcon::Divine {
                                                        rule.style.label_text.clone()
                                                    } else {
                                                        preview_title.clone()
                                                    }),
                                            ),
                                    )
                                    .when(rule.style.show_matched_mods, |d| {
                                        d.child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(rgb(TEXT))
                                                .child("T1 +43% Cold  ·  T2 86% ES"),
                                        )
                                    }),
                            ),
                    )
                    .when(rule.style.pin_on_slot, |d| {
                        let short_pin: String = rule.style.label_text.chars().take(12).collect();
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(rgb(DIM))
                                        .child("SLOT PIN PREVIEW"),
                                )
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(4.0))
                                        .bg(rgb(bg_hex))
                                        .border_1()
                                        .border_color(rgb(accent))
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(accent))
                                        .child(if glyph.is_empty() {
                                            short_pin
                                        } else {
                                            format!("{glyph} {short_pin}")
                                        }),
                                ),
                        )
                    }),
            )
            // Rule Name & Custom Overlay Text inputs
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(self.render_filter_text_input(
                        "fr-in-name",
                        "Rule Name",
                        &rule.name,
                        FilterTextTarget::RuleName,
                        focus_active && self.filter_input_target == Some(FilterTextTarget::RuleName),
                        cx,
                    ))
                    .child(self.render_filter_text_input(
                        "fr-in-badge",
                        "Overlay Text (shown over item)",
                        &rule.style.label_text,
                        FilterTextTarget::BadgeLabel,
                        focus_active
                            && self.filter_input_target == Some(FilterTextTarget::BadgeLabel),
                        cx,
                    )),
            )
            // Icon selector
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(field_label("Overlay Icon"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(5.0))
                            .children(FilterIcon::ALL.iter().enumerate().map(|(i, &ic)| {
                                let active = rule.style.icon == ic;
                                let label = if ic.glyph().is_empty() {
                                    ic.label().to_string()
                                } else {
                                    format!("{} {}", ic.glyph(), ic.label())
                                };
                                seg_btn(("fr-icon", i), &label, active).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.mutate_selected_rule(
                                            |r| r.style.icon = ic,
                                            None,
                                            cx,
                                        );
                                    },
                                ))
                            })),
                    ),
            )
            // Color swatches + Font size + Visual toggles
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(field_label("Color:"))
                            .children(FILTER_COLOR_SWATCHES.iter().enumerate().map(
                                |(i, &(fg, bg))| {
                                    let active = rule.style.color.eq_ignore_ascii_case(fg);
                                    let c = parse_hex_u32(fg);
                                    div()
                                        .id(("fr-col", i))
                                        .size(px(22.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .bg(rgb(c))
                                        .border_2()
                                        .border_color(if active {
                                            rgb(0xffffff)
                                        } else {
                                            rgb(0x1f1912)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_selected_rule(
                                                |r| {
                                                    r.style.color = fg.into();
                                                    r.style.bg_color = bg.into();
                                                },
                                                None,
                                                cx,
                                            );
                                        }))
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(field_label("Size:"))
                            .child(tiny_icon_btn("fr-fs-dec", "−").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.mutate_selected_rule(
                                        |r| r.style.font_size = r.style.font_size.saturating_sub(1).max(11),
                                        None,
                                        cx,
                                    );
                                },
                            )))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child(format!("{}px", rule.style.font_size)),
                            )
                            .child(tiny_icon_btn("fr-fs-inc", "+").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.mutate_selected_rule(
                                        |r| r.style.font_size = (r.style.font_size + 1).min(26),
                                        None,
                                        cx,
                                    );
                                },
                            )))
                            .child(
                                seg_btn(
                                    "fr-show-mods",
                                    "Show Matched Tiers",
                                    rule.style.show_matched_mods,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mutate_selected_rule(
                                        |r| r.style.show_matched_mods = !r.style.show_matched_mods,
                                        None,
                                        cx,
                                    );
                                })),
                            )
                            .child(
                                seg_btn("fr-pin-slot", "Pin on Item Slot", rule.style.pin_on_slot)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mutate_selected_rule(
                                            |r| r.style.pin_on_slot = !r.style.pin_on_slot,
                                            None,
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            );

        // --- Card 2: Item Base, Rarity & Defenses ---
        let base_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(card_heading("2. Item Rarity, Class & Defenses"))
            // Rarity
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(field_label("Rarity:"))
                    .child(seg_btn("fr-rar-any", "Any", rule.rarities.is_empty()).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.mutate_selected_rule(|r| r.rarities.clear(), None, cx);
                        }),
                    ))
                    .children(
                        [
                            ItemRarity::Normal,
                            ItemRarity::Magic,
                            ItemRarity::Rare,
                            ItemRarity::Unique,
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, rar)| {
                            let active = rule.rarities.contains(&rar);
                            seg_btn(("fr-rar", i), rar.label(), active).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.mutate_selected_rule(
                                        |r| {
                                            if let Some(pos) =
                                                r.rarities.iter().position(|x| *x == rar)
                                            {
                                                r.rarities.remove(pos);
                                            } else {
                                                r.rarities.push(rar);
                                            }
                                        },
                                        None,
                                        cx,
                                    );
                                },
                            ))
                        }),
                    ),
            )
            // Item Classes
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(field_label("Item Class (click to toggle; empty = Any):"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(4.0))
                            .child(
                                seg_btn("fr-cls-any", "Any Class", rule.item_classes.is_empty())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mutate_selected_rule(
                                            |r| r.item_classes.clear(),
                                            None,
                                            cx,
                                        );
                                    })),
                            )
                            .children(QUICK_ITEM_CLASSES.iter().enumerate().map(|(i, &cls)| {
                                let active = rule
                                    .item_classes
                                    .iter()
                                    .any(|c| c.eq_ignore_ascii_case(cls));
                                seg_btn(("fr-cls", i), cls, active).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.mutate_selected_rule(
                                            |r| {
                                                if let Some(pos) = r
                                                    .item_classes
                                                    .iter()
                                                    .position(|c| c.eq_ignore_ascii_case(cls))
                                                {
                                                    r.item_classes.remove(pos);
                                                } else {
                                                    r.item_classes.push(cls.to_string());
                                                }
                                            },
                                            None,
                                            cx,
                                        );
                                    },
                                ))
                            })),
                    ),
            )
            // Tri-state Defenses + 1-click Pure ES / Pure AR / Pure EV presets
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(field_label(
                                "Base Defenses (click pill: Any -> Must Have -> Exclude):",
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        seg_btn(
                                            "fr-def-pure-es",
                                            "Pure ES",
                                            rule.defenses == DefenseFilter::pure_es(),
                                        )
                                        .on_click(cx.listener(
                                            |this, _, _, cx| {
                                                this.mutate_selected_rule(
                                                    |r| r.defenses = DefenseFilter::pure_es(),
                                                    None,
                                                    cx,
                                                );
                                            },
                                        )),
                                    )
                                    .child(
                                        seg_btn(
                                            "fr-def-pure-ar",
                                            "Pure AR",
                                            rule.defenses == DefenseFilter::pure_armour(),
                                        )
                                        .on_click(cx.listener(
                                            |this, _, _, cx| {
                                                this.mutate_selected_rule(
                                                    |r| r.defenses = DefenseFilter::pure_armour(),
                                                    None,
                                                    cx,
                                                );
                                            },
                                        )),
                                    )
                                    .child(
                                        seg_btn(
                                            "fr-def-pure-ev",
                                            "Pure EV",
                                            rule.defenses == DefenseFilter::pure_evasion(),
                                        )
                                        .on_click(cx.listener(
                                            |this, _, _, cx| {
                                                this.mutate_selected_rule(
                                                    |r| r.defenses = DefenseFilter::pure_evasion(),
                                                    None,
                                                    cx,
                                                );
                                            },
                                        )),
                                    )
                                    .child(
                                        seg_btn(
                                            "fr-def-clear",
                                            "Any",
                                            rule.defenses.is_unconstrained(),
                                        )
                                        .on_click(cx.listener(
                                            |this, _, _, cx| {
                                                this.mutate_selected_rule(
                                                    |r| r.defenses = DefenseFilter::default(),
                                                    None,
                                                    cx,
                                                );
                                            },
                                        )),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                tristate_pill("fr-def-es", "Energy Shield", rule.defenses.energy_shield)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.mutate_selected_rule(
                                            |r| r.defenses.energy_shield = r.defenses.energy_shield.cycle(),
                                            None,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                tristate_pill("fr-def-ar", "Armour", rule.defenses.armour).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.mutate_selected_rule(
                                            |r| r.defenses.armour = r.defenses.armour.cycle(),
                                            None,
                                            cx,
                                        );
                                    }),
                                ),
                            )
                            .child(
                                tristate_pill("fr-def-ev", "Evasion", rule.defenses.evasion).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.mutate_selected_rule(
                                            |r| r.defenses.evasion = r.defenses.evasion.cycle(),
                                            None,
                                            cx,
                                        );
                                    }),
                                ),
                            )
                            .child(
                                tristate_pill("fr-def-wd", "Ward", rule.defenses.ward).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.mutate_selected_rule(
                                            |r| r.defenses.ward = r.defenses.ward.cycle(),
                                            None,
                                            cx,
                                        );
                                    }),
                                ),
                            ),
                    ),
            )
            // Base substring + Min iLvl + Corrupted
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(12.0))
                    .child(self.render_filter_text_input(
                        "fr-in-base",
                        "Base Name Contains (optional)",
                        &rule.base_name_contains,
                        FilterTextTarget::BaseFilter,
                        focus_active
                            && self.filter_input_target == Some(FilterTextTarget::BaseFilter),
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(field_label("Min iLvl:"))
                            .child(poe_seg().children(
                                [None, Some(65), Some(75), Some(78), Some(80), Some(81), Some(82)]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(i, v)| {
                                        let lbl = v
                                            .map(|n| format!("{n}+"))
                                            .unwrap_or_else(|| "Any".into());
                                        seg_btn(("fr-ilvl", i), &lbl, rule.min_ilvl == v).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.mutate_selected_rule(
                                                    |r| r.min_ilvl = v,
                                                    None,
                                                    cx,
                                                );
                                            }),
                                        )
                                    }),
                            )),
                    )
                    .child(
                        tristate_pill("fr-corrupt", "Corrupted", rule.corrupted).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.mutate_selected_rule(
                                    |r| r.corrupted = r.corrupted.cycle(),
                                    None,
                                    cx,
                                );
                            }),
                        ),
                    ),
            );

        // --- Card 3: Mod & Tier Conditions ---
        let conds_card = poe_card()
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
                    .child(card_heading("3. Mod & Tier Requirements"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(poe_seg().children(
                                [
                                    (None, "Match ALL"),
                                    (Some(1), "At least 1"),
                                    (Some(2), "At least 2"),
                                    (Some(3), "At least 3"),
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(i, (mode, lbl))| {
                                    seg_btn(
                                        ("fr-cmode", i),
                                        lbl,
                                        rule.min_conditions_matched == mode,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.mutate_selected_rule(
                                                |r| r.min_conditions_matched = mode,
                                                None,
                                                cx,
                                            );
                                        },
                                    ))
                                }),
                            ))
                            .child(poe_primary_btn("fr-add-cond", "+ Add Mod Rule").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.mutate_selected_rule(
                                        |r| r.mod_conditions.push(ModCondition::default()),
                                        None,
                                        cx,
                                    );
                                }),
                            )),
                    ),
            )
            .children(rule.mod_conditions.iter().enumerate().map(|(ci, cond)| {
                let custom_focused = focus_active
                    && self.filter_input_target == Some(FilterTextTarget::CustomMod(ci));
                div()
                    .id(("fr-cond-row", ci))
                    .p(px(10.0))
                    .rounded(px(5.0))
                    .bg(rgb(0x100e0b))
                    .border_1()
                    .border_color(rgb(0x2c241a))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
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
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(GOLD_HI))
                                            .child(format!("#{} {}", ci + 1, cond.category.label())),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.0))
                                    // Tier ceiling pills
                                    .child(poe_seg().children(
                                        [
                                            (Some(1u8), "T1"),
                                            (Some(2), "T1-T2"),
                                            (Some(3), "T1-T3"),
                                            (Some(4), "T1-T4"),
                                            (None, "Any Tier"),
                                        ]
                                        .into_iter()
                                        .enumerate()
                                        .map(|(ti, (tval, tlbl))| {
                                            seg_btn(
                                                ("fr-tier", ci * 10 + ti),
                                                tlbl,
                                                cond.max_tier == tval,
                                            )
                                            .on_click(cx.listener(
                                                move |this, _, _, cx| {
                                                    this.mutate_selected_rule(
                                                        |r| {
                                                            if let Some(c) =
                                                                r.mod_conditions.get_mut(ci)
                                                            {
                                                                c.max_tier = tval;
                                                            }
                                                        },
                                                        None,
                                                        cx,
                                                    );
                                                },
                                            ))
                                        }),
                                    ))
                                    // Prefix/Suffix side
                                    .child(poe_seg().children(
                                        [
                                            (AffixSideFilter::Any, "Any"),
                                            (AffixSideFilter::Prefix, "Prefix"),
                                            (AffixSideFilter::Suffix, "Suffix"),
                                        ]
                                        .into_iter()
                                        .enumerate()
                                        .map(|(si, (side, slbl))| {
                                            seg_btn(
                                                ("fr-side", ci * 10 + si),
                                                slbl,
                                                cond.side == side,
                                            )
                                            .on_click(cx.listener(
                                                move |this, _, _, cx| {
                                                    this.mutate_selected_rule(
                                                        |r| {
                                                            if let Some(c) =
                                                                r.mod_conditions.get_mut(ci)
                                                            {
                                                                c.side = side;
                                                            }
                                                        },
                                                        None,
                                                        cx,
                                                    );
                                                },
                                            ))
                                        }),
                                    ))
                                    // Min count (1x, 2x, 3x)
                                    .child(poe_seg().children(
                                        [1u8, 2, 3].into_iter().enumerate().map(|(ki, cnt)| {
                                            seg_btn(
                                                ("fr-cnt", ci * 10 + ki),
                                                &format!("{cnt}×"),
                                                cond.min_count == cnt,
                                            )
                                            .on_click(cx.listener(
                                                move |this, _, _, cx| {
                                                    this.mutate_selected_rule(
                                                        |r| {
                                                            if let Some(c) =
                                                                r.mod_conditions.get_mut(ci)
                                                            {
                                                                c.min_count = cnt;
                                                            }
                                                        },
                                                        None,
                                                        cx,
                                                    );
                                                },
                                            ))
                                        }),
                                    ))
                                    .child(tiny_icon_btn(("fr-cdel", ci), "×").on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.mutate_selected_rule(
                                                |r| {
                                                    if ci < r.mod_conditions.len() {
                                                        r.mod_conditions.remove(ci);
                                                    }
                                                },
                                                None,
                                                cx,
                                            );
                                        }),
                                    )),
                            ),
                    )
                    // Mod Category quick-pick strip
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(4.0))
                            .children(QUICK_MOD_CATEGORIES.iter().enumerate().map(
                                |(mi, (cat, clbl))| {
                                    let active = cond.category == *cat;
                                    let cat_clone = cat.clone();
                                    seg_btn(("fr-mcat", ci * 32 + mi), clbl, active).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            let next_cat = cat_clone.clone();
                                            this.mutate_selected_rule(
                                                |r| {
                                                    if let Some(c) = r.mod_conditions.get_mut(ci) {
                                                        c.category = next_cat;
                                                    }
                                                },
                                                None,
                                                cx,
                                            );
                                        }),
                                    )
                                },
                            )),
                    )
                    .when(cond.category == ModCategory::CustomText, |d| {
                        d.child(self.render_filter_text_input(
                            ("fr-in-cmod", ci),
                            "Custom mod text substring (case-insensitive)",
                            &cond.custom_text,
                            FilterTextTarget::CustomMod(ci),
                            custom_focused,
                            cx,
                        ))
                    })
            }));

        // --- Card 4: Live Item Rule Tester ---
        let test_result = self
            .filter_test_parsed
            .as_ref()
            .map(|parsed| (parsed.clone(), diagnose_rule(parsed, rule)));

        let tester_card = poe_card()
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
                    .child(card_heading("4. Test Rule Against an Item"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                poe_primary_btn("fr-test-paste", "Paste PoE2 Item (Ctrl+C)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(txt) =
                                            cx.read_from_clipboard().and_then(|c| c.text())
                                        {
                                            this.run_filter_test(txt, cx);
                                        } else {
                                            this.show_toast("Clipboard is empty", AMBER);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                poe_btn("fr-test-es-helm")
                                    .child("Test ES Magic Helm (Match)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.run_filter_test(SAMPLE_ES_MAGIC_HELM.to_string(), cx);
                                    })),
                            )
                            .child(
                                poe_btn("fr-test-ares-helm")
                                    .child("Test AR/ES Helm (Reject)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.run_filter_test(
                                            SAMPLE_NON_MATCH_AR_ES_HELM.to_string(),
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            )
            .child(if let Some((parsed, diag)) = test_result {
                let badge_col = if diag.matched { GREEN } else { RED };
                let def_desc = format!(
                    "{}{}{}{}",
                    if parsed.has_energy_shield { "ES " } else { "" },
                    if parsed.has_armour { "AR " } else { "" },
                    if parsed.has_evasion { "EV " } else { "" },
                    if parsed.has_ward { "Ward" } else { "" }
                );
                div()
                    .p(px(12.0))
                    .rounded(px(5.0))
                    .bg(rgb(0x0d0b09))
                    .border_1()
                    .border_color(rgb(badge_col))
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
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(TEXT))
                                    .child(format!(
                                        "{} · {} · {} ({})",
                                        parsed
                                            .rarity
                                            .map(ItemRarity::label)
                                            .unwrap_or("Unknown"),
                                        if parsed.base_name.is_empty() {
                                            &parsed.title
                                        } else {
                                            &parsed.base_name
                                        },
                                        parsed.item_class,
                                        if def_desc.trim().is_empty() {
                                            "No Defences"
                                        } else {
                                            def_desc.trim()
                                        }
                                    )),
                            )
                            .child(
                                div()
                                    .px(px(10.0))
                                    .py(px(3.0))
                                    .rounded(px(4.0))
                                    .bg(if diag.matched {
                                        rgba(0x22c55e28)
                                    } else {
                                        rgba(0xef444428)
                                    })
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(badge_col))
                                    .child(if diag.matched {
                                        format!("MATCH -> {}", rule.style.label_text)
                                    } else {
                                        "NO MATCH".into()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .children(parsed.mods.iter().map(|m| {
                                let tlabel = m
                                    .tier
                                    .map(|t| format!("T{t}"))
                                    .unwrap_or_else(|| "T?".into());
                                let side = m.side.as_deref().unwrap_or("-");
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(3.0))
                                            .bg(rgb(0x1f1a13))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(if m.tier == Some(1) {
                                                rgb(GOLD_HI)
                                            } else if m.tier == Some(2) {
                                                rgb(BLUE)
                                            } else {
                                                rgb(MUTED)
                                            })
                                            .child(format!("{tlabel} {side}")),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(rgb(TEXT_SOFT))
                                            .child(m.raw_text.clone()),
                                    )
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(badge_col))
                            .child(diag.reasons.join("  ·  ")),
                    )
            } else {
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .child(
                        "Click a sample button or copy any item in PoE2 (Ctrl+C) and click 'Paste PoE2 Item' to inspect resolved tiers and rule pass/fail.",
                    )
            });

        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(visual_card)
            .child(base_card)
            .child(conds_card)
            .child(tester_card)
    }

    fn render_filter_text_input(
        &self,
        id: impl Into<ElementId>,
        label: &str,
        value: &str,
        target: FilterTextTarget,
        is_focused: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let display = if value.is_empty() {
            if is_focused {
                "|".to_string()
            } else {
                "Click to edit…".to_string()
            }
        } else if is_focused {
            format!("{value}|")
        } else {
            value.to_string()
        };
        div()
            .flex_1()
            .min_w(px(210.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(field_label(label))
            .child(
                div()
                    .id(id)
                    .h(px(30.0))
                    .px(px(10.0))
                    .rounded(px(4.0))
                    .bg(rgb(RECESS_BG))
                    .border_1()
                    .border_color(rgb(if is_focused { GOLD } else { BORDER }))
                    .cursor_text()
                    .flex()
                    .items_center()
                    .text_size(px(12.0))
                    .text_color(if value.is_empty() && !is_focused {
                        rgb(DIM)
                    } else {
                        rgb(TEXT)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.filter_input_target = Some(target);
                            window.focus(&this.filter_input_focus);
                            cx.notify();
                        }),
                    )
                    .child(display),
            )
    }
}

fn field_label(text: &str) -> Div {
    div()
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED))
        .child(text.to_string())
}

fn tiny_icon_btn(id: impl Into<ElementId>, glyph: &str) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(3.0))
        .cursor_pointer()
        .bg(rgb(0x1b1713))
        .border_1()
        .border_color(rgb(BORDER))
        .text_size(px(11.0))
        .text_color(rgb(TEXT_SOFT))
        .hover(|s| s.border_color(rgb(GOLD)).text_color(rgb(GOLD_HI)))
        .child(SharedString::from(glyph.to_string()))
}

fn tristate_pill(id: impl Into<ElementId>, name: &str, state: TriState) -> Stateful<Div> {
    let (tag, col, bg, bdr) = match state {
        TriState::Any => ("Any", MUTED, 0x14120f, BORDER),
        TriState::Required => ("Must Have ✓", GREEN, 0x0d2113, 0x2a663b),
        TriState::Forbidden => ("Exclude ✕", RED, 0x241010, 0x7a2b2b),
    };
    div()
        .id(id)
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .bg(rgb(bg))
        .border_1()
        .border_color(rgb(bdr))
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(name.to_string()),
        )
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(col))
                .child(tag),
        )
}

fn summarize_rule_short(rule: &ItemFilterRule) -> String {
    let mut parts = Vec::new();
    if !rule.rarities.is_empty() {
        parts.push(
            rule.rarities
                .iter()
                .map(|r| r.label())
                .collect::<Vec<_>>()
                .join("/"),
        );
    }
    if !rule.item_classes.is_empty() {
        parts.push(rule.item_classes.join("/"));
    }
    if rule.defenses == DefenseFilter::pure_es() {
        parts.push("Pure ES".into());
    } else if rule.defenses == DefenseFilter::pure_armour() {
        parts.push("Pure AR".into());
    } else if rule.defenses == DefenseFilter::pure_evasion() {
        parts.push("Pure EV".into());
    }
    if !rule.mod_conditions.is_empty() {
        parts.push(format!("{} mod checks", rule.mod_conditions.len()));
    }
    if parts.is_empty() {
        "Matches any item".into()
    } else {
        parts.join(" · ")
    }
}
