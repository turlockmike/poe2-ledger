//! Native Rust GPUI (`gpui 0.2.2`) Companion UI for `poe2-ledger`.
//!
//! Renders all 5 Companion tabs directly on the GPU via DirectX with zero Chromium/WebView2
//! child processes, and pauses snapshot polling completely whenever the window is hidden
//! to the Windows System Tray.

#![cfg(windows)]

use crate::theme_presets::{
    COLOR_SWATCHES, add_tier, adjust_tier_threshold, build_theme_payload, built_in_presets,
    cycle_tier_label, fmt_compact_num, fmt_div, fmt_qty, parse_hex_u32, remove_tier,
};
use crate::web::{CompanionSnapshot, SettingsUpdatePayload, WebCmd};
use chrono::{Duration as ChronoDuration, Utc};
use gpui::{
    AnyElement, Context, Div, FontWeight, Image, ImageFormat, ObjectFit, SharedString, Stateful,
    Window, div, img, prelude::*, px, rgb, rgba,
};
use poe2_core::state::{HudTier, MAX_HUD_TIERS, PricedItemCount};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

// PoE2 obsidian-and-gold palette
const BG: u32 = 0x0c0b09;
const HEADER_BG: u32 = 0x12100d;
const CARD: u32 = 0x151310;
const CARD2: u32 = 0x1a1713;
const CARD3: u32 = 0x201c17;
const BORDER: u32 = 0x2c251c;
const BORDER_HI: u32 = 0x4a3d2b;
const GOLD: u32 = 0xc8aa6e;
const GOLD_HI: u32 = 0xe8d09a;
const GOLD_DARK: u32 = 0x282012;
const TEXT: u32 = 0xece6da;
const MUTED: u32 = 0x9b9282;
const DIM: u32 = 0x6f675a;
const GREEN: u32 = 0x4df273;
const GREEN_BG: u32 = 0x132619;
const RED: u32 = 0xe86868;
const RED_BG: u32 = 0x2b1414;
const BLUE: u32 = 0x64b5f6;

const TAB_BAR_COLORS: &[u32] = &[
    0xc8aa6e, 0x4df273, 0x5ec8ff, 0xf472ff, 0xff9138, 0x63e6be, 0xff5c8a, 0xfff078,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Stash,
    Theme,
    Diag,
    Runs,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StashViewMode {
    List,
    Stashes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StashSort {
    TotalDesc,
    UnitDesc,
    QtyDesc,
    NameAsc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChartRange {
    OneHour,
    Day,
    Week,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagImageMode {
    Hud,
    Raw,
}

struct SimSlot {
    name: &'static str,
    qty: u32,
    unit_div: f64,
}

const SIM_SLOTS: &[SimSlot] = &[
    SimSlot {
        name: "Regal Orb",
        qty: 12,
        unit_div: 0.0033,
    },
    SimSlot {
        name: "Exalted Orb",
        qty: 85,
        unit_div: 0.0053,
    },
    SimSlot {
        name: "Omen of Sinistral Annulment",
        qty: 1,
        unit_div: 2.55,
    },
    SimSlot {
        name: "Divine Orb",
        qty: 14,
        unit_div: 1.0,
    },
    SimSlot {
        name: "Omen of Dextral Erasure",
        qty: 2,
        unit_div: 45.25,
    },
    SimSlot {
        name: "Fracturing Orb",
        qty: 8,
        unit_div: 30.5,
    },
];

pub struct LedgerApp {
    snap_shared: Arc<Mutex<CompanionSnapshot>>,
    item_icons: Arc<HashMap<String, PathBuf>>,
    state_dir: PathBuf,
    cmd_tx: mpsc::Sender<WebCmd>,
    window_visible: Arc<AtomicBool>,

    snap: CompanionSnapshot,
    active_tab: ActiveTab,

    // Stash dashboard state
    stash_mode: StashViewMode,
    stash_sort: StashSort,
    chart_range: ChartRange,
    selected_tab_filter: Option<String>,
    selected_tier_filter: Option<usize>,
    muted_items: HashSet<String>,

    // Diagnostics tab state
    diag_mode: DiagImageMode,
    diag_loaded_key: (u64, DiagImageMode),
    diag_image: Option<Arc<Image>>,
    diag_json_summary: Vec<(String, String)>,

    // Map runs tab state
    expanded_run_id: Option<String>,

    // Background snapshot poller (idle when hidden to tray)
    _poll_task: gpui::Task<()>,
}

impl LedgerApp {
    pub fn new(
        snap_shared: Arc<Mutex<CompanionSnapshot>>,
        item_icons: Arc<HashMap<String, PathBuf>>,
        state_dir: PathBuf,
        cmd_tx: mpsc::Sender<WebCmd>,
        window_visible: Arc<AtomicBool>,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_snap = snap_shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        let poll_vis = Arc::clone(&window_visible);
        let poll_shared = Arc::clone(&snap_shared);
        let poll_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(750))
                    .await;
                if !poll_vis.load(Ordering::Acquire) {
                    if crate::desktop::is_companion_window_visible() {
                        poll_vis.store(true, Ordering::Release);
                    } else {
                        continue;
                    }
                }
                let latest = poll_shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let keep_going = this.update(cx, |app, cx| {
                    app.apply_snapshot(latest);
                    cx.notify();
                });
                if keep_going.is_err() {
                    break;
                }
            }
        });

        let mut app = Self {
            snap_shared,
            item_icons,
            state_dir,
            cmd_tx,
            window_visible,
            snap: initial_snap,
            active_tab: ActiveTab::Stash,
            stash_mode: StashViewMode::List,
            stash_sort: StashSort::TotalDesc,
            chart_range: ChartRange::Day,
            selected_tab_filter: None,
            selected_tier_filter: None,
            muted_items: HashSet::new(),
            diag_mode: DiagImageMode::Hud,
            diag_loaded_key: (u64::MAX, DiagImageMode::Hud),
            diag_image: None,
            diag_json_summary: Vec::new(),
            expanded_run_id: None,
            _poll_task: poll_task,
        };
        if app.window_visible.load(Ordering::Acquire) {
            app.reload_diag_assets_if_needed(false);
        }
        app
    }

    pub fn force_refresh(&mut self, cx: &mut Context<Self>) {
        let latest = self
            .snap_shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.apply_snapshot(latest);
        self.reload_diag_assets_if_needed(true);
        cx.notify();
    }

    fn apply_snapshot(&mut self, latest: CompanionSnapshot) {
        let diag_changed = latest.diag_seq != self.snap.diag_seq;
        self.snap = latest;
        if self.active_tab == ActiveTab::Diag || diag_changed {
            self.reload_diag_assets_if_needed(false);
        }
    }

    fn reload_diag_assets_if_needed(&mut self, force: bool) {
        let key = (self.snap.diag_seq, self.diag_mode);
        if !force && self.diag_loaded_key == key && self.diag_image.is_some() {
            return;
        }
        self.diag_loaded_key = key;
        let file_name = match self.diag_mode {
            DiagImageMode::Hud => "latest_hud.png",
            DiagImageMode::Raw => "latest.png",
        };
        let img_path = self.state_dir.join("diag").join(file_name);
        self.diag_image = std::fs::read(&img_path)
            .ok()
            .filter(|b| !b.is_empty())
            .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));

        self.diag_json_summary = read_diag_summary(&self.state_dir.join("diag").join("latest.json"));
    }

    fn push_theme(&mut self, tiers: Vec<HudTier>, unit_hint_min_div: f64, floor_div: f64, cx: &mut Context<Self>) {
        let payload = build_theme_payload(&tiers, unit_hint_min_div, floor_div);
        self.snap.theme = payload.theme.clone();
        self.snap.floor_div = payload.floor_div;
        if let Ok(mut guard) = self.snap_shared.lock() {
            guard.theme = payload.theme.clone();
            guard.floor_div = payload.floor_div;
        }
        let _ = self.cmd_tx.send(WebCmd::UpdateTheme(payload));
        cx.notify();
    }

    fn push_settings(&mut self, payload: SettingsUpdatePayload, cx: &mut Context<Self>) {
        let league_changed = self.snap.league != payload.league;
        self.snap.settings.league = Some(payload.league.clone());
        self.snap.settings.language = payload.language.clone();
        self.snap.settings.auto_stash = payload.auto_stash;
        self.snap.settings.auto_ritual = payload.auto_ritual;
        self.snap.settings.auto_map_runs = payload.auto_map_runs;
        self.snap.settings.enable_rare_check = payload.enable_rare_check;
        self.snap.settings.tooltip_cutout = payload.tooltip_cutout;
        self.snap.settings.trade_in_person = payload.trade_in_person;
        self.snap.settings.start_minimized = payload.start_minimized;
        self.snap.settings.glance_interval_seconds = payload.glance_interval_ms as f64 / 1000.0;
        self.snap.settings.auto_interval_seconds = payload.auto_interval_ms as f64 / 1000.0;
        self.snap.settings.price_refresh_minutes = payload.price_refresh_minutes;
        if league_changed {
            self.snap.league = payload.league.clone();
            self.snap.prices_refreshing = true;
            self.snap.prices_updated_at = None;
        }
        if let Ok(mut guard) = self.snap_shared.lock() {
            guard.settings = self.snap.settings.clone();
            if league_changed {
                guard.league = payload.league.clone();
                guard.prices_refreshing = true;
                guard.prices_updated_at = None;
            }
        }
        let _ = self.cmd_tx.send(WebCmd::UpdateSettings(payload));
        cx.notify();
    }

    fn current_settings_payload(&self) -> SettingsUpdatePayload {
        let s = &self.snap.settings;
        SettingsUpdatePayload {
            league: self.snap.league.clone(),
            language: s.language.clone(),
            auto_stash: s.auto_stash,
            auto_ritual: s.auto_ritual,
            auto_map_runs: s.auto_map_runs,
            enable_rare_check: s.enable_rare_check,
            tooltip_cutout: s.tooltip_cutout,
            trade_in_person: s.trade_in_person,
            start_minimized: s.start_minimized,
            glance_interval_ms: (s.glance_interval_seconds * 1000.0).round().clamp(40.0, 500.0) as u64,
            auto_interval_ms: (s.auto_interval_seconds * 1000.0).round().clamp(100.0, 2000.0) as u64,
            price_refresh_minutes: s.price_refresh_minutes.clamp(1, 60),
            pob2_exe: s.pob2_exe.clone(),
            pob2_build_xml: s.pob2_build_xml.clone(),
        }
    }

    fn icon_view(&self, item_name: &str, size_px: f32) -> AnyElement {
        if let Some(path) = self.item_icons.get(item_name)
            && path.is_file()
        {
            img(path.clone())
                .w(px(size_px))
                .h(px(size_px))
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else {
            div()
                .w(px(size_px))
                .h(px(size_px))
                .rounded_sm()
                .bg(rgb(CARD3))
                .border_1()
                .border_color(rgb(BORDER))
                .into_any_element()
        }
    }

    fn divine_icon(&self, size_px: f32) -> AnyElement {
        self.icon_view("Divine Orb", size_px)
    }

    fn render_header(&self, cx: &mut Context<Self>) -> Div {
        let poe_live = self.snap.poe_attached;
        let hud_on = self.snap.hud_enabled;
        let zone_label = self
            .snap
            .current_zone
            .clone()
            .unwrap_or_else(|| if poe_live { "PoE2 Attached".into() } else { "Waiting for PoE2".into() });
        let rate_label = if self.snap.ex_per_div > 0.0 {
            format!("1d = {:.0} ex", self.snap.ex_per_div)
        } else {
            "Loading prices…".into()
        };

        let status_dot_color = if poe_live && hud_on {
            GREEN
        } else if poe_live {
            GOLD
        } else {
            DIM
        };

        let top_bar = div()
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .py_2()
            .bg(rgb(HEADER_BG))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(self.divine_icon(24.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(GOLD_HI))
                                    .child("POE2-LEDGER"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(div().size(px(7.0)).rounded_full().bg(rgb(status_dot_color)))
                                    .child(div().text_xs().text_color(rgb(MUTED)).child(zone_label)),
                            ),
                    )
                    .child(pill_badge(&self.snap.league, GOLD_DARK, GOLD_HI, BORDER_HI))
                    .child(pill_badge(&rate_label, CARD2, TEXT, BORDER)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        action_btn(
                            "hdr-hud-toggle",
                            if hud_on { "HUD: ON" } else { "HUD: OFF" },
                            if hud_on { GREEN_BG } else { RED_BG },
                            if hud_on { GREEN } else { RED },
                            if hud_on { GREEN } else { RED },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.snap.hud_enabled = !this.snap.hud_enabled;
                            if let Ok(mut g) = this.snap_shared.lock() {
                                g.hud_enabled = this.snap.hud_enabled;
                            }
                            let _ = this.cmd_tx.send(WebCmd::ToggleHud);
                            cx.notify();
                        })),
                    )
                    .child(
                        action_btn(
                            "hdr-refresh",
                            if self.snap.prices_refreshing {
                                "Refreshing…"
                            } else {
                                "Refresh Prices"
                            },
                            CARD2,
                            TEXT,
                            BORDER_HI,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.snap.prices_refreshing = true;
                            let _ = this.cmd_tx.send(WebCmd::RefreshPrices);
                            cx.notify();
                        })),
                    )
                    .child(
                        action_btn("hdr-shot", "Screenshot", CARD2, GOLD_HI, BORDER_HI).on_click(
                            cx.listener(|this, _, _, cx| {
                                let _ = this.cmd_tx.send(WebCmd::TakeScreenshot);
                                this.active_tab = ActiveTab::Diag;
                                cx.notify();
                            }),
                        ),
                    ),
            );

        let tabs = [
            (ActiveTab::Stash, "Stash Dashboard"),
            (ActiveTab::Theme, "HUD Colors & Thresholds"),
            (ActiveTab::Diag, "Screenshots & Diag"),
            (ActiveTab::Runs, "Map Runs"),
            (ActiveTab::Settings, "Settings"),
        ];

        let nav_bar = div()
            .flex()
            .items_center()
            .gap_1()
            .px_4()
            .py_1()
            .bg(rgb(HEADER_BG))
            .border_b_1()
            .border_color(rgb(BORDER))
            .children(tabs.into_iter().enumerate().map(|(i, (tab, label))| {
                let active = self.active_tab == tab;
                div()
                    .id(("nav-tab", i))
                    .px_3()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(if active {
                        FontWeight::BOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .bg(rgb(if active { GOLD_DARK } else { HEADER_BG }))
                    .border_1()
                    .border_color(rgb(if active { GOLD } else { HEADER_BG }))
                    .text_color(rgb(if active { GOLD_HI } else { MUTED }))
                    .hover(|s| s.text_color(rgb(TEXT)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_tab = tab;
                        if tab == ActiveTab::Diag {
                            this.reload_diag_assets_if_needed(true);
                        }
                        cx.notify();
                    }))
                    .child(label)
            }));

        div().flex().flex_col().child(top_bar).child(nav_bar)
    }

    // ------------------------------------------------------------------------- Tab 1: Stash Dashboard

    fn render_stash_tab(&self, cx: &mut Context<Self>) -> Div {
        let tiers = self.snap.theme.effective_tiers();
        let mut tabs_sorted: Vec<(&String, &poe2_core::state::StashTabState)> =
            self.snap.state.stash.iter().collect();
        tabs_sorted.sort_by(|a, b| b.1.total_div.total_cmp(&a.1.total_div));

        // Compute unmuted total and flattened item rows
        let mut all_rows: Vec<(String, PricedItemCount)> = Vec::new();
        let mut tab_unmuted_totals: Vec<(String, f64, usize, u32)> = Vec::new();
        let mut grand_total_div = 0.0f64;
        let mut grand_item_count = 0usize;

        for (idx, (kind, tab_state)) in tabs_sorted.iter().enumerate() {
            let mut t_total = 0.0f64;
            let mut t_items = 0usize;
            for item in &tab_state.items {
                let muted = self.muted_items.contains(&item.name);
                if !muted {
                    t_total += item.total_div;
                    t_items += 1;
                }
                all_rows.push(((*kind).clone(), item.clone()));
            }
            grand_total_div += t_total;
            grand_item_count += t_items;
            let color = TAB_BAR_COLORS[idx % TAB_BAR_COLORS.len()];
            tab_unmuted_totals.push(((*kind).clone(), t_total, t_items, color));
        }

        let ex_equiv = if self.snap.ex_per_div > 0.0 {
            grand_total_div * self.snap.ex_per_div
        } else {
            0.0
        };

        // 1. Hero Wealth Card
        let hero = card_box()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(MUTED))
                            .child("STASH TOTAL NET WORTH"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(self.divine_icon(34.0))
                            .child(
                                div()
                                    .text_3xl()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(GOLD_HI))
                                    .child(format!("{} d", fmt_div(grand_total_div))),
                            )
                            .when(ex_equiv > 0.0, |d| {
                                d.child(
                                    div()
                                        .text_sm()
                                        .text_color(rgb(MUTED))
                                        .child(format!("≈ {:.0} ex", ex_equiv)),
                                )
                            }),
                    )
                    .child(div().text_xs().text_color(rgb(DIM)).child(format!(
                        "{} tabs scanned · {} priced stacks · {} catalog items priced",
                        tabs_sorted.len(),
                        grand_item_count,
                        self.snap.price_items
                    ))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .when(self.snap.state.inventory_total_div > 0.001, |d| {
                        d.child(kpi_mini(
                            "Inventory Bag",
                            format!("{} d", fmt_div(self.snap.state.inventory_total_div)),
                            TEXT,
                        ))
                    })
                    .child(kpi_mini(
                        "Session Div/hr",
                        format!("{} d/hr", fmt_div(self.snap.session_div_per_hr)),
                        if self.snap.session_div_per_hr > 0.0 {
                            GREEN
                        } else {
                            MUTED
                        },
                    ))
                    .child(kpi_mini(
                        "Map Runs",
                        self.snap.recent_runs.len().to_string(),
                        GOLD_HI,
                    )),
            );

        // 2. Stash Value Over Time + Value Breakdown by Tab side by side
        let history_card = self.render_history_card(cx);
        let breakdown_card = self.render_tab_breakdown_card(&tab_unmuted_totals, grand_total_div, cx);

        let mid_row = div()
            .flex()
            .gap_3()
            .child(history_card.flex_1())
            .child(breakdown_card.flex_1());

        // 3. Snapshot Details filter bar + table
        let mut filtered: Vec<(String, PricedItemCount)> = all_rows
            .into_iter()
            .filter(|(tab, item)| {
                if let Some(ref wanted_tab) = self.selected_tab_filter
                    && tab != wanted_tab
                {
                    return false;
                }
                if let Some(wanted_tier) = self.selected_tier_filter {
                    let ti = resolve_tier_index(&tiers, item.total_div);
                    if ti != wanted_tier {
                        return false;
                    }
                }
                true
            })
            .collect();

        match self.stash_sort {
            StashSort::TotalDesc => {
                filtered.sort_by(|a, b| b.1.total_div.total_cmp(&a.1.total_div));
            }
            StashSort::UnitDesc => {
                filtered.sort_by(|a, b| b.1.unit_div.total_cmp(&a.1.unit_div));
            }
            StashSort::QtyDesc => {
                filtered.sort_by_key(|b| std::cmp::Reverse(b.1.count));
            }
            StashSort::NameAsc => {
                filtered.sort_by(|a, b| a.1.name.cmp(&b.1.name));
            }
        }

        let filters_bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(toggle_pill(
                        "mode-list",
                        "LIST",
                        self.stash_mode == StashViewMode::List,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stash_mode = StashViewMode::List;
                        cx.notify();
                    })))
                    .child(toggle_pill(
                        "mode-stashes",
                        "STASHES",
                        self.stash_mode == StashViewMode::Stashes,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stash_mode = StashViewMode::Stashes;
                        cx.notify();
                    })))
                    .child(div().w(px(8.0)))
                    .child(
                        toggle_pill(
                            "tab-filter-all",
                            "All Tabs",
                            self.selected_tab_filter.is_none(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.selected_tab_filter = None;
                            cx.notify();
                        })),
                    )
                    .children(tab_unmuted_totals.iter().enumerate().map(|(i, (kind, _, _, _))| {
                        let active = self.selected_tab_filter.as_deref() == Some(kind.as_str());
                        let k_owned = kind.clone();
                        toggle_pill(("tab-flt", i), kind, active).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.selected_tab_filter = if this.selected_tab_filter.as_deref()
                                    == Some(k_owned.as_str())
                                {
                                    None
                                } else {
                                    Some(k_owned.clone())
                                };
                                cx.notify();
                            },
                        ))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        toggle_pill("tier-flt-all", "All Tiers", self.selected_tier_filter.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.selected_tier_filter = None;
                                cx.notify();
                            })),
                    )
                    .children(tiers.iter().enumerate().map(|(i, tier)| {
                        let active = self.selected_tier_filter == Some(i);
                        let col = parse_hex_u32(&tier.color);
                        div()
                            .id(("tier-flt", i))
                            .px_2()
                            .py(px(3.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .text_xs()
                            .bg(rgb(if active { CARD3 } else { CARD2 }))
                            .border_1()
                            .border_color(rgb(if active { col } else { BORDER }))
                            .text_color(rgb(col))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_tier_filter =
                                    if this.selected_tier_filter == Some(i) {
                                        None
                                    } else {
                                        Some(i)
                                    };
                                cx.notify();
                            }))
                            .child(tier.label.clone())
                    }))
                    .when(!self.muted_items.is_empty(), |d| {
                        let n = self.muted_items.len();
                        d.child(
                            action_btn(
                                "unmute-all",
                                &format!("Reset Muted ({n})"),
                                RED_BG,
                                RED,
                                RED,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.muted_items.clear();
                                cx.notify();
                            })),
                        )
                    }),
            );

        let sort_bar = div()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .py_1()
            .bg(rgb(CARD2))
            .rounded_sm()
            .border_1()
            .border_color(rgb(BORDER))
            .text_xs()
            .text_color(rgb(MUTED))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(sort_hdr("sort-name", "Item", self.stash_sort == StashSort::NameAsc)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.stash_sort = StashSort::NameAsc;
                            cx.notify();
                        }))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_6()
                    .child(sort_hdr("sort-qty", "Qty", self.stash_sort == StashSort::QtyDesc)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.stash_sort = StashSort::QtyDesc;
                            cx.notify();
                        })))
                    .child(sort_hdr("sort-unit", "Unit (d)", self.stash_sort == StashSort::UnitDesc)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.stash_sort = StashSort::UnitDesc;
                            cx.notify();
                        })))
                    .child(sort_hdr("sort-tot", "Total (d)", self.stash_sort == StashSort::TotalDesc)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.stash_sort = StashSort::TotalDesc;
                            cx.notify();
                        })))
                    .child(div().w(px(56.0)).text_color(rgb(DIM)).child("Mute")),
            );

        let rows_body = if filtered.is_empty() {
            div()
                .p_6()
                .flex()
                .justify_center()
                .text_sm()
                .text_color(rgb(MUTED))
                .child(if self.snap.state.stash.is_empty() {
                    "Open your Stash in Path of Exile 2 (Currency, Ritual, Essence, Fragments, etc.) to populate live wealth tracking."
                } else {
                    "No items match the current tab / tier filters."
                })
        } else if self.stash_mode == StashViewMode::List {
            div().flex().flex_col().gap_1().children(
                filtered
                    .iter()
                    .take(150)
                    .enumerate()
                    .map(|(i, (tab_kind, item))| self.render_item_row(i, tab_kind, item, &tiers, cx)),
            )
        } else {
            // Grouped by stash tab
            let mut groups: Vec<(String, Vec<PricedItemCount>)> = Vec::new();
            for (kind, _, _, _) in &tab_unmuted_totals {
                let items: Vec<PricedItemCount> = filtered
                    .iter()
                    .filter(|(k, _)| k == kind)
                    .map(|(_, it)| it.clone())
                    .collect();
                if !items.is_empty() {
                    groups.push((kind.clone(), items));
                }
            }
            let mut row_idx = 0usize;
            div()
                .flex()
                .flex_col()
                .gap_3()
                .children(groups.into_iter().map(|(kind, items)| {
                    let group_total: f64 = items
                        .iter()
                        .filter(|it| !self.muted_items.contains(&it.name))
                        .map(|it| it.total_div)
                        .sum();
                    let rendered: Vec<Div> = items
                        .iter()
                        .take(50)
                        .map(|it| {
                            let idx = row_idx;
                            row_idx += 1;
                            self.render_item_row(idx, &kind, it, &tiers, cx)
                        })
                        .collect();
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px_2()
                                .py_1()
                                .bg(rgb(GOLD_DARK))
                                .rounded_sm()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(GOLD_HI))
                                        .child(format!("{kind} ({} items)", items.len())),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(GOLD_HI))
                                        .child(format!("{} d", fmt_div(group_total))),
                                ),
                        )
                        .children(rendered)
                }))
        };

        let details_card = card_box()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title("SNAPSHOT DETAILS"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(DIM))
                            .child(format!("Showing {} rows", filtered.len().min(150))),
                    ),
            )
            .child(filters_bar)
            .child(sort_bar)
            .child(rows_body);

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(hero)
            .child(mid_row)
            .child(details_card)
    }

    fn render_history_card(&self, cx: &mut Context<Self>) -> Div {
        let now = Utc::now();
        let cutoff = match self.chart_range {
            ChartRange::OneHour => Some(now - ChronoDuration::hours(1)),
            ChartRange::Day => Some(now - ChronoDuration::hours(24)),
            ChartRange::Week => Some(now - ChronoDuration::days(7)),
            ChartRange::All => None,
        };
        let pts: Vec<f64> = self
            .snap
            .history
            .iter()
            .filter(|p| cutoff.is_none_or(|c| p.timestamp >= c))
            .map(|p| p.total_div)
            .collect();

        // Downsample to at most 40 clean vertical bars
        let bars = downsample_series(&pts, 40);
        let min_v = bars.iter().copied().fold(f64::INFINITY, f64::min);
        let max_v = bars.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let span = (max_v - min_v).max(0.01);
        let delta = if bars.len() >= 2 {
            bars[bars.len() - 1] - bars[0]
        } else {
            0.0
        };

        let range_btns = [
            (ChartRange::OneHour, "1H"),
            (ChartRange::Day, "24H"),
            (ChartRange::Week, "7D"),
            (ChartRange::All, "ALL"),
        ];

        card_box()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title("STASH VALUE OVER TIME"))
                    .child(div().flex().gap_1().children(range_btns.into_iter().enumerate().map(
                        |(i, (r, lbl))| {
                            toggle_pill(("rng", i), lbl, self.chart_range == r).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.chart_range = r;
                                    cx.notify();
                                }),
                            )
                        },
                    ))),
            )
            .child(if bars.is_empty() {
                div()
                    .h(px(110.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(DIM))
                    .child("History builds automatically as your stash updates.")
            } else {
                div()
                    .h(px(110.0))
                    .px_1()
                    .pt_2()
                    .pb_1()
                    .bg(rgb(CARD2))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .items_end()
                    .gap(px(2.0))
                    .children(bars.iter().enumerate().map(|(i, &val)| {
                        let frac = ((val - min_v) / span).clamp(0.08, 1.0) as f32;
                        let is_last = i + 1 == bars.len();
                        div()
                            .flex_1()
                            .h(px(10.0 + frac * 86.0))
                            .rounded_t_sm()
                            .bg(rgb(if is_last { GOLD_HI } else { GOLD }))
                    }))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(if bars.is_empty() {
                        "0 samples".to_string()
                    } else {
                        format!(
                            "Low {}d · High {}d · {} pts",
                            fmt_div(min_v),
                            fmt_div(max_v),
                            pts.len()
                        )
                    })
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if delta > 0.005 {
                                GREEN
                            } else if delta < -0.005 {
                                RED
                            } else {
                                MUTED
                            }))
                            .child(if bars.len() >= 2 {
                                format!(
                                    "{}{}d",
                                    if delta >= 0.0 { "+" } else { "" },
                                    fmt_div(delta)
                                )
                            } else {
                                "—".to_string()
                            }),
                    ),
            )
    }

    fn render_tab_breakdown_card(
        &self,
        tabs: &[(String, f64, usize, u32)],
        grand_total: f64,
        cx: &mut Context<Self>,
    ) -> Div {
        let denom = grand_total.max(0.0001);
        card_box()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title("VALUE BREAKDOWN BY TAB"))
            .child(if tabs.is_empty() {
                div()
                    .h(px(110.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(DIM))
                    .child("No stash tabs scanned yet.")
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        // Proportional stacked horizontal bar
                        div()
                            .h(px(14.0))
                            .w_full()
                            .rounded_sm()
                            .bg(rgb(CARD2))
                            .overflow_hidden()
                            .flex()
                            .children(tabs.iter().filter(|(_, v, _, _)| *v > 0.0).map(
                                |(_, val, _, color)| {
                                    let pct = ((val / denom) * 100.0).clamp(2.0, 100.0) as f32;
                                    div()
                                        .h_full()
                                        .flex_grow()
                                        .w(px(pct * 4.0))
                                        .bg(rgb(*color))
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .children(tabs.iter().enumerate().map(
                                |(i, (kind, val, count, color))| {
                                    let pct = (val / denom) * 100.0;
                                    let active =
                                        self.selected_tab_filter.as_deref() == Some(kind.as_str());
                                    let k_owned = kind.clone();
                                    div()
                                        .id(("brk-tab", i))
                                        .px_2()
                                        .py_1()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .bg(rgb(if active { GOLD_DARK } else { CARD2 }))
                                        .border_1()
                                        .border_color(rgb(if active { GOLD } else { BORDER }))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.selected_tab_filter =
                                                if this.selected_tab_filter.as_deref()
                                                    == Some(k_owned.as_str())
                                                {
                                                    None
                                                } else {
                                                    Some(k_owned.clone())
                                                };
                                            cx.notify();
                                        }))
                                        .child(div().size(px(8.0)).rounded_full().bg(rgb(*color)))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(TEXT))
                                                .child(kind.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(GOLD_HI))
                                                .child(format!("{}d", fmt_div(*val))),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(DIM))
                                                .child(format!("{:.0}% · {}", pct, count)),
                                        )
                                },
                            )),
                    )
            })
    }

    fn render_item_row(
        &self,
        idx: usize,
        tab_kind: &str,
        item: &PricedItemCount,
        tiers: &[HudTier],
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = self.muted_items.contains(&item.name);
        let tier_idx = resolve_tier_index(tiers, item.total_div);
        let tier_color = tiers
            .get(tier_idx)
            .map(|t| parse_hex_u32(&t.color))
            .unwrap_or(TEXT);
        let name_for_mute = item.name.clone();

        div()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .py_1()
            .rounded_sm()
            .bg(rgb(if idx.is_multiple_of(2) { CARD } else { CARD2 }))
            .border_1()
            .border_color(rgb(BORDER))
            .when(muted, |d| d.opacity(0.45))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(self.icon_view(&item.name, 22.0))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(TEXT))
                            .child(item.name.clone()),
                    )
                    .child(pill_badge(tab_kind, CARD3, MUTED, BORDER)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_6()
                    .child(
                        div()
                            .w(px(56.0))
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(format!("×{}", fmt_qty(item.count))),
                    )
                    .child(
                        div()
                            .w(px(72.0))
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(format!("{} d", fmt_div(item.unit_div))),
                    )
                    .child(
                        div()
                            .w(px(80.0))
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(tier_color))
                            .child(format!("{} d", fmt_div(item.total_div))),
                    )
                    .child(
                        div()
                            .id(("mute-btn", idx))
                            .w(px(56.0))
                            .px_2()
                            .py(px(2.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .text_xs()
                            .bg(rgb(if muted { RED_BG } else { CARD3 }))
                            .border_1()
                            .border_color(rgb(if muted { RED } else { BORDER }))
                            .text_color(rgb(if muted { RED } else { MUTED }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.muted_items.remove(&name_for_mute) {
                                    this.muted_items.insert(name_for_mute.clone());
                                }
                                cx.notify();
                            }))
                            .child(if muted { "Muted" } else { "Hide" }),
                    ),
            )
    }

    // ------------------------------------------------------------------------- Tab 2: HUD Colors & Thresholds

    fn render_theme_tab(&self, cx: &mut Context<Self>) -> Div {
        let tiers = self.snap.theme.effective_tiers();
        let floor_div = self.snap.floor_div;
        let unit_hint_min = self.snap.theme.unit_hint_min_div;
        let presets = built_in_presets();

        // 1. 10 Curated Theme Presets
        let presets_card = card_box()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title("10 CURATED HUD COLOR THEMES"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(DIM))
                            .child("Applies live to the in-game PoE2 overlay immediately"),
                    ),
            )
            .child(div().flex().flex_wrap().gap_2().children(
                presets.into_iter().enumerate().map(|(i, preset)| {
                    let is_active = tiers.len() == preset.tiers.len()
                        && tiers.iter().zip(&preset.tiers).all(|(a, b)| {
                            a.color.eq_ignore_ascii_case(&b.color)
                                && (a.min_div - b.min_div).abs() < 0.01
                        });
                    let p_tiers = preset.tiers.clone();
                    let p_unit = preset.unit_hint_min_div;
                    let p_floor = preset.floor_div;
                    div()
                        .id(("preset-card", i))
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(rgb(if is_active { GOLD_DARK } else { CARD2 }))
                        .border_1()
                        .border_color(rgb(if is_active { GOLD } else { BORDER }))
                        .hover(|s| s.border_color(rgb(GOLD)))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.push_theme(p_tiers.clone(), p_unit, p_floor, cx);
                        }))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(if is_active { GOLD_HI } else { TEXT }))
                                .child(preset.name),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .children(preset.tiers.iter().map(|t| {
                                    div()
                                        .size(px(10.0))
                                        .rounded_full()
                                        .bg(rgb(parse_hex_u32(&t.color)))
                                }))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(DIM))
                                        .child(format!("{} tiers", preset.tiers.len())),
                                ),
                        )
                }),
            ));

        // 2. Live 6-Slot Interactive Stash Slot Simulator
        let sim_card = card_box()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title("LIVE POE2 STASH SLOT SIMULATOR"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(DIM))
                            .child("Exact preview of stack colors, font sizes, unit hints, and floor filter"),
                    ),
            )
            .child(div().flex().flex_wrap().gap_3().children(SIM_SLOTS.iter().map(|slot| {
                let total = slot.unit_div * slot.qty as f64;
                let hidden = floor_div > 0.0 && total < floor_div;
                let ti = resolve_tier_index(&tiers, total);
                let tier = &tiers[ti];
                let col = parse_hex_u32(&tier.color);
                let show_unit = slot.qty > 1 && slot.unit_div >= unit_hint_min;

                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .relative()
                            .w(px(92.0))
                            .h(px(92.0))
                            .rounded_sm()
                            .bg(rgb(0x0b0a09))
                            .border_1()
                            .border_color(rgb(if hidden { BORDER } else { BORDER_HI }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(self.icon_view(slot.name, 54.0))
                            // Top-left GGG stack count
                            .when(slot.qty > 1, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(3.0))
                                        .left(px(5.0))
                                        .text_xs()
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(rgb(0xf2efe6))
                                        .child(slot.qty.to_string()),
                                )
                            })
                            // Top-right unit price hint
                            .when(show_unit && !hidden, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(3.0))
                                        .right(px(4.0))
                                        .text_xs()
                                        .text_color(rgb(MUTED))
                                        .child(format!("{}d", fmt_compact_num(slot.unit_div))),
                                )
                            })
                            // Bottom-left Divine icon + live tier-colored/sized total
                            .child(
                                div()
                                    .absolute()
                                    .bottom(px(3.0))
                                    .left(px(4.0))
                                    .right(px(4.0))
                                    .px_1()
                                    .rounded_sm()
                                    .bg(rgba(0x090806dd))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when(!hidden, |d| {
                                        d.child(self.divine_icon(13.0)).child(
                                            div()
                                                .text_size(px(tier.size.clamp(9.0, 20.0)))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(col))
                                                .child(fmt_compact_num(total)),
                                        )
                                    })
                                    .when(hidden, |d| {
                                        d.child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(DIM))
                                                .child("hidden"),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .max_w(px(94.0))
                            .truncate()
                            .child(slot.name),
                    )
                    .child(pill_badge(
                        if hidden {
                            "< floor"
                        } else {
                            tier.label.as_str()
                        },
                        CARD2,
                        if hidden { DIM } else { col },
                        if hidden { BORDER } else { col },
                    ))
            })));

        // 3. Dynamic 1–10 Threshold Editor
        let tiers_for_add = tiers.clone();
        let tier_editor = card_box()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title(&format!(
                        "PRICE THRESHOLDS ({} / {})",
                        tiers.len(),
                        MAX_HUD_TIERS
                    )))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .when(tiers.len() < MAX_HUD_TIERS, |d| {
                                let t_add = tiers_for_add.clone();
                                d.child(
                                    action_btn(
                                        "tier-add-btn",
                                        "+ Add Threshold",
                                        GOLD_DARK,
                                        GOLD_HI,
                                        GOLD,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let mut next = t_add.clone();
                                            if add_tier(&mut next) {
                                                this.push_theme(
                                                    next,
                                                    this.snap.theme.unit_hint_min_div,
                                                    this.snap.floor_div,
                                                    cx,
                                                );
                                            }
                                        },
                                    )),
                                )
                            })
                            .child(
                                action_btn(
                                    "tier-reset-btn",
                                    "Reset Defaults",
                                    CARD2,
                                    MUTED,
                                    BORDER_HI,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let def = built_in_presets().remove(0);
                                    this.push_theme(
                                        def.tiers,
                                        def.unit_hint_min_div,
                                        def.floor_div,
                                        cx,
                                    );
                                })),
                            ),
                    ),
            )
            .children(tiers.iter().enumerate().map(|(idx, tier)| {
                let col = parse_hex_u32(&tier.color);
                let tiers_lbl = tiers.clone();
                let tiers_del = tiers.clone();
                let tiers_sz_m = tiers.clone();
                let tiers_sz_p = tiers.clone();

                let step_deltas: &[(&str, f64)] = &[
                    ("-25", -25.0),
                    ("-5", -5.0),
                    ("-1", -1.0),
                    ("-0.5", -0.5),
                    ("+0.5", 0.5),
                    ("+1", 1.0),
                    ("+5", 5.0),
                    ("+25", 25.0),
                ];

                div()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(CARD2))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().size(px(12.0)).rounded_full().bg(rgb(col)))
                                    .child(
                                        div()
                                            .id(("tier-lbl", idx))
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(rgb(CARD3))
                                            .border_1()
                                            .border_color(rgb(BORDER_HI))
                                            .text_xs()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(col))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let mut next = tiers_lbl.clone();
                                                cycle_tier_label(&mut next, idx);
                                                this.push_theme(
                                                    next,
                                                    this.snap.theme.unit_hint_min_div,
                                                    this.snap.floor_div,
                                                    cx,
                                                );
                                            }))
                                            .child(format!("{} ↻", tier.label)),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(GOLD_HI))
                                            .child(if idx == 0 {
                                                "Base tier (≥ 0d)".to_string()
                                            } else {
                                                format!("≥ {} d", fmt_div(tier.min_div))
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child(format!("Size {:.1}px", tier.size)),
                                    )
                                    .child(
                                        mini_step_btn(("sz-m", idx), "−").on_click(cx.listener(
                                            move |this, _, _, cx| {
                                                let mut next = tiers_sz_m.clone();
                                                if let Some(t) = next.get_mut(idx) {
                                                    t.size = (t.size - 0.5).clamp(8.0, 24.0);
                                                    this.push_theme(
                                                        next,
                                                        this.snap.theme.unit_hint_min_div,
                                                        this.snap.floor_div,
                                                        cx,
                                                    );
                                                }
                                            },
                                        )),
                                    )
                                    .child(
                                        mini_step_btn(("sz-p", idx), "+").on_click(cx.listener(
                                            move |this, _, _, cx| {
                                                let mut next = tiers_sz_p.clone();
                                                if let Some(t) = next.get_mut(idx) {
                                                    t.size = (t.size + 0.5).clamp(8.0, 24.0);
                                                    this.push_theme(
                                                        next,
                                                        this.snap.theme.unit_hint_min_div,
                                                        this.snap.floor_div,
                                                        cx,
                                                    );
                                                }
                                            },
                                        )),
                                    )
                                    .when(idx > 0, |d| {
                                        d.child(
                                            action_btn(
                                                ("tier-del", idx),
                                                "×",
                                                RED_BG,
                                                RED,
                                                RED,
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let mut next = tiers_del.clone();
                                                if remove_tier(&mut next, idx) {
                                                    this.push_theme(
                                                        next,
                                                        this.snap.theme.unit_hint_min_div,
                                                        this.snap.floor_div,
                                                        cx,
                                                    );
                                                }
                                            })),
                                        )
                                    }),
                            ),
                    )
                    .when(idx > 0, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(DIM))
                                        .mr_1()
                                        .child("Threshold:"),
                                )
                                .children(step_deltas.iter().enumerate().map(|(si, (lbl, delta))| {
                                    let t_step = tiers.clone();
                                    let dval = *delta;
                                    mini_step_btn(("th-step", idx * 16 + si), lbl).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            let mut next = t_step.clone();
                                            if adjust_tier_threshold(&mut next, idx, dval) {
                                                this.push_theme(
                                                    next,
                                                    this.snap.theme.unit_hint_min_div,
                                                    this.snap.floor_div,
                                                    cx,
                                                );
                                            }
                                        }),
                                    )
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(div().text_xs().text_color(rgb(DIM)).mr_1().child("Color:"))
                            .children(COLOR_SWATCHES.iter().enumerate().map(|(ci, &hex)| {
                                let selected = tier.color.eq_ignore_ascii_case(hex);
                                let t_col = tiers.clone();
                                div()
                                    .id(("swatch", idx * 32 + ci))
                                    .size(px(18.0))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(rgb(parse_hex_u32(hex)))
                                    .border_2()
                                    .border_color(rgb(if selected { 0xffffff } else { CARD2 }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let mut next = t_col.clone();
                                        if let Some(t) = next.get_mut(idx) {
                                            t.color = hex.to_string();
                                            this.push_theme(
                                                next,
                                                this.snap.theme.unit_hint_min_div,
                                                this.snap.floor_div,
                                                cx,
                                            );
                                        }
                                    }))
                            })),
                    )
            }));

        // 4. Visibility Filters (Floor + Unit Hint)
        let floor_presets: &[f64] = &[0.0, 0.05, 0.1, 0.25, 0.5, 1.0, 5.0];
        let hint_presets: &[f64] = &[0.0, 0.1, 0.25, 0.5, 1.0, 2.0];
        let vis_card = card_box()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(MUTED))
                            .mr_1()
                            .child(format!("Hide stacks < {}d:", fmt_div(floor_div))),
                    )
                    .children(floor_presets.iter().enumerate().map(|(i, &val)| {
                        let active = (floor_div - val).abs() < 0.005;
                        let t_fl = tiers.clone();
                        toggle_pill(("floor-p", i), &format!("{val}d"), active).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.push_theme(
                                    t_fl.clone(),
                                    this.snap.theme.unit_hint_min_div,
                                    val,
                                    cx,
                                );
                            }),
                        )
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(MUTED))
                            .mr_1()
                            .child(format!("Unit hint ≥ {}d:", fmt_div(unit_hint_min))),
                    )
                    .children(hint_presets.iter().enumerate().map(|(i, &val)| {
                        let active = (unit_hint_min - val).abs() < 0.005;
                        let t_uh = tiers.clone();
                        toggle_pill(("hint-p", i), &format!("{val}d"), active).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.push_theme(t_uh.clone(), val, this.snap.floor_div, cx);
                            }),
                        )
                    })),
            );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(presets_card)
            .child(sim_card)
            .child(tier_editor)
            .child(vis_card)
    }

    // ------------------------------------------------------------------------- Tab 3: Screenshots & Diag

    fn render_diag_tab(&self, cx: &mut Context<Self>) -> Div {
        let toolbar = card_box()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(section_title("DIAGNOSTIC SCREENSHOTS"))
                    .child(
                        toggle_pill("diag-hud", "With HUD", self.diag_mode == DiagImageMode::Hud)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.diag_mode = DiagImageMode::Hud;
                                this.reload_diag_assets_if_needed(true);
                                cx.notify();
                            })),
                    )
                    .child(
                        toggle_pill("diag-raw", "Clean Game", self.diag_mode == DiagImageMode::Raw)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.diag_mode = DiagImageMode::Raw;
                                this.reload_diag_assets_if_needed(true);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        action_btn("diag-cap", "Capture Now (Alt+Shift+F)", GOLD_DARK, GOLD_HI, GOLD)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let _ = this.cmd_tx.send(WebCmd::TakeScreenshot);
                                cx.notify();
                            })),
                    )
                    .child(
                        action_btn("diag-folder", "Open Diag Folder", CARD2, TEXT, BORDER_HI)
                            .on_click(cx.listener(|this, _, _, _| {
                                let _ = this.cmd_tx.send(WebCmd::OpenDiagFolder);
                            })),
                    ),
            );

        let preview = card_box()
            .h(px(480.0))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0x090806))
            .child(if let Some(ref image) = self.diag_image {
                img(Arc::clone(image))
                    .w_full()
                    .h_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else {
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child("No diagnostic capture found yet. Press Capture Now or Alt+Shift+F in PoE2.")
                    .into_any_element()
            });

        let summary = card_box()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title("LATEST FRAME METRICS (diag/latest.json)"))
            .child(if self.diag_json_summary.is_empty() {
                div()
                    .text_xs()
                    .text_color(rgb(DIM))
                    .child("No latest.json written yet.")
            } else {
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .children(self.diag_json_summary.iter().map(|(k, v)| {
                        div()
                            .px_3()
                            .py_2()
                            .rounded_sm()
                            .bg(rgb(CARD2))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .flex()
                            .flex_col()
                            .child(div().text_xs().text_color(rgb(DIM)).child(k.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child(v.clone()),
                            )
                    }))
            });

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(toolbar)
            .child(preview)
            .child(summary)
    }

    // ------------------------------------------------------------------------- Tab 4: Map Runs Ledger

    fn render_runs_tab(&self, cx: &mut Context<Self>) -> Div {
        let runs = &self.snap.recent_runs;
        let total_net: f64 = runs.iter().map(|r| r.net_div).sum();
        let best_run = runs
            .iter()
            .map(|r| r.net_div)
            .fold(0.0f64, f64::max);

        let kpis = div()
            .flex()
            .gap_3()
            .child(kpi_card("MAP RUNS", runs.len().to_string(), GOLD_HI))
            .child(kpi_card(
                "SESSION NET PROFIT",
                format!(
                    "{}{} d",
                    if total_net >= 0.0 { "+" } else { "" },
                    fmt_div(total_net)
                ),
                if total_net >= 0.0 { GREEN } else { RED },
            ))
            .child(kpi_card(
                "SESSION DIV / HR",
                format!("{} d/hr", fmt_div(self.snap.session_div_per_hr)),
                GOLD_HI,
            ))
            .child(kpi_card(
                "BEST RUN",
                format!("+{} d", fmt_div(best_run)),
                GREEN,
            ));

        let list_card = card_box()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title("RECENT MAP RUNS (NEWEST FIRST)"))
            .child(if runs.is_empty() {
                div()
                    .p_6()
                    .flex()
                    .justify_center()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child("Complete a map and return to your Hideout to record your first run.")
            } else {
                div().flex().flex_col().gap_2().children(
                    runs.iter().rev().take(60).enumerate().map(|(i, run)| {
                        let expanded = self.expanded_run_id.as_deref() == Some(run.run_id.as_str());
                        let run_id_click = run.run_id.clone();
                        let mins = (run.active_s / 60.0).floor() as u64;
                        let secs = (run.active_s % 60.0).round() as u64;
                        let net_color = if run.net_div >= 0.0 { GREEN } else { RED };

                        let mut badges: Vec<AnyElement> = Vec::new();
                        if let Some(ref ws) = run.waystone {
                            if let Some(t) = ws.tier {
                                badges.push(pill_badge(&format!("T{t}"), GOLD_DARK, GOLD_HI, GOLD).into_any_element());
                            }
                            if let Some(r) = ws.item_rarity {
                                badges.push(pill_badge(&format!("+{r}% Rarity"), CARD3, BLUE, BORDER).into_any_element());
                            }
                            if let Some(p) = ws.pack_size {
                                badges.push(pill_badge(&format!("+{p}% Pack"), CARD3, TEXT, BORDER).into_any_element());
                            }
                        }
                        for tab in &run.tablets {
                            if let Some(ref kind) = tab.kind {
                                badges.push(pill_badge(kind, CARD3, MUTED, BORDER).into_any_element());
                            }
                        }

                        div()
                            .id(("run-row", i))
                            .p_3()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(rgb(if expanded { CARD3 } else { CARD2 }))
                            .border_1()
                            .border_color(rgb(if expanded { GOLD } else { BORDER }))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.expanded_run_id =
                                    if this.expanded_run_id.as_deref() == Some(run_id_click.as_str()) {
                                        None
                                    } else {
                                        Some(run_id_click.clone())
                                    };
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(TEXT))
                                                    .child(run.area.clone()),
                                            )
                                            .child(pill_badge(
                                                &format!("Lv {}", run.area_level),
                                                CARD,
                                                MUTED,
                                                BORDER,
                                            ))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(DIM))
                                                    .child(format!("{mins}m {secs:02}s")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_4()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(MUTED))
                                                    .child(format!(
                                                        "Gross {}d · Cost {}d",
                                                        fmt_div(run.gross_div),
                                                        fmt_div(run.cost_div)
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(net_color))
                                                    .child(format!(
                                                        "{}{} d",
                                                        if run.net_div >= 0.0 { "+" } else { "" },
                                                        fmt_div(run.net_div)
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(GOLD_HI))
                                                    .child(format!("{} d/hr", fmt_div(run.div_per_hr))),
                                            ),
                                    ),
                            )
                            .when(!badges.is_empty(), |d| {
                                d.child(div().flex().flex_wrap().gap_1().children(badges))
                            })
                            .when(expanded && !run.loot_delta.is_empty(), |d| {
                                d.child(
                                    div()
                                        .pt_2()
                                        .border_t_1()
                                        .border_color(rgb(BORDER))
                                        .flex()
                                        .flex_wrap()
                                        .gap_2()
                                        .children(run.loot_delta.iter().take(18).map(|ld| {
                                            pill_badge(
                                                &format!(
                                                    "{}{} {} ({}d)",
                                                    if ld.count_delta >= 0 { "+" } else { "" },
                                                    ld.count_delta,
                                                    ld.name,
                                                    fmt_div(ld.value_div)
                                                ),
                                                CARD,
                                                if ld.value_div >= 0.0 { TEXT } else { RED },
                                                BORDER,
                                            )
                                        })),
                                )
                            })
                    }),
                )
            });

        div().flex().flex_col().gap_3().child(kpis).child(list_card)
    }

    // ------------------------------------------------------------------------- Tab 5: Settings

    fn render_settings_tab(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.snap.settings;

        // League & OCR Language
        let league_card = card_box()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("LEAGUE & OCR LANGUAGE"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(MUTED)).child("League:"))
                    .children(self.snap.available_leagues.iter().enumerate().map(|(i, lg)| {
                        let active = lg == &self.snap.league;
                        let lg_owned = lg.clone();
                        toggle_pill(("set-lg", i), lg, active).on_click(cx.listener(
                            move |this, _, _, cx| {
                                let mut p = this.current_settings_payload();
                                p.league = lg_owned.clone();
                                this.push_settings(p, cx);
                            },
                        ))
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(MUTED)).child("OCR Language:"))
                    .child(
                        toggle_pill("lang-en", "English (EN)", s.language != "de").on_click(
                            cx.listener(|this, _, _, cx| {
                                let mut p = this.current_settings_payload();
                                p.language = "en".into();
                                this.push_settings(p, cx);
                            }),
                        ),
                    )
                    .child(
                        toggle_pill("lang-de", "Deutsch (DE)", s.language == "de").on_click(
                            cx.listener(|this, _, _, cx| {
                                let mut p = this.current_settings_payload();
                                p.language = "de".into();
                                this.push_settings(p, cx);
                            }),
                        ),
                    ),
            );

        // Feature toggles
        let features: &[(&str, &str, bool)] = &[
            ("Auto Stash Pricing", "Draw live Divine stack overlays on Currency, Ritual, Essence & Fragment tabs", s.auto_stash),
            ("Auto Ritual Favours", "Detect Ritual altar favour panels and highlight best value tributes", s.auto_ritual),
            ("Auto Map Runs Ledger", "Track Client.txt zone changes and inventory bag loot deltas", s.auto_map_runs),
            ("Tooltip Hover Cutout", "Automatically carve out hovered item tooltips so prices never overlap", s.tooltip_cutout),
            ("Rare Clipboard Check (Alt+C)", "Evaluate copied rare items with optional PoB2 DPS/EHP delta", s.enable_rare_check),
            ("Trade In-Person Mode", "Prefer live in-person trade prices when enabled", s.trade_in_person),
            ("Start Minimized to Tray", "Launch silently in the Windows System Tray on startup", s.start_minimized),
        ];

        let toggles_card = card_box()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title("OVERLAY & TRACKING FEATURES"))
            .children(features.iter().enumerate().map(|(i, (title, desc, enabled))| {
                let on = *enabled;
                div()
                    .id(("feat-tog", i))
                    .px_3()
                    .py_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(CARD2))
                    .border_1()
                    .border_color(rgb(if on { BORDER_HI } else { BORDER }))
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut p = this.current_settings_payload();
                        match i {
                            0 => p.auto_stash = !p.auto_stash,
                            1 => p.auto_ritual = !p.auto_ritual,
                            2 => p.auto_map_runs = !p.auto_map_runs,
                            3 => p.tooltip_cutout = !p.tooltip_cutout,
                            4 => p.enable_rare_check = !p.enable_rare_check,
                            5 => p.trade_in_person = !p.trade_in_person,
                            6 => p.start_minimized = !p.start_minimized,
                            _ => {}
                        }
                        this.push_settings(p, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child(*title),
                            )
                            .child(div().text_xs().text_color(rgb(DIM)).child(*desc)),
                    )
                    .child(pill_badge(
                        if on { "ENABLED" } else { "OFF" },
                        if on { GREEN_BG } else { CARD3 },
                        if on { GREEN } else { MUTED },
                        if on { GREEN } else { BORDER },
                    ))
            }));

        // Refresh cadence + Hotkeys
        let refresh_mins: &[u32] = &[2, 5, 10, 15, 30];
        let cadences: &[(&str, u64, u64)] = &[
            ("Fast (50ms / 150ms)", 50, 150),
            ("Balanced (80ms / 250ms)", 80, 250),
            ("Eco (150ms / 500ms)", 150, 500),
        ];
        let cur_glance_ms = (s.glance_interval_seconds * 1000.0).round() as u64;

        let perf_card = card_box()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("REFRESH & PERFORMANCE"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(MUTED)).child("poe.ninja Price Refresh:"))
                    .children(refresh_mins.iter().enumerate().map(|(i, &m)| {
                        toggle_pill(("ref-min", i), &format!("{m} min"), s.price_refresh_minutes == m)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut p = this.current_settings_payload();
                                p.price_refresh_minutes = m;
                                this.push_settings(p, cx);
                            }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Hideout Scan Cadence:"))
                    .children(cadences.iter().enumerate().map(|(i, (lbl, g_ms, a_ms))| {
                        let active = cur_glance_ms.abs_diff(*g_ms) <= 15;
                        let g = *g_ms;
                        let a = *a_ms;
                        toggle_pill(("cadence", i), lbl, active).on_click(cx.listener(
                            move |this, _, _, cx| {
                                let mut p = this.current_settings_payload();
                                p.glance_interval_ms = g;
                                p.auto_interval_ms = a;
                                this.push_settings(p, cx);
                            },
                        ))
                    })),
            )
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("Hotkeys (when PoE2 focused): Alt+F Toggle HUD · Alt+Shift+F Screenshot · Alt+C Rare Check"),
                    )
                    .child(
                        action_btn("open-data-dir", "Open Data Folder", CARD2, GOLD_HI, BORDER_HI)
                            .on_click(cx.listener(|this, _, _, _| {
                                let _ = this.cmd_tx.send(WebCmd::OpenDataFolder);
                            })),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(league_card)
            .child(toggles_card)
            .child(perf_card)
    }
}

impl Render for LedgerApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.active_tab {
            ActiveTab::Stash => self.render_stash_tab(cx),
            ActiveTab::Theme => self.render_theme_tab(cx),
            ActiveTab::Diag => self.render_diag_tab(cx),
            ActiveTab::Runs => self.render_runs_tab(cx),
            ActiveTab::Settings => self.render_settings_tab(cx),
        };

        div()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .flex()
            .flex_col()
            .child(self.render_header(cx))
            .child(
                div()
                    .id("main-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .p_4()
                    .child(content),
            )
    }
}

// ----------------------------------------------------------------------------- Pure UI & Data Helpers

fn card_box() -> Div {
    div()
        .p_4()
        .rounded_md()
        .bg(rgb(CARD))
        .border_1()
        .border_color(rgb(BORDER))
}

fn section_title(text: &str) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(GOLD))
        .child(text.to_string())
}

fn pill_badge(text: &str, bg_hex: u32, fg_hex: u32, border_hex: u32) -> Div {
    div()
        .px_2()
        .py(px(2.0))
        .rounded_sm()
        .bg(rgb(bg_hex))
        .border_1()
        .border_color(rgb(border_hex))
        .text_xs()
        .text_color(rgb(fg_hex))
        .child(text.to_string())
}

fn action_btn(
    id: impl Into<gpui::ElementId>,
    label: &str,
    bg_hex: u32,
    fg_hex: u32,
    border_hex: u32,
) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_sm()
        .cursor_pointer()
        .bg(rgb(bg_hex))
        .border_1()
        .border_color(rgb(border_hex))
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg_hex))
        .hover(|s| s.opacity(0.88))
        .child(SharedString::from(label.to_string()))
}

fn toggle_pill(id: impl Into<gpui::ElementId>, label: &str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py(px(3.0))
        .rounded_sm()
        .cursor_pointer()
        .text_xs()
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .bg(rgb(if active { GOLD_DARK } else { CARD2 }))
        .border_1()
        .border_color(rgb(if active { GOLD } else { BORDER }))
        .text_color(rgb(if active { GOLD_HI } else { MUTED }))
        .hover(|s| s.border_color(rgb(GOLD)))
        .child(SharedString::from(label.to_string()))
}

fn mini_step_btn(id: impl Into<gpui::ElementId>, label: &str) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py(px(2.0))
        .rounded_sm()
        .cursor_pointer()
        .bg(rgb(CARD3))
        .border_1()
        .border_color(rgb(BORDER_HI))
        .text_xs()
        .text_color(rgb(TEXT))
        .hover(|s| s.border_color(rgb(GOLD)))
        .child(SharedString::from(label.to_string()))
}

fn sort_hdr(id: impl Into<gpui::ElementId>, label: &str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .text_xs()
        .font_weight(if active {
            FontWeight::BOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(rgb(if active { GOLD_HI } else { MUTED }))
        .child(SharedString::from(if active {
            format!("{label} ▼")
        } else {
            label.to_string()
        }))
}

fn kpi_mini(label: &str, value: String, color: u32) -> Div {
    div()
        .flex()
        .flex_col()
        .items_end()
        .child(div().text_xs().text_color(rgb(DIM)).child(label.to_string()))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(color))
                .child(value),
        )
}

fn kpi_card(label: &str, value: String, color: u32) -> Div {
    card_box()
        .flex_1()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_xs().text_color(rgb(MUTED)).child(label.to_string()))
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(color))
                .child(value),
        )
}

pub(crate) fn resolve_tier_index(tiers: &[HudTier], value_div: f64) -> usize {
    let mut best = 0usize;
    for (idx, tier) in tiers.iter().enumerate() {
        if value_div + 1e-9 >= tier.min_div {
            best = idx;
        }
    }
    best
}

pub(crate) fn downsample_series(values: &[f64], max_buckets: usize) -> Vec<f64> {
    if values.len() <= max_buckets || max_buckets == 0 {
        return values.to_vec();
    }
    let mut out = Vec::with_capacity(max_buckets);
    let step = values.len() as f64 / max_buckets as f64;
    for i in 0..max_buckets {
        let start = (i as f64 * step).floor() as usize;
        let end = (((i + 1) as f64 * step).floor() as usize)
            .max(start + 1)
            .min(values.len());
        let slice = &values[start..end];
        let avg = slice.iter().sum::<f64>() / slice.len() as f64;
        out.push(avg);
    }
    out
}

fn read_diag_summary(path: &std::path::Path) -> Vec<(String, String)> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, label) in [
        ("scene", "Scene"),
        ("tab_kind", "Stash Tab"),
        ("slot_count", "Slots"),
        ("priced_count", "Priced"),
        ("label_count", "HUD Labels"),
        ("total_div", "Total (d)"),
        ("draw_ms", "Draw (ms)"),
        ("timestamp", "Captured"),
    ] {
        if let Some(v) = val.get(key)
            && !v.is_null()
        {
            let txt = match v {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => b.to_string(),
                other => other.to_string(),
            };
            out.push((label.to_string(), txt));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme_presets::built_in_presets;

    #[test]
    fn resolve_tier_index_picks_highest_matching_tier() {
        let tiers = &built_in_presets()[2].tiers; // Mirror Tier: 0, 0.5, 2, 10, 50
        assert_eq!(resolve_tier_index(tiers, 0.0), 0);
        assert_eq!(resolve_tier_index(tiers, 0.49), 0);
        assert_eq!(resolve_tier_index(tiers, 0.5), 1);
        assert_eq!(resolve_tier_index(tiers, 2.0), 2);
        assert_eq!(resolve_tier_index(tiers, 15.0), 3);
        assert_eq!(resolve_tier_index(tiers, 99.0), 4);
    }

    #[test]
    fn downsample_series_caps_bucket_count_and_preserves_range() {
        let data: Vec<f64> = (0..120).map(|i| i as f64).collect();
        let down = downsample_series(&data, 40);
        assert_eq!(down.len(), 40);
        assert!(down[0] < down[39]);
        assert!((down[39] - 118.0).abs() <= 2.0);
        assert_eq!(downsample_series(&[1.0, 2.0, 3.0], 40), vec![1.0, 2.0, 3.0]);
    }
}
