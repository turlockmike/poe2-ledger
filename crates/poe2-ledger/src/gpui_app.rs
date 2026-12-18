//! Native Rust GPUI (`gpui 0.2.2`) Companion UI for `poe2-ledger`.
//!
//! Renders all 5 Companion tabs on the GPU (Direct3D 11.1) with zero Chromium/WebView2
//! child processes, matching the dark-fantasy PoE2 aesthetic and layout craft of the
//! reference UI while keeping idle/hidden rendering at 0 FPS.

#![cfg(windows)]

use crate::gpui_charts::{
    CornerPos, DonutSlice, SplinePoint, build_donut_slices, build_uniform_x_ticks, donut_hit_slice,
    render_baroque_corner, render_donut_ring_chart, render_eye_icon, render_passive_tree_canvas,
    render_spline_area_chart, render_split_compare_canvas, spline_hit_index,
};
use crate::theme_presets::{
    COLOR_SWATCHES, DONUT_PALETTE, SIM_ITEMS, add_tier, adjust_tier_threshold, build_theme_payload,
    built_in_presets, cycle_tier_label, fmt_bytes, fmt_comma_int, fmt_compact_num, fmt_div,
    fmt_div_signed, fmt_qty, fmt_relative_age, item_monogram, parse_hex_u32, remove_tier,
};
use crate::web::{CompanionSnapshot, SettingsUpdatePayload, WebCmd};
use chrono::{Duration as ChronoDuration, Local, Utc};
use gpui::{
    AnyElement, Bounds, BoxShadow, ClipboardItem, Context, Div, ElementId, FocusHandle, FontWeight,
    Image, ImageFormat, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit,
    Pixels, SharedString, Stateful, Window, div, img, linear_color_stop, linear_gradient, point,
    prelude::*, px, relative, rgb, rgba,
};
use poe2_core::state::{HudTier, MAX_HUD_TIERS, PricedItemCount};
use poe2_win::input::ScanKey;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, UNIX_EPOCH};

// ----------------------------------------------------------------------------- PoE2 Design Tokens

const BG: u32 = 0x0a0908;
const TOPBAR_BG: u32 = 0x0c0a09;
const CARD_TOP: u32 = 0x151310;
const CARD_BOT: u32 = 0x110f0c;
const CARD_2: u32 = 0x1b1713;
const RECESS_BG: u32 = 0x0d0b09;
const BORDER: u32 = 0x32291e;
const BORDER_HI: u32 = 0x665236;
const HERO_BDR: u32 = 0x6b5638;
const GOLD: u32 = 0xc8aa6e;
const GOLD_HI: u32 = 0xf0d79e;
const GOLD_DIM: u32 = 0x7f6a44;
const GOLD_DARK: u32 = 0x2b2318;
const TEXT: u32 = 0xece6da;
const TEXT_SOFT: u32 = 0xcfc6b6;
const MUTED: u32 = 0x93897a;
const DIM: u32 = 0x6c6356;
const GREEN: u32 = 0x4df273;
const RED: u32 = 0xe86868;
const AMBER: u32 = 0xf0b94a;
const BLUE: u32 = 0x7ab8e8;

// Strict shared column widths for Snapshot Details (header == every row)
const COL_STASH_W: f32 = 152.0;
const COL_QTY_W: f32 = 76.0;
const COL_UNIT_W: f32 = 108.0;
const COL_TOTAL_W: f32 = 120.0;
const COL_MUTE_W: f32 = 46.0;

// Strict shared column widths for Map Runs table
const RUN_CHEV_W: f32 = 24.0;
const RUN_TIER_W: f32 = 74.0;
const RUN_TIME_W: f32 = 72.0;
const RUN_GROSS_W: f32 = 88.0;
const RUN_COST_W: f32 = 78.0;
const RUN_NET_W: f32 = 100.0;
const RUN_PACE_W: f32 = 96.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Stash,
    Build,
    CraftLab,
    Merchant,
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
enum StashSortCol {
    Total,
    Unit,
    Qty,
    Name,
    Stash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChartRange {
    All,
    Day,
    SixHours,
    OneHour,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagViewMode {
    Hud,
    Raw,
    Split,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiagFileFilter {
    All,
    Images,
    Json,
}

#[derive(Debug, Clone)]
struct DiagFileEntry {
    name: String,
    size: u64,
    modified_ms: u64,
    kind: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SnapshotFingerprint {
    league: String,
    poe_attached: bool,
    hud_enabled: bool,
    hud_visible: bool,
    current_zone: Option<String>,
    last_draw_ms: Option<u64>,
    prices_refreshing: bool,
    price_items: usize,
    diag_seq: u64,
    stash_total_bits: u64,
    stash_tabs: usize,
    history_len: usize,
    runs_len: usize,
    tiers_len: usize,
    floor_bits: u64,
    active_build_id: Option<String>,
    active_build_items: usize,
    last_sim_key: Option<(String, u64, u64, u64, u64, Option<String>)>,
    build_status: Option<String>,
    local_builds_len: usize,
    oauth_connected: bool,
    oauth_busy: bool,
    oauth_chars_len: usize,
    craft_lab_seq: u64,
}

impl SnapshotFingerprint {
    fn from_snap(s: &CompanionSnapshot) -> Self {
        Self {
            league: s.league.clone(),
            poe_attached: s.poe_attached,
            hud_enabled: s.hud_enabled,
            hud_visible: s.hud_visible,
            current_zone: s.current_zone.clone(),
            last_draw_ms: s.last_draw_ms,
            prices_refreshing: s.prices_refreshing,
            price_items: s.price_items,
            diag_seq: s.diag_seq,
            stash_total_bits: s.state.stash_total_div.to_bits(),
            stash_tabs: s.state.stash.len(),
            history_len: s.history.len(),
            runs_len: s.recent_runs.len(),
            tiers_len: s.theme.tiers.len(),
            floor_bits: s.floor_div.to_bits(),
            active_build_id: s.active_build.as_ref().map(|b| b.build_id.clone()),
            active_build_items: s.active_build.as_ref().map(|b| b.items.len()).unwrap_or(0),
            last_sim_key: s.last_item_sim.as_ref().map(|sim| {
                (
                    sim.card.item_title.clone(),
                    sim.card.elapsed_ms,
                    sim.card.dps_pct.to_bits(),
                    sim.card.ehp_pct.to_bits(),
                    sim.card.spirit_delta.to_bits(),
                    sim.card.price_headline.clone(),
                )
            }),
            build_status: s.build_status.clone(),
            local_builds_len: s.local_builds.len(),
            oauth_connected: s.oauth_connected,
            oauth_busy: s.oauth_busy,
            oauth_chars_len: s.oauth_characters.len(),
            craft_lab_seq: s.craft_lab.as_ref().map(|c| c.seq).unwrap_or(0),
        }
    }
}

pub struct LedgerApp {
    snap_shared: Arc<Mutex<CompanionSnapshot>>,
    item_icons: Arc<HashMap<String, PathBuf>>,
    pub(crate) state_dir: PathBuf,
    pub(crate) cmd_tx: mpsc::Sender<WebCmd>,

    pub(crate) snap: CompanionSnapshot,
    last_fp: SnapshotFingerprint,
    active_tab: ActiveTab,
    pub(crate) craft_lab_ui: crate::gpui_craft_lab::CraftLabUiState,
    pub(crate) merchant_ui: crate::gpui_merchant::MerchantUiState,

    // Tab 1: Stash Tracker
    stash_mode: StashViewMode,
    sort_col: StashSortCol,
    sort_asc: bool,
    chart_range: ChartRange,
    chart_hover_idx: Option<usize>,
    chart_bounds: Rc<Cell<Bounds<Pixels>>>,
    donut_bounds: Rc<Cell<Bounds<Pixels>>>,
    donut_hover_tab: Option<String>,
    selected_tab_filter: Option<String>,
    selected_tier_filter: Option<usize>,
    show_value_filters: bool,
    min_total_div: f64,
    min_unit_div: f64,
    show_all_rows: bool,
    show_muted_rows: bool,
    collapsed_tabs: HashSet<String>,
    muted_items: HashSet<(String, String)>,
    search_focus: FocusHandle,
    search_query: String,

    // Tab 2: HUD Colors & Thresholds
    expanded_color_tier: Option<usize>,

    // Tab 3: Screenshots & Diag
    diag_mode: DiagViewMode,
    diag_loaded_seq: u64,
    diag_hud_image: Option<Arc<Image>>,
    diag_raw_image: Option<Arc<Image>>,
    diag_split_pct: f32,
    diag_split_bounds: Rc<Cell<Bounds<Pixels>>>,
    diag_json_summary: Vec<(String, String)>,
    diag_files: Vec<DiagFileEntry>,
    diag_file_filter: DiagFileFilter,
    selected_diag_file: Option<String>,
    selected_diag_text: Option<String>,
    selected_diag_image: Option<Arc<Image>>,
    lightbox_open: bool,
    lightbox_actual_size: bool,
    lightbox_focus: FocusHandle,

    // Tab 4: Map Runs
    expanded_run_id: Option<String>,

    // Tab 2 (Build & Sim) & Tab 6 (Settings OAuth/PoB2 inputs)
    build_code_focus: FocusHandle,
    build_code_buf: String,
    oauth_client_id_focus: FocusHandle,
    oauth_client_id_buf: String,
    oauth_port_focus: FocusHandle,
    oauth_port_buf: String,
    oauth_path_focus: FocusHandle,
    oauth_path_buf: String,
    pob2_exe_focus: FocusHandle,
    pob2_exe_buf: String,

    // Transient bottom-right gilded toast
    toast: Option<(String, u32, Instant)>,

    // Background snapshot poller (0 FPS when idle or hidden)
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
        let initial_fp = SnapshotFingerprint::from_snap(&initial_snap);
        let search_focus = cx.focus_handle();
        let lightbox_focus = cx.focus_handle();
        let build_code_focus = cx.focus_handle();
        let oauth_client_id_focus = cx.focus_handle();
        let oauth_port_focus = cx.focus_handle();
        let oauth_path_focus = cx.focus_handle();
        let pob2_exe_focus = cx.focus_handle();
        let oauth_client_id_buf = initial_snap
            .settings
            .oauth_client_id
            .clone()
            .unwrap_or_default();
        let oauth_port_buf = initial_snap.settings.oauth_redirect_port.to_string();
        let oauth_path_buf = initial_snap.settings.oauth_redirect_path.clone();
        let pob2_exe_buf = initial_snap.settings.pob2_exe.clone().unwrap_or_default();

        let poll_vis = window_visible;
        let poll_shared = Arc::clone(&snap_shared);
        let poll_task = cx.spawn(async move |this, cx| {
            loop {
                let hidden = !poll_vis.load(Ordering::Acquire);
                cx.background_executor()
                    .timer(Duration::from_millis(if hidden { 1500 } else { 750 }))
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
                let next_fp = SnapshotFingerprint::from_snap(&latest);
                let keep_going = this.update(cx, |app, cx| {
                    let toast_expired = app
                        .toast
                        .as_ref()
                        .is_some_and(|(_, _, until)| Instant::now() >= *until);
                    if toast_expired {
                        app.toast = None;
                    }
                    if next_fp != app.last_fp {
                        app.last_fp = next_fp;
                        app.apply_snapshot(latest);
                        cx.notify();
                    } else if toast_expired {
                        cx.notify();
                    }
                });
                if keep_going.is_err() {
                    break;
                }
            }
        });

        Self {
            snap_shared,
            item_icons,
            state_dir,
            cmd_tx,
            snap: initial_snap,
            last_fp: initial_fp,
            active_tab: ActiveTab::Stash,
            craft_lab_ui: crate::gpui_craft_lab::CraftLabUiState::default(),
            merchant_ui: crate::gpui_merchant::MerchantUiState::default(),
            stash_mode: StashViewMode::List,
            sort_col: StashSortCol::Total,
            sort_asc: false,
            chart_range: ChartRange::Day,
            chart_hover_idx: None,
            chart_bounds: Rc::new(Cell::new(Bounds::default())),
            donut_bounds: Rc::new(Cell::new(Bounds::default())),
            donut_hover_tab: None,
            selected_tab_filter: None,
            selected_tier_filter: None,
            show_value_filters: false,
            min_total_div: 0.0,
            min_unit_div: 0.0,
            show_all_rows: false,
            show_muted_rows: false,
            collapsed_tabs: HashSet::new(),
            muted_items: HashSet::new(),
            search_focus,
            search_query: String::new(),
            expanded_color_tier: None,
            diag_mode: DiagViewMode::Raw,
            diag_loaded_seq: u64::MAX,
            diag_hud_image: None,
            diag_raw_image: None,
            diag_split_pct: 0.5,
            diag_split_bounds: Rc::new(Cell::new(Bounds::default())),
            diag_json_summary: Vec::new(),
            diag_files: Vec::new(),
            diag_file_filter: DiagFileFilter::All,
            selected_diag_file: None,
            selected_diag_text: None,
            selected_diag_image: None,
            lightbox_open: false,
            lightbox_actual_size: false,
            lightbox_focus,
            expanded_run_id: None,
            build_code_focus,
            build_code_buf: String::new(),
            oauth_client_id_focus,
            oauth_client_id_buf,
            oauth_port_focus,
            oauth_port_buf,
            oauth_path_focus,
            oauth_path_buf,
            pob2_exe_focus,
            pob2_exe_buf,
            toast: None,
            _poll_task: poll_task,
        }
    }

    pub fn force_refresh(&mut self, cx: &mut Context<Self>) {
        let latest = self
            .snap_shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.last_fp = SnapshotFingerprint::from_snap(&latest);
        self.apply_snapshot(latest);
        if self.active_tab == ActiveTab::Diag {
            self.reload_diag_assets(true);
        }
        cx.notify();
    }

    pub(crate) fn show_toast(&mut self, msg: impl Into<String>, color: u32) {
        self.toast = Some((msg.into(), color, Instant::now() + Duration::from_secs(3)));
    }

    fn apply_snapshot(&mut self, latest: CompanionSnapshot) {
        let diag_changed = latest.diag_seq != self.snap.diag_seq;
        self.snap = latest;
        if diag_changed && self.active_tab == ActiveTab::Diag {
            self.reload_diag_assets(true);
            self.show_toast("Diagnostic screenshot captured", GOLD);
        }
    }

    fn release_diag_images(&mut self) {
        self.diag_hud_image = None;
        self.diag_raw_image = None;
        self.selected_diag_image = None;
        self.diag_loaded_seq = u64::MAX;
    }

    fn reload_diag_assets(&mut self, force: bool) {
        if !force && self.diag_loaded_seq == self.snap.diag_seq {
            return;
        }
        self.diag_loaded_seq = self.snap.diag_seq;
        let diag_dir = self.state_dir.join("diag");
        self.diag_hud_image = load_png_image(&diag_dir.join("latest_hud.png"));
        self.diag_raw_image = load_png_image(&diag_dir.join("latest.png"));
        self.diag_json_summary = read_diag_summary(&diag_dir.join("latest.json"));
        self.diag_files = scan_diag_dir(&diag_dir);
        if self.selected_diag_file.is_none()
            && let Some(first) = self.diag_files.first().cloned()
        {
            self.select_diag_file(&first.name);
        }
    }

    fn select_diag_file(&mut self, name: &str) {
        self.selected_diag_file = Some(name.to_string());
        let path = self.state_dir.join("diag").join(name);
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        match ext.as_deref() {
            Some("png" | "jpg" | "jpeg" | "webp") => {
                self.selected_diag_image = load_png_image(&path);
                self.selected_diag_text = None;
            }
            _ => {
                self.selected_diag_image = None;
                self.selected_diag_text = std::fs::read_to_string(&path).ok().map(|raw| {
                    if ext.as_deref() == Some("json")
                        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
                        && let Ok(pretty) = serde_json::to_string_pretty(&val)
                    {
                        return pretty;
                    }
                    raw.chars().take(12_000).collect()
                });
            }
        }
    }

    fn push_theme(
        &mut self,
        tiers: Vec<HudTier>,
        unit_hint_min_div: f64,
        floor_div: f64,
        toast_msg: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let payload = build_theme_payload(&tiers, unit_hint_min_div, floor_div);
        self.snap.theme = payload.theme.clone();
        self.snap.floor_div = payload.floor_div;
        if let Ok(mut guard) = self.snap_shared.lock() {
            guard.theme = payload.theme.clone();
            guard.floor_div = payload.floor_div;
        }
        self.last_fp = SnapshotFingerprint::from_snap(&self.snap);
        let _ = self.cmd_tx.send(WebCmd::UpdateTheme(payload));
        if let Some(m) = toast_msg {
            self.show_toast(m, GOLD);
        }
        cx.notify();
    }

    fn push_settings(
        &mut self,
        payload: SettingsUpdatePayload,
        toast_msg: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let league_changed = self.snap.league != payload.league;
        self.snap.settings.league = Some(payload.league.clone());
        self.snap.settings.language = payload.language.clone();
        self.snap.settings.scan_key = payload.scan_key.clone();
        self.snap.settings.auto_stash = payload.auto_stash;
        self.snap.settings.auto_map_runs = payload.auto_map_runs;
        self.snap.settings.enable_rare_check = payload.enable_rare_check;
        self.snap.settings.enable_ctrl_c_sim = payload.enable_ctrl_c_sim;
        self.snap.settings.tooltip_cutout = payload.tooltip_cutout;
        self.snap.settings.trade_in_person = payload.trade_in_person;
        self.snap.settings.start_minimized = payload.start_minimized;
        self.snap.settings.glance_interval_seconds = payload.glance_interval_ms as f64 / 1000.0;
        self.snap.settings.auto_interval_seconds = payload.auto_interval_ms as f64 / 1000.0;
        self.snap.settings.price_refresh_minutes = payload.price_refresh_minutes;
        self.snap.settings.pob2_exe = payload.pob2_exe.clone();
        self.snap.settings.pob2_build_xml = payload.pob2_build_xml.clone();
        self.snap.settings.oauth_client_id = payload.oauth_client_id.clone();
        self.snap.settings.oauth_redirect_port = payload.oauth_redirect_port;
        self.snap.settings.oauth_redirect_path = payload.oauth_redirect_path.clone();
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
        self.last_fp = SnapshotFingerprint::from_snap(&self.snap);
        let _ = self.cmd_tx.send(WebCmd::UpdateSettings(payload));
        if let Some(m) = toast_msg {
            self.show_toast(m, GOLD);
        }
        cx.notify();
    }

    fn current_settings_payload(&self) -> SettingsUpdatePayload {
        let s = &self.snap.settings;
        SettingsUpdatePayload {
            league: self.snap.league.clone(),
            language: s.language.clone(),
            scan_key: s.scan_key.clone(),
            auto_stash: s.auto_stash,
            auto_map_runs: s.auto_map_runs,
            enable_rare_check: s.enable_rare_check,
            enable_ctrl_c_sim: s.enable_ctrl_c_sim,
            tooltip_cutout: s.tooltip_cutout,
            trade_in_person: s.trade_in_person,
            start_minimized: s.start_minimized,
            glance_interval_ms: (s.glance_interval_seconds * 1000.0)
                .round()
                .clamp(40.0, 500.0) as u64,
            auto_interval_ms: (s.auto_interval_seconds * 1000.0)
                .round()
                .clamp(100.0, 2000.0) as u64,
            price_refresh_minutes: s.price_refresh_minutes.clamp(1, 60),
            pob2_exe: s.pob2_exe.clone(),
            pob2_build_xml: s.pob2_build_xml.clone(),
            oauth_client_id: s.oauth_client_id.clone(),
            oauth_redirect_port: s.oauth_redirect_port,
            oauth_redirect_path: s.oauth_redirect_path.clone(),
        }
    }

    fn icon_raw(&self, item_name: &str, size_px: f32) -> AnyElement {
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
                .flex()
                .items_center()
                .justify_center()
                .font_family("Georgia")
                .text_size(px((size_px * 0.42).max(10.0)))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(GOLD))
                .child(item_monogram(item_name))
                .into_any_element()
        }
    }

    fn icon_framed(&self, item_name: &str, box_px: f32) -> AnyElement {
        div()
            .w(px(box_px))
            .h(px(box_px))
            .flex_shrink_0()
            .rounded(px(4.0))
            .bg(rgb(0x16130f))
            .border_1()
            .border_color(rgb(0x30271d))
            .flex()
            .items_center()
            .justify_center()
            .child(self.icon_raw(item_name, (box_px - 6.0).max(14.0)))
            .into_any_element()
    }

    fn div_icon(&self, size_px: f32) -> AnyElement {
        self.icon_raw("Divine Orb", size_px)
    }

    // ------------------------------------------------------------------------- Global Chrome

    fn render_top_status_bar(&self, cx: &mut Context<Self>) -> Div {
        let poe_live = self.snap.poe_attached;
        let hud_on = self.snap.hud_enabled;
        let age = fmt_relative_age(self.snap.prices_updated_at);
        let rate_str = if self.snap.ex_per_div > 0.0 && self.snap.chaos_per_div > 0.0 {
            format!(
                "1d = {:.0} ex / {:.1} c · {age}",
                self.snap.ex_per_div, self.snap.chaos_per_div
            )
        } else if self.snap.ex_per_div > 0.0 {
            format!("1d = {:.0} ex · {age}", self.snap.ex_per_div)
        } else {
            "Loading poe.ninja…".to_string()
        };

        div()
            .w_full()
            .bg(rgb(TOPBAR_BG))
            .border_b_1()
            .border_color(rgb(0x2b2319))
            .shadow(vec![BoxShadow {
                color: rgba(0x00000080).into(),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(14.0),
                spread_radius: px(0.0),
            }])
            .child(
                div()
                    .w_full()
                    .max_w(px(1400.0))
                    .mx_auto()
                    .px(px(20.0))
                    .py(px(7.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .pr(px(10.0))
                                    .border_r_1()
                                    .border_color(rgb(BORDER))
                                    .child(self.div_icon(16.0))
                                    .child(
                                        div()
                                            .font_family("Georgia")
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(GOLD_HI))
                                            .child("poe2-ledger"),
                                    ),
                            )
                            .child(status_pill(
                                if poe_live {
                                    "PoE2 Attached"
                                } else {
                                    "Waiting for PoE2"
                                },
                                Some(if poe_live { GREEN } else { DIM }),
                                if poe_live { TEXT_SOFT } else { MUTED },
                                0x171410,
                                0x2e251a,
                            ))
                            .child(status_pill(
                                &self.snap.league,
                                None,
                                GOLD_HI,
                                0x201a11,
                                0x5c4a2e,
                            ))
                            .child(status_pill(&rate_str, None, TEXT_SOFT, 0x171410, 0x2e251a))
                            .when_some(self.snap.current_zone.clone(), |d, zone| {
                                d.child(status_pill(
                                    &format!("Zone: {zone}"),
                                    None,
                                    MUTED,
                                    0x171410,
                                    0x2e251a,
                                ))
                            })
                            .when_some(self.snap.last_draw_ms, |d, ms| {
                                d.child(status_pill(
                                    &format!("HUD: {ms}ms"),
                                    None,
                                    MUTED,
                                    0x171410,
                                    0x2e251a,
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                poe_primary_btn("top-shot", "Take HUD Screenshot").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        let _ = this.cmd_tx.send(WebCmd::TakeScreenshot);
                                        this.active_tab = ActiveTab::Diag;
                                        this.show_toast("Capturing diagnostic snapshot…", GOLD);
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                poe_btn("top-hud")
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(glow_dot(if hud_on { GREEN } else { RED }))
                                    .child(if hud_on { "HUD: ON" } else { "HUD: OFF" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.snap.hud_enabled = !this.snap.hud_enabled;
                                        if let Ok(mut g) = this.snap_shared.lock() {
                                            g.hud_enabled = this.snap.hud_enabled;
                                        }
                                        let _ = this.cmd_tx.send(WebCmd::ToggleHud);
                                        this.show_toast(
                                            if this.snap.hud_enabled {
                                                "HUD overlay resumed"
                                            } else {
                                                "HUD overlay paused"
                                            },
                                            if this.snap.hud_enabled { GREEN } else { AMBER },
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                poe_btn("top-refresh")
                                    .child(if self.snap.prices_refreshing {
                                        "Refreshing…"
                                    } else {
                                        "Refresh Prices"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.snap.prices_refreshing = true;
                                        let _ = this.cmd_tx.send(WebCmd::RefreshPrices);
                                        this.show_toast("Refreshing poe.ninja prices…", GOLD);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    fn render_hero_frame(&self, cx: &mut Context<Self>) -> Div {
        let (title, subtitle) = match self.active_tab {
            ActiveTab::Stash => (
                "Stash Tracker",
                "Track your stash wealth over time, category breakdown, and live priced stacks.",
            ),
            ActiveTab::Build => (
                "Build & Ctrl+C Upgrade Sim",
                "Inspect your active PoE2 character, equipped gear, passive tree, and live Ctrl+C upgrade sims.",
            ),
            ActiveTab::CraftLab => (
                "Craft Lab",
                "PoE2 1.0 Expectimax + Infinite-Horizon MDP crafting advisor with interactive mod targets and risk rollouts.",
            ),
            ActiveTab::Merchant => (
                "Merchant & Playbook",
                "Visual 12×12 Merchant Tab reprice map with one-click copy & completion tracking, plus Craft Playbook cards.",
            ),
            ActiveTab::Theme => (
                "HUD Colors & Thresholds",
                "Customize price tiers, colors, and font sizes with a live PoE2 stash preview.",
            ),
            ActiveTab::Diag => (
                "Screenshots & Diagnostics",
                "Compare clean captures against the live HUD overlay and inspect diag artifacts.",
            ),
            ActiveTab::Runs => (
                "Map Runs Ledger",
                "Automatic Client.txt map timing, waystone/tablet mods, and itemized loot deltas.",
            ),
            ActiveTab::Settings => (
                "Settings & Hotkeys",
                "Configure active league, manual scan hotkey, GGG OAuth client ID, and PoB2 integration.",
            ),
        };

        let tabs = [
            (ActiveTab::Stash, "Stash", None),
            (ActiveTab::Build, "Build & Sim", None),
            (ActiveTab::CraftLab, "Craft Lab", None),
            (ActiveTab::Merchant, "Merchant", None),
            (ActiveTab::Theme, "HUD Theme", None),
            (ActiveTab::Diag, "Diagnostics", None),
            (ActiveTab::Runs, "Map Runs", Some(self.snap.recent_runs.len())),
            (ActiveTab::Settings, "Settings", None),
        ];

        div()
            .relative()
            .w_full()
            .bg(linear_gradient(
                180.0,
                linear_color_stop(rgb(0x171410), 0.0),
                linear_color_stop(rgb(0x100e0b), 1.0),
            ))
            .border_1()
            .border_color(rgb(HERO_BDR))
            .rounded(px(5.0))
            .px(px(32.0))
            .py(px(18.0))
            .shadow(vec![BoxShadow {
                color: rgba(0x00000073).into(),
                offset: point(px(0.0), px(10.0)),
                blur_radius: px(28.0),
                spread_radius: px(0.0),
            }])
            // 4 Baroque gold corner flourishes
            .child(
                div()
                    .absolute()
                    .top(px(-3.0))
                    .left(px(-3.0))
                    .child(render_baroque_corner(CornerPos::TopLeft)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(-3.0))
                    .right(px(-3.0))
                    .child(render_baroque_corner(CornerPos::TopRight)),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(-3.0))
                    .left(px(-3.0))
                    .child(render_baroque_corner(CornerPos::BottomLeft)),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(-3.0))
                    .right(px(-3.0))
                    .child(render_baroque_corner(CornerPos::BottomRight)),
            )
            // Dedicated fixed-position nav bar + title stack (zero layout shift across tabs)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .children(
                        tabs.into_iter().enumerate().map(|(i, (tab, label, badge))| {
                            let active = self.active_tab == tab;
                            let mut btn = div()
                                .id(("hero-tab", i))
                                .px(px(14.0))
                                .py(px(7.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .border_1()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.active_tab = tab;
                                    if tab == ActiveTab::Diag {
                                        this.reload_diag_assets(true);
                                    } else {
                                        this.release_diag_images();
                                    }
                                    cx.notify();
                                }));
                            btn = if active {
                                btn.bg(linear_gradient(
                                    180.0,
                                    linear_color_stop(rgb(0x2d2417), 0.0),
                                    linear_color_stop(rgb(0x1c160e), 1.0),
                                ))
                                .border_color(rgb(GOLD))
                                .text_color(rgb(GOLD_HI))
                            } else {
                                btn.bg(rgba(0x0f0d0ad9))
                                    .border_color(rgb(0x352b1f))
                                    .text_color(rgb(MUTED))
                                    .hover(|s| s.text_color(rgb(GOLD_HI)).border_color(rgb(GOLD_DIM)))
                            };
                            btn = btn.child(label);
                            if let Some(count) = badge
                                && count > 0
                            {
                                btn = btn.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(0.5))
                                        .rounded_full()
                                        .bg(rgba(0xc8aa6e29))
                                        .border_1()
                                        .border_color(rgba(0xc8aa6e4d))
                                        .text_size(px(11.0))
                                        .text_color(rgb(GOLD_HI))
                                        .child(count.to_string()),
                                );
                            }
                            btn
                        }),
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .font_family("Georgia")
                                    .text_size(px(22.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(GOLD_HI))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(rgb(MUTED))
                                    .child(subtitle),
                            ),
                    ),
            )
    }

    // ------------------------------------------------------------------------- Tab 1: Stash Tracker

    fn render_stash_tab(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let tiers = self.snap.theme.effective_tiers();
        let mut tabs_sorted: Vec<(&String, &poe2_core::state::StashTabState)> =
            self.snap.state.stash.iter().collect();
        tabs_sorted.sort_by(|a, b| b.1.total_div.total_cmp(&a.1.total_div));

        // Assign stable PoE2 muted jewel color per non-empty tab
        let mut tab_colors: HashMap<String, u32> = HashMap::new();
        let mut donut_input: Vec<(String, f64, u32)> = Vec::new();
        let mut all_rows: Vec<(String, PricedItemCount)> = Vec::new();
        let mut grand_unmuted_div = 0.0f64;

        let mut color_idx = 0usize;
        for (kind, tab_state) in &tabs_sorted {
            let mut t_unmuted = 0.0f64;
            for item in &tab_state.items {
                if !self.muted_items.contains(&((*kind).clone(), item.name.clone())) {
                    t_unmuted += item.total_div;
                }
                all_rows.push(((*kind).clone(), item.clone()));
            }
            grand_unmuted_div += t_unmuted;
            let col = DONUT_PALETTE[color_idx % DONUT_PALETTE.len()];
            tab_colors.insert((*kind).clone(), col);
            if t_unmuted > 1e-6 {
                donut_input.push(((*kind).clone(), t_unmuted, col));
                color_idx += 1;
            }
        }
        let slices = build_donut_slices(&donut_input);

        // 1. Top 2-column chart grid (1.06fr Spline | 0.94fr Donut)
        let spline_card = self.render_spline_card(grand_unmuted_div, cx);
        let donut_card = self.render_donut_card(slices, grand_unmuted_div, cx);
        let top_grid = div()
            .flex()
            .gap(px(16.0))
            .child(div().flex_grow().min_w_0().w(px(540.0)).child(spline_card))
            .child(div().flex_grow().min_w_0().w(px(480.0)).child(donut_card));

        // 2. Snapshot Details table
        let details_card = self.render_snapshot_details(all_rows, &tab_colors, &tiers, window, cx);

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(top_grid)
            .child(details_card)
    }

    fn render_spline_card(&self, current_total: f64, cx: &mut Context<Self>) -> Div {
        let now = Utc::now();
        let cutoff = match self.chart_range {
            ChartRange::All => None,
            ChartRange::Day => Some(now - ChronoDuration::hours(24)),
            ChartRange::SixHours => Some(now - ChronoDuration::hours(6)),
            ChartRange::OneHour => Some(now - ChronoDuration::hours(1)),
        };

        let raw_pts: Vec<(chrono::DateTime<Utc>, f64)> = self
            .snap
            .history
            .iter()
            .filter(|p| cutoff.is_none_or(|c| p.timestamp >= c))
            .map(|p| (p.timestamp, p.total_div))
            .collect();

        let (spline_pts, x_ticks) = build_spline_points_and_ticks(&raw_pts, self.chart_range);
        let (delta_div, delta_pct) = if raw_pts.len() >= 2 {
            let first = raw_pts.first().unwrap().1;
            let last = raw_pts.last().unwrap().1;
            let d = last - first;
            let pct = if first.abs() > 1e-6 {
                (d / first) * 100.0
            } else {
                0.0
            };
            (Some(d), Some(pct))
        } else {
            (None, None)
        };

        let ex_equiv = if self.snap.ex_per_div > 0.0 {
            format!("≈ {} ex", fmt_comma_int((current_total * self.snap.ex_per_div).round() as i64))
        } else {
            String::new()
        };

        let ranges = [
            (ChartRange::All, "All"),
            (ChartRange::Day, "24h"),
            (ChartRange::SixHours, "6h"),
            (ChartRange::OneHour, "1h"),
        ];

        let pts_for_move = spline_pts.clone();
        let bounds_for_move = Rc::clone(&self.chart_bounds);

        poe_card()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(card_heading("Stash Value Over Time"))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .text_size(px(20.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(TEXT))
                                                    .child(fmt_div(current_total)),
                                            )
                                            .child(self.div_icon(18.0)),
                                    )
                                    .when_some(delta_div, |d, dv| {
                                        let col = if dv > 0.005 {
                                            GREEN
                                        } else if dv < -0.005 {
                                            RED
                                        } else {
                                            MUTED
                                        };
                                        let pct_s = delta_pct
                                            .map(|p| format!(" ({:+.1}%)", p))
                                            .unwrap_or_default();
                                        d.child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(col))
                                                .child(format!("{}d{pct_s}", fmt_div_signed(dv))),
                                        )
                                    })
                                    .when(!ex_equiv.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(rgb(DIM))
                                                .child(ex_equiv),
                                        )
                                    })
                                    .when(!self.muted_items.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(rgb(AMBER))
                                                .child(format!(
                                                    "Excl. {} muted",
                                                    self.muted_items.len()
                                                )),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        poe_seg().children(ranges.into_iter().enumerate().map(|(i, (r, lbl))| {
                            seg_btn(("crng", i), lbl, self.chart_range == r).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.chart_range = r;
                                    this.chart_hover_idx = None;
                                    cx.notify();
                                }),
                            )
                        })),
                    ),
            )
            .child(if spline_pts.is_empty() {
                div()
                    .h(px(222.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child("Open your stash in PoE2 to record wealth snapshots over time.")
                    .into_any_element()
            } else {
                div()
                    .id("spline-chart-wrap")
                    .w_full()
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        let next = spline_hit_index(
                            ev.position.x,
                            bounds_for_move.get(),
                            &pts_for_move,
                        );
                        if this.chart_hover_idx != next {
                            this.chart_hover_idx = next;
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !hovered && this.chart_hover_idx.is_some() {
                            this.chart_hover_idx = None;
                            cx.notify();
                        }
                    }))
                    .child(render_spline_area_chart(
                        spline_pts,
                        x_ticks,
                        self.chart_hover_idx,
                        Rc::clone(&self.chart_bounds),
                    ))
                    .into_any_element()
            })
    }

    fn render_donut_card(
        &self,
        slices: Vec<DonutSlice>,
        grand_total: f64,
        cx: &mut Context<Self>,
    ) -> Div {
        let active_slice = self
            .donut_hover_tab
            .as_deref()
            .or(self.selected_tab_filter.as_deref())
            .and_then(|name| slices.iter().find(|s| s.name == name));

        let center_val = active_slice.map(|s| s.value).unwrap_or(grand_total);
        let center_sub = active_slice
            .map(|s| format!("{} · {:.0}%", s.name, s.pct))
            .unwrap_or_else(|| format!("{} tabs", slices.len()));

        let slices_for_move = slices.clone();
        let slices_for_click = slices.clone();
        let bounds_for_move = Rc::clone(&self.donut_bounds);
        let bounds_for_click = Rc::clone(&self.donut_bounds);

        poe_card()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(card_heading("Value Breakdown"))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(MUTED))
                                    .child("Click any slice or category to filter Snapshot Details."),
                            ),
                    )
                    .when_some(self.selected_tab_filter.clone(), |d, tab| {
                        d.child(
                            div()
                                .id("donut-clear-filter")
                                .px(px(9.0))
                                .py(px(3.0))
                                .rounded_full()
                                .cursor_pointer()
                                .bg(rgba(0xc8aa6e22))
                                .border_1()
                                .border_color(rgb(GOLD))
                                .text_size(px(11.5))
                                .text_color(rgb(GOLD_HI))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.selected_tab_filter = None;
                                    cx.notify();
                                }))
                                .child(format!("Filtered: {tab} ×")),
                        )
                    }),
            )
            .child(if slices.is_empty() {
                div()
                    .h(px(222.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .text_color(rgb(MUTED))
                    .child("No priced stash tabs scanned yet.")
            } else {
                let slice_count = slices.len();
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(18.0))
                    .child(
                        div()
                            .id("donut-ring-wrap")
                            .relative()
                            .w(px(216.0))
                            .h(px(216.0))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .on_mouse_move(cx.listener(
                                move |this, ev: &MouseMoveEvent, _, cx| {
                                    let hit = donut_hit_slice(
                                        ev.position,
                                        bounds_for_move.get(),
                                        &slices_for_move,
                                    );
                                    if this.donut_hover_tab != hit {
                                        this.donut_hover_tab = hit;
                                        cx.notify();
                                    }
                                },
                            ))
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                if !hovered && this.donut_hover_tab.is_some() {
                                    this.donut_hover_tab = None;
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    if let Some(hit) = donut_hit_slice(
                                        ev.position,
                                        bounds_for_click.get(),
                                        &slices_for_click,
                                    ) {
                                        this.selected_tab_filter =
                                            if this.selected_tab_filter.as_deref()
                                                == Some(hit.as_str())
                                            {
                                                None
                                            } else {
                                                Some(hit)
                                            };
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(render_donut_ring_chart(
                                slices.clone(),
                                self.selected_tab_filter.clone(),
                                self.donut_hover_tab.clone(),
                                Rc::clone(&self.donut_bounds),
                            ))
                            // Center readout inside donut hole
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(3.0))
                                            .child(
                                                div()
                                                    .text_size(px(19.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(TEXT))
                                                    .child(fmt_div(center_val)),
                                            )
                                            .child(self.div_icon(16.0)),
                                    )
                                    .child(
                                        div()
                                            .max_w(px(108.0))
                                            .truncate()
                                            .text_size(px(11.0))
                                            .text_color(rgb(MUTED))
                                            .child(center_sub),
                                    ),
                            ),
                    )
                    // Right-aligned clean vertical legend with visible scroll hint when > 7 tabs
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id("donut-legend-scroll")
                                    .w_full()
                                    .max_h(px(206.0))
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .children(slices.iter().enumerate().map(|(i, s)| {
                                        let is_sel = self.selected_tab_filter.as_deref()
                                            == Some(s.name.as_str());
                                        let name_click = s.name.clone();
                                        let name_hover = s.name.clone();
                                        div()
                                            .id(("legend-row", i))
                                            .px(px(8.0))
                                            .py(px(3.5))
                                            .rounded(px(4.0))
                                            .cursor_pointer()
                                            .border_1()
                                            .bg(if is_sel {
                                                rgba(0xc8aa6e1f)
                                            } else {
                                                rgba(0x00000000)
                                            })
                                            .border_color(if is_sel {
                                                rgba(0xc8aa6e80)
                                            } else {
                                                rgba(0x00000000)
                                            })
                                            .hover(|st| st.bg(rgb(CARD_2)).border_color(rgb(BORDER)))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .on_hover(cx.listener(
                                                move |this, hovered: &bool, _, cx| {
                                                    let next = if *hovered {
                                                        Some(name_hover.clone())
                                                    } else if this.donut_hover_tab.as_deref()
                                                        == Some(name_hover.as_str())
                                                    {
                                                        None
                                                    } else {
                                                        return;
                                                    };
                                                    if this.donut_hover_tab != next {
                                                        this.donut_hover_tab = next;
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.selected_tab_filter =
                                                    if this.selected_tab_filter.as_deref()
                                                        == Some(name_click.as_str())
                                                    {
                                                        None
                                                    } else {
                                                        Some(name_click.clone())
                                                    };
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .min_w_0()
                                                    .child(
                                                        div()
                                                            .size(px(9.0))
                                                            .rounded_full()
                                                            .flex_shrink_0()
                                                            .bg(rgb(s.color)),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(12.0))
                                                            .text_color(rgb(TEXT_SOFT))
                                                            .truncate()
                                                            .child(s.name.clone()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .flex_shrink_0()
                                                    .child(
                                                        div()
                                                            .text_size(px(12.0))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(rgb(GOLD_HI))
                                                            .child(format!("{}d", fmt_div(s.value))),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(30.0))
                                                            .flex()
                                                            .justify_end()
                                                            .text_size(px(11.0))
                                                            .text_color(rgb(MUTED))
                                                            .child(format!("{:.0}%", s.pct)),
                                                    ),
                                            )
                                    })),
                            )
                            .when(slice_count > 7, |d| {
                                d.child(
                                    div()
                                        .px(px(8.0))
                                        .text_size(px(10.5))
                                        .text_color(rgb(DIM))
                                        .child(format!(
                                            "Scroll to view all {slice_count} priced tabs ▾"
                                        )),
                                )
                            }),
                    )
            })
    }

    fn render_snapshot_details(
        &self,
        all_rows: Vec<(String, PricedItemCount)>,
        tab_colors: &HashMap<String, u32>,
        tiers: &[HudTier],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let query_low = self.search_query.trim().to_ascii_lowercase();
        let mut filtered: Vec<(String, PricedItemCount)> = all_rows
            .into_iter()
            .filter(|(tab, item)| {
                let is_muted = self.muted_items.contains(&(tab.clone(), item.name.clone()));
                if is_muted && !self.show_muted_rows {
                    return false;
                }
                if let Some(ref wanted_tab) = self.selected_tab_filter
                    && tab != wanted_tab
                {
                    return false;
                }
                if let Some(wanted_tier) = self.selected_tier_filter
                    && resolve_tier_index(tiers, item.total_div) != wanted_tier
                {
                    return false;
                }
                if self.min_total_div > 0.0 && item.total_div < self.min_total_div {
                    return false;
                }
                if self.min_unit_div > 0.0 && item.unit_div < self.min_unit_div {
                    return false;
                }
                if !query_low.is_empty()
                    && !item.name.to_ascii_lowercase().contains(&query_low)
                    && !tab.to_ascii_lowercase().contains(&query_low)
                {
                    return false;
                }
                true
            })
            .collect();

        filtered.sort_by(|a, b| {
            let ord = match self.sort_col {
                StashSortCol::Total => a.1.total_div.total_cmp(&b.1.total_div),
                StashSortCol::Unit => a.1.unit_div.total_cmp(&b.1.unit_div),
                StashSortCol::Qty => a.1.count.cmp(&b.1.count),
                StashSortCol::Name => a.1.name.cmp(&b.1.name),
                StashSortCol::Stash => a.0.cmp(&b.0).then_with(|| a.1.total_div.total_cmp(&b.1.total_div)),
            };
            if self.sort_asc { ord } else { ord.reverse() }
        });

        let visible_sum: f64 = filtered
            .iter()
            .filter(|(tab, it)| !self.muted_items.contains(&(tab.clone(), it.name.clone())))
            .map(|(_, it)| it.total_div)
            .sum();

        let active_vfilter_count = usize::from(self.selected_tier_filter.is_some())
            + usize::from(self.min_total_div > 0.0)
            + usize::from(self.min_unit_div > 0.0);

        let search_focused = self.search_focus.is_focused(window);
        let search_box = div()
            .id("stash-search-box")
            .track_focus(&self.search_focus)
            .flex_1()
            .min_w(px(220.0))
            .max_w(px(460.0))
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(4.0))
            .bg(rgb(RECESS_BG))
            .border_1()
            .border_color(rgb(if search_focused { GOLD } else { BORDER }))
            .cursor_text()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.search_focus);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let ks = &ev.keystroke;
                if ks.modifiers.control && ks.key.eq_ignore_ascii_case("a") {
                    this.search_query.clear();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                if ks.modifiers.control && ks.key.eq_ignore_ascii_case("v") {
                    if let Some(txt) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        this.search_query.push_str(txt.trim());
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                match ks.key.as_str() {
                    "backspace" => {
                        if ks.modifiers.control {
                            this.search_query.clear();
                        } else {
                            this.search_query.pop();
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "escape" => {
                        if !this.search_query.is_empty() {
                            this.search_query.clear();
                        } else {
                            window.blur();
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "space" if !ks.modifiers.control && !ks.modifiers.alt => {
                        this.search_query.push(' ');
                        cx.notify();
                        cx.stop_propagation();
                    }
                    _ if !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.platform => {
                        if let Some(ch) = ks.key_char.as_deref()
                            && !ch.chars().any(char::is_control)
                        {
                            this.search_query.push_str(ch);
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .min_w_0()
                    .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child("⌕"))
                    .child(if self.search_query.is_empty() {
                        div()
                            .flex()
                            .items_center()
                            .when(search_focused, |d| {
                                d.child(div().w(px(1.5)).h(px(13.0)).mr(px(2.0)).bg(rgb(GOLD)))
                            })
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(DIM))
                                    .child("Search items or stash…"),
                            )
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(rgb(TEXT))
                                    .truncate()
                                    .child(self.search_query.clone()),
                            )
                            .when(search_focused, |d| {
                                d.child(div().w(px(1.5)).h(px(13.0)).ml(px(1.0)).bg(rgb(GOLD)))
                            })
                    }),
            )
            .when(!self.search_query.is_empty(), |d| {
                d.child(
                    div()
                        .id("search-clear")
                        .px(px(4.0))
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .text_color(rgb(MUTED))
                        .hover(|s| s.text_color(rgb(GOLD_HI)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.search_query.clear();
                            cx.notify();
                        }))
                        .child("×"),
                )
            });

        // Compact single-row Snapshot toolbar
        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .child(card_heading("Snapshot Details"))
                    .child(search_box)
                    .child(
                        poe_seg()
                            .child(
                                seg_btn(
                                    "view-list",
                                    "LIST",
                                    self.stash_mode == StashViewMode::List,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.stash_mode = StashViewMode::List;
                                    cx.notify();
                                })),
                            )
                            .child(
                                seg_btn(
                                    "view-stashes",
                                    "STASHES",
                                    self.stash_mode == StashViewMode::Stashes,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.stash_mode = StashViewMode::Stashes;
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(
                        poe_btn("toggle-vfilters")
                            .when(self.show_value_filters || active_vfilter_count > 0, |b| {
                                b.border_color(rgb(GOLD)).text_color(rgb(GOLD_HI))
                            })
                            .child(if active_vfilter_count > 0 {
                                format!("Value Filters ({active_vfilter_count}) ▾")
                            } else {
                                "Value Filters ▾".to_string()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_value_filters = !this.show_value_filters;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .when(!self.muted_items.is_empty(), |d| {
                        let n = self.muted_items.len();
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .id("toggle-show-muted")
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .bg(rgba(0xf0b94a1c))
                                        .border_1()
                                        .border_color(rgba(0xf0b94a70))
                                        .text_size(px(11.5))
                                        .text_color(rgb(AMBER))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_muted_rows = !this.show_muted_rows;
                                            cx.notify();
                                        }))
                                        .child(if self.show_muted_rows {
                                            format!("Hiding {n} muted (shown)")
                                        } else {
                                            format!("{n} hidden · Inspect")
                                        }),
                                )
                                .child(
                                    poe_btn("restore-muted")
                                        .child("Show all")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.muted_items.clear();
                                            this.show_muted_rows = false;
                                            this.show_toast("Restored all hidden items", GOLD);
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .child(status_pill(
                        &format!("{} items · {} d", filtered.len(), fmt_div(visible_sum)),
                        None,
                        GOLD_HI,
                        0x171410,
                        0x2e251a,
                    )),
            );

        // Collapsible Value Filters drawer
        let min_tot_presets: &[f64] = &[0.0, 0.1, 0.5, 1.0, 5.0, 10.0, 25.0];
        let min_unit_presets: &[f64] = &[0.0, 0.05, 0.25, 1.0, 5.0];
        let vfilter_drawer = div()
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(5.0))
            .bg(rgb(0x0f0d0b))
            .border_1()
            .border_color(rgb(0x352b1e))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0))
                    .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Tier:"))
                    .child(
                        tier_filter_pill(
                            "vf-tier-all",
                            "All",
                            GOLD_HI,
                            self.selected_tier_filter.is_none(),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.selected_tier_filter = None;
                            cx.notify();
                        })),
                    )
                    .children(tiers.iter().enumerate().map(|(i, tier)| {
                        let col = parse_hex_u32(&tier.color);
                        tier_filter_pill(
                            ("vf-tier", i),
                            &tier.label,
                            col,
                            self.selected_tier_filter == Some(i),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected_tier_filter = if this.selected_tier_filter == Some(i) {
                                None
                            } else {
                                Some(i)
                            };
                            cx.notify();
                        }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Min Total:"))
                            .children(min_tot_presets.iter().enumerate().map(|(i, &v)| {
                                let lbl = if v == 0.0 {
                                    "Any".to_string()
                                } else {
                                    format!("≥{v}d")
                                };
                                tier_filter_pill(
                                    ("vf-mt", i),
                                    &lbl,
                                    GOLD_HI,
                                    (self.min_total_div - v).abs() < 0.001,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.min_total_div = v;
                                    cx.notify();
                                }))
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("Min Unit:"))
                            .children(min_unit_presets.iter().enumerate().map(|(i, &v)| {
                                let lbl = if v == 0.0 {
                                    "Any".to_string()
                                } else {
                                    format!("≥{v}d")
                                };
                                tier_filter_pill(
                                    ("vf-mu", i),
                                    &lbl,
                                    GOLD_HI,
                                    (self.min_unit_div - v).abs() < 0.001,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.min_unit_div = v;
                                    cx.notify();
                                }))
                            })),
                    ),
            );

        // Strict-width Table Header (identical widths to every row)
        let sort_arrow = |col: StashSortCol, label: &str| -> String {
            if self.sort_col == col {
                format!("{label} {}", if self.sort_asc { "▲" } else { "▼" })
            } else {
                label.to_string()
            }
        };

        let table_header = div()
            .w_full()
            .px(px(12.0))
            .py(px(9.0))
            .bg(rgb(0x171410))
            .border_b_1()
            .border_color(rgb(BORDER))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.0))
                    .child(
                        col_sort_btn(
                            "th-item",
                            &sort_arrow(StashSortCol::Name, "Item"),
                            self.sort_col == StashSortCol::Name,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sort(StashSortCol::Name, true);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_STASH_W))
                    .flex_shrink_0()
                    .child(
                        col_sort_btn(
                            "th-stash",
                            &sort_arrow(StashSortCol::Stash, "Stash"),
                            self.sort_col == StashSortCol::Stash,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sort(StashSortCol::Stash, true);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_QTY_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "th-qty",
                            &sort_arrow(StashSortCol::Qty, "Units"),
                            self.sort_col == StashSortCol::Qty,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sort(StashSortCol::Qty, false);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_UNIT_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "th-unit",
                            &sort_arrow(StashSortCol::Unit, "Unit Value"),
                            self.sort_col == StashSortCol::Unit,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sort(StashSortCol::Unit, false);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_TOTAL_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        col_sort_btn(
                            "th-total",
                            &sort_arrow(StashSortCol::Total, "Total Value"),
                            self.sort_col == StashSortCol::Total,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sort(StashSortCol::Total, false);
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .w(px(COL_MUTE_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(MUTED))
                    .child("Mute"),
            );

        let limit = if self.show_all_rows {
            filtered.len()
        } else {
            60.min(filtered.len())
        };

        let table_body = if filtered.is_empty() {
            div()
                .py(px(36.0))
                .flex()
                .justify_center()
                .text_size(px(13.0))
                .text_color(rgb(MUTED))
                .child(if self.snap.state.stash.is_empty() {
                    "Open your Stash in Path of Exile 2 to populate live wealth tracking."
                } else {
                    "No items match the current search or filter criteria."
                })
        } else if self.stash_mode == StashViewMode::List {
            div()
                .flex()
                .flex_col()
                .children(filtered.iter().take(limit).enumerate().map(
                    |(i, (tab_kind, item))| {
                        let tab_col = tab_colors.get(tab_kind).copied().unwrap_or(GOLD);
                        self.render_ledger_row(i, tab_kind, tab_col, item, tiers, cx)
                    },
                ))
                .when(filtered.len() > limit, |d| {
                    let total_n = filtered.len();
                    d.child(
                        div()
                            .py(px(10.0))
                            .flex()
                            .justify_center()
                            .border_t_1()
                            .border_color(rgb(BORDER))
                            .child(
                                poe_btn("show-all-rows")
                                    .child(format!("Show all {total_n} items"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_all_rows = true;
                                        cx.notify();
                                    })),
                            ),
                    )
                })
        } else {
            // Collapsible STASHES accordion
            let mut order: Vec<String> = Vec::new();
            let mut grouped: HashMap<String, Vec<PricedItemCount>> = HashMap::new();
            for (k, it) in &filtered {
                if !grouped.contains_key(k) {
                    order.push(k.clone());
                }
                grouped.entry(k.clone()).or_default().push(it.clone());
            }
            order.sort_by(|a, b| {
                let ta: f64 = grouped[a].iter().map(|i| i.total_div).sum();
                let tb: f64 = grouped[b].iter().map(|i| i.total_div).sum();
                tb.total_cmp(&ta)
            });

            let mut row_seq = 0usize;
            div()
                .flex()
                .flex_col()
                .children(order.into_iter().enumerate().map(|(gi, kind)| {
                    let items = grouped.remove(&kind).unwrap_or_default();
                    let tab_col = tab_colors.get(&kind).copied().unwrap_or(GOLD);
                    let collapsed = self.collapsed_tabs.contains(&kind);
                    let group_div: f64 = items
                        .iter()
                        .filter(|it| !self.muted_items.contains(&(kind.clone(), it.name.clone())))
                        .map(|it| it.total_div)
                        .sum();
                    let group_units: u32 = items.iter().map(|it| it.count).sum();
                    let k_toggle = kind.clone();

                    let mut children_rows = Vec::new();
                    if !collapsed {
                        for it in &items {
                            let idx = row_seq;
                            row_seq += 1;
                            children_rows
                                .push(self.render_ledger_row(idx, &kind, tab_col, it, tiers, cx));
                        }
                    }

                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id(("acc-hdr", gi))
                                .px(px(12.0))
                                .py(px(9.0))
                                .cursor_pointer()
                                .bg(rgb(0x16130f))
                                .border_b_1()
                                .border_color(rgb(BORDER))
                                .hover(|s| s.bg(rgb(CARD_2)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.collapsed_tabs.remove(&k_toggle) {
                                        this.collapsed_tabs.insert(k_toggle.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .text_color(rgb(GOLD))
                                                .child(if collapsed { "▸" } else { "▾" }),
                                        )
                                        .child(div().size(px(9.0)).rounded_full().bg(rgb(tab_col)))
                                        .child(
                                            div()
                                                .font_family("Georgia")
                                                .text_size(px(13.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(GOLD_HI))
                                                .child(kind.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(rgb(MUTED))
                                                .child(format!(
                                                    "{} stacks · {} units",
                                                    items.len(),
                                                    fmt_qty(group_units)
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(GOLD_HI))
                                                .child(fmt_div(group_div)),
                                        )
                                        .child(self.div_icon(14.0)),
                                ),
                        )
                        .children(children_rows)
                }))
        };

        poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(toolbar)
            .when(self.show_value_filters, |d| d.child(vfilter_drawer))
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
                    .child(table_header)
                    .child(table_body),
            )
    }

    fn toggle_sort(&mut self, col: StashSortCol, default_asc: bool) {
        if self.sort_col == col {
            self.sort_asc = !self.sort_asc;
        } else {
            self.sort_col = col;
            self.sort_asc = default_asc;
        }
    }

    fn render_ledger_row(
        &self,
        idx: usize,
        tab_kind: &str,
        tab_color: u32,
        item: &PricedItemCount,
        tiers: &[HudTier],
        cx: &mut Context<Self>,
    ) -> Div {
        let mute_key = (tab_kind.to_string(), item.name.clone());
        let muted = self.muted_items.contains(&mute_key);
        let tier_idx = resolve_tier_index(tiers, item.total_div);
        let tier_color = tiers
            .get(tier_idx)
            .map(|t| parse_hex_u32(&t.color))
            .unwrap_or(TEXT);

        div()
            .w_full()
            .px(px(12.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(rgba(0xfff0d20c))
            .hover(|s| s.bg(rgba(0xc8aa6e0e)))
            .when(muted, |d| d.opacity(0.45))
            .flex()
            .items_center()
            .gap(px(10.0))
            // Col 1: Item
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(self.icon_framed(&item.name, 32.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(TEXT))
                            .truncate()
                            .child(item.name.clone()),
                    ),
            )
            // Col 2: Stash (subtle dark pill with Donut dot)
            .child(
                div()
                    .w(px(COL_STASH_W))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .max_w(px(COL_STASH_W - 4.0))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(rgb(0x181410))
                            .border_1()
                            .border_color(rgb(0x2c241b))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .size(px(7.5))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(rgb(tab_color)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(TEXT_SOFT))
                                    .truncate()
                                    .child(tab_kind.to_string()),
                            ),
                    ),
            )
            // Col 3: Units (right-aligned exact comma qty)
            .child(
                div()
                    .w(px(COL_QTY_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(12.5))
                    .text_color(rgb(TEXT_SOFT))
                    .child(fmt_qty(item.count)),
            )
            // Col 4: Unit Value (right-aligned + inline Divine icon)
            .child(
                div()
                    .w(px(COL_UNIT_W))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(MUTED))
                            .child(fmt_div(item.unit_div)),
                    )
                    .child(self.div_icon(14.0)),
            )
            // Col 5: Total Value (right-aligned, bold tier color + inline Divine icon)
            .child(
                div()
                    .w(px(COL_TOTAL_W))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(tier_color))
                            .child(fmt_div(item.total_div)),
                    )
                    .child(self.div_icon(15.0)),
            )
            // Col 6: Mute (crisp 15×15 GPU-vector eye / slashed-eye icon)
            .child(
                div()
                    .w(px(COL_MUTE_W))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id(("eye-mute", idx))
                            .size(px(26.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(rgb(CARD_2)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.muted_items.remove(&mute_key) {
                                    this.muted_items.insert(mute_key.clone());
                                }
                                cx.notify();
                            }))
                            .child(render_eye_icon(muted, if muted { AMBER } else { MUTED })),
                    ),
            )
    }

    // ------------------------------------------------------------------------- Tab 2: HUD Colors & Thresholds

    fn render_theme_tab(&self, cx: &mut Context<Self>) -> Div {
        let tiers = self.snap.theme.effective_tiers();
        let floor_div = self.snap.floor_div;
        let unit_hint_min = self.snap.theme.unit_hint_min_div;
        let presets = built_in_presets();

        // 1. Compact single-row horizontal 10-theme preset strip
        let preset_bar = poe_card()
            .py(px(12.0))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_family("Georgia")
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(GOLD_HI))
                            .mr(px(4.0))
                            .child("Themes:"),
                    )
                    .children(presets.into_iter().enumerate().map(|(i, p)| {
                        let is_active = tiers.len() == p.tiers.len()
                            && tiers.iter().zip(&p.tiers).all(|(a, b)| {
                                a.color.eq_ignore_ascii_case(&b.color)
                                    && (a.min_div - b.min_div).abs() < 0.01
                            });
                        let p_tiers = p.tiers.clone();
                        let p_name = p.name;
                        let p_unit = p.unit_hint_min_div;
                        let p_floor = p.floor_div;
                        div()
                            .id(("preset-pill", i))
                            .px(px(9.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .border_1()
                            .bg(rgb(if is_active { GOLD_DARK } else { 0x13100d }))
                            .border_color(rgb(if is_active { GOLD } else { BORDER }))
                            .hover(|s| s.border_color(rgb(GOLD)))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.expanded_color_tier = None;
                                this.push_theme(
                                    p_tiers.clone(),
                                    p_unit,
                                    p_floor,
                                    Some(&format!("Applied theme: {p_name}")),
                                    cx,
                                );
                            }))
                            .child(
                                div().flex().items_center().gap(px(2.5)).children(
                                    p.tiers.iter().take(4).map(|t| {
                                        div()
                                            .size(px(7.5))
                                            .rounded_full()
                                            .bg(rgb(parse_hex_u32(&t.color)))
                                    }),
                                ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(if is_active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(rgb(if is_active { GOLD_HI } else { TEXT_SOFT }))
                                    .child(p.name),
                            )
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(status_pill(
                        &format!("{} / {} tiers", tiers.len(), MAX_HUD_TIERS),
                        None,
                        GOLD_HI,
                        0x171410,
                        0x2e251a,
                    ))
                    .child(status_pill(
                        "Auto-saves live",
                        Some(GREEN),
                        TEXT_SOFT,
                        0x141d15,
                        0x26412b,
                    ))
                    .child(poe_btn("reset-theme").child("Reset").on_click(cx.listener(
                        |this, _, _, cx| {
                            let def = built_in_presets().remove(0);
                            this.expanded_color_tier = None;
                            this.push_theme(
                                def.tiers,
                                def.unit_hint_min_div,
                                def.floor_div,
                                Some("Reset HUD theme to PoE2 Default"),
                                cx,
                            );
                        },
                    ))),
            );

        // 2. Authentic dark-stone 6-column PoE2 Stash Slot Simulator
        let sim_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(card_heading("Live PoE2 Stash Slot Simulator"))
                            .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child(
                                "Exact preview of stack colors, font & icon scaling, top-right unit hints, and floor filter.",
                            )),
                    ),
            )
            .child(
                div()
                    .p(px(16.0))
                    .rounded(px(5.0))
                    .bg(rgb(0x0b0a08))
                    .border_2()
                    .border_color(rgb(0x493a27))
                    .grid()
                    .grid_cols(6)
                    .gap(px(12.0))
                    .children(SIM_ITEMS.iter().map(|slot| {
                        let total = slot.unit_div * slot.qty as f64;
                        let hidden = floor_div > 0.0 && total < floor_div;
                        let ti = resolve_tier_index(&tiers, total);
                        let tier = &tiers[ti];
                        let col = parse_hex_u32(&tier.color);
                        let show_unit = slot.qty > 1 && slot.unit_div >= unit_hint_min && !hidden;
                        let div_sz = (tier.size + 1.0).clamp(10.0, 22.0);

                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .relative()
                                    .w(px(88.0))
                                    .h(px(88.0))
                                    .rounded(px(3.0))
                                    .bg(rgb(0x0d0f1a))
                                    .border_2()
                                    .border_color(rgb(if hidden { 0x2c2620 } else { 0x4c4132 }))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(self.icon_raw(slot.name, 54.0))
                                    // Top-left GGG stack count
                                    .when(slot.qty > 1, |d| {
                                        d.child(
                                            div()
                                                .absolute()
                                                .top(px(2.0))
                                                .left(px(5.0))
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(0xf2efe6))
                                                .child(slot.qty.to_string()),
                                        )
                                    })
                                    // Top-right unit price hint
                                    .when(show_unit, |d| {
                                        d.child(
                                            div()
                                                .absolute()
                                                .top(px(2.0))
                                                .right(px(4.0))
                                                .px(px(3.0))
                                                .rounded(px(2.0))
                                                .bg(rgba(0x080706b0))
                                                .text_size(px(9.5))
                                                .text_color(rgb(TEXT_SOFT))
                                                .child(format!("{}d", fmt_compact_num(slot.unit_div))),
                                        )
                                    })
                                    // Bottom-left tight price badge (cleanly absent when below floor)
                                    .when(!hidden, |d| {
                                        d.child(
                                            div()
                                                .absolute()
                                                .bottom(px(3.0))
                                                .left(px(4.0))
                                                .px(px(4.0))
                                                .py(px(1.0))
                                                .rounded(px(3.0))
                                                .bg(rgba(0x080706c8))
                                                .flex()
                                                .items_center()
                                                .gap(px(2.0))
                                                .child(self.div_icon(div_sz))
                                                .child(
                                                    div()
                                                        .text_size(px(tier.size.clamp(9.0, 20.0)))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(rgb(col))
                                                        .child(fmt_compact_num(total)),
                                                ),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .max_w(px(116.0))
                                    .truncate()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(TEXT_SOFT))
                                    .child(slot.name),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(rgb(DIM))
                                    .child(format!(
                                        "{}× {}d = {}d",
                                        slot.qty,
                                        fmt_compact_num(slot.unit_div),
                                        fmt_compact_num(total)
                                    )),
                            )
                            .child(
                                div()
                                    .px(px(8.5))
                                    .py(px(2.5))
                                    .rounded_full()
                                    .bg(rgb(0x15120f))
                                    .border_1()
                                    .border_color(if hidden {
                                        rgba((BORDER << 8) | 0xff)
                                    } else {
                                        rgba((col << 8) | 0x66)
                                    })
                                    .text_size(px(11.0))
                                    .text_color(rgb(if hidden { DIM } else { col }))
                                    .child(if hidden {
                                        "HIDDEN".to_string()
                                    } else {
                                        tier.label.clone()
                                    }),
                            )
                    })),
            );

        // 3. Responsive 3-column grid of compact Tier Cards + inline dashed Add Card + Visibility Filters
        let mut grid_cards: Vec<AnyElement> = tiers
            .iter()
            .enumerate()
            .map(|(idx, tier)| self.render_compact_tier_card(idx, tier, &tiers, cx).into_any_element())
            .collect();

        if tiers.len() < MAX_HUD_TIERS {
            let t_add = tiers.clone();
            grid_cards.push(
                div()
                    .id("add-tier-card")
                    .min_h(px(138.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .bg(rgba(0x15131088))
                    .border_1()
                    .border_dashed()
                    .border_color(rgb(BORDER_HI))
                    .hover(|s| s.bg(rgb(CARD_2)).border_color(rgb(GOLD)))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut next = t_add.clone();
                        if add_tier(&mut next) {
                            this.push_theme(
                                next,
                                this.snap.theme.unit_hint_min_div,
                                this.snap.floor_div,
                                Some("Added new price threshold tier"),
                                cx,
                            );
                        }
                    }))
                    .child(
                        div()
                            .text_size(px(18.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(GOLD_HI))
                            .child("+ Add Threshold Tier"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(MUTED))
                            .child(format!("{} of {} tiers used", tiers.len(), MAX_HUD_TIERS)),
                    )
                    .into_any_element(),
            );
        }

        // Visibility Filters card right inside the grid!
        let floor_presets: &[f64] = &[0.0, 0.05, 0.1, 0.25, 0.5, 1.0, 5.0];
        let hint_presets: &[f64] = &[0.0, 0.1, 0.25, 0.5, 1.0, 2.0];
        let t_vis = tiers.clone();
        grid_cards.push(
            poe_card()
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .font_family("Georgia")
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(GOLD_HI))
                        .child("Visibility Filters"),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child(format!(
                            "Hide stacks below ({}d):",
                            fmt_div(floor_div)
                        )))
                        .child(div().flex().flex_wrap().gap(px(4.0)).children(
                            floor_presets.iter().enumerate().map(|(i, &val)| {
                                let t_f = t_vis.clone();
                                let lbl = if val == 0.0 {
                                    "Off".to_string()
                                } else {
                                    format!("{val}d")
                                };
                                tier_filter_pill(
                                    ("fl-btn", i),
                                    &lbl,
                                    GOLD_HI,
                                    (floor_div - val).abs() < 0.005,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.push_theme(
                                        t_f.clone(),
                                        this.snap.theme.unit_hint_min_div,
                                        val,
                                        None,
                                        cx,
                                    );
                                }))
                            }),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child(format!(
                            "Show unit hint ≥ ({}d):",
                            fmt_div(unit_hint_min)
                        )))
                        .child(div().flex().flex_wrap().gap(px(4.0)).children(
                            hint_presets.iter().enumerate().map(|(i, &val)| {
                                let t_u = t_vis.clone();
                                let lbl = if val == 0.0 {
                                    "Always".to_string()
                                } else {
                                    format!("{val}d")
                                };
                                tier_filter_pill(
                                    ("uh-btn", i),
                                    &lbl,
                                    GOLD_HI,
                                    (unit_hint_min - val).abs() < 0.005,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.push_theme(t_u.clone(), val, this.snap.floor_div, None, cx);
                                }))
                            }),
                        )),
                )
                .into_any_element(),
        );

        let tiers_grid = div().grid().grid_cols(3).gap(px(12.0)).children(grid_cards);

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(preset_bar)
            .child(sim_card)
            .child(tiers_grid)
    }

    fn render_compact_tier_card(
        &self,
        idx: usize,
        tier: &HudTier,
        tiers: &[HudTier],
        cx: &mut Context<Self>,
    ) -> Div {
        let col = parse_hex_u32(&tier.color);
        let swatches_open = self.expanded_color_tier == Some(idx);
        let sample_val = if idx == 0 {
            0.45
        } else {
            (tier.min_div * 1.25).max(tier.min_div)
        };
        let t_lbl = tiers.to_vec();
        let t_del = tiers.to_vec();
        let t_sz_m = tiers.to_vec();
        let t_sz_p = tiers.to_vec();
        let size_frac = ((tier.size - 8.0) / 16.0).clamp(0.0, 1.0);

        poe_card()
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            // Header row: Label cycler | Live Preview Badge | Delete ×
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id(("tc-lbl", idx))
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .bg(rgb(RECESS_BG))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .hover(|s| s.border_color(rgb(GOLD)))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(col))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut next = t_lbl.clone();
                                cycle_tier_label(&mut next, idx);
                                this.push_theme(
                                    next,
                                    this.snap.theme.unit_hint_min_div,
                                    this.snap.floor_div,
                                    None,
                                    cx,
                                );
                            }))
                            .child(format!("{} ↻", tier.label)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            // Live styled preview pill at exact tier font size & color
                            .child(
                                div()
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(rgb(0x0b0a08))
                                    .border_1()
                                    .border_color(rgb(0x2e251a))
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .child(self.div_icon((tier.size + 1.0).clamp(11.0, 20.0)))
                                    .child(
                                        div()
                                            .text_size(px(tier.size.clamp(9.0, 20.0)))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(col))
                                            .child(fmt_compact_num(sample_val)),
                                    ),
                            )
                            .when(idx > 0, |d| {
                                d.child(
                                    div()
                                        .id(("tc-del", idx))
                                        .size(px(22.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .bg(rgba(0xe8686818))
                                        .border_1()
                                        .border_color(rgba(0xe8686855))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(13.0))
                                        .text_color(rgb(RED))
                                        .hover(|s| s.bg(rgba(0xe8686833)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let mut next = t_del.clone();
                                            if remove_tier(&mut next, idx) {
                                                this.expanded_color_tier = None;
                                                this.push_theme(
                                                    next,
                                                    this.snap.theme.unit_hint_min_div,
                                                    this.snap.floor_div,
                                                    Some("Removed threshold tier"),
                                                    cx,
                                                );
                                            }
                                        }))
                                        .child("×"),
                                )
                            }),
                    ),
            )
            // Row 2: Threshold stepper + clickable #HEX swatch toggle
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(if idx == 0 {
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(MUTED))
                            .child("Base tier (≥ 0d)")
                    } else {
                        let step_small = if tier.min_div >= 25.0 {
                            5.0
                        } else if tier.min_div >= 5.0 {
                            1.0
                        } else {
                            0.5
                        };
                        let t_m5 = tiers.to_vec();
                        let t_m1 = tiers.to_vec();
                        let t_p1 = tiers.to_vec();
                        let t_p5 = tiers.to_vec();
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(mini_btn(("th-m5", idx), "«").on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let mut next = t_m5.clone();
                                    if adjust_tier_threshold(&mut next, idx, -(step_small * 5.0)) {
                                        this.push_theme(
                                            next,
                                            this.snap.theme.unit_hint_min_div,
                                            this.snap.floor_div,
                                            None,
                                            cx,
                                        );
                                    }
                                },
                            )))
                            .child(mini_btn(("th-m1", idx), "−").on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let mut next = t_m1.clone();
                                    if adjust_tier_threshold(&mut next, idx, -step_small) {
                                        this.push_theme(
                                            next,
                                            this.snap.theme.unit_hint_min_div,
                                            this.snap.floor_div,
                                            None,
                                            cx,
                                        );
                                    }
                                },
                            )))
                            .child(
                                div()
                                    .min_w(px(58.0))
                                    .flex()
                                    .justify_center()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(GOLD_HI))
                                    .child(format!("≥ {}d", fmt_div(tier.min_div))),
                            )
                            .child(mini_btn(("th-p1", idx), "+").on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let mut next = t_p1.clone();
                                    if adjust_tier_threshold(&mut next, idx, step_small) {
                                        this.push_theme(
                                            next,
                                            this.snap.theme.unit_hint_min_div,
                                            this.snap.floor_div,
                                            None,
                                            cx,
                                        );
                                    }
                                },
                            )))
                            .child(mini_btn(("th-p5", idx), "»").on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let mut next = t_p5.clone();
                                    if adjust_tier_threshold(&mut next, idx, step_small * 5.0) {
                                        this.push_theme(
                                            next,
                                            this.snap.theme.unit_hint_min_div,
                                            this.snap.floor_div,
                                            None,
                                            cx,
                                        );
                                    }
                                },
                            )))
                    })
                    .child(
                        div()
                            .id(("tc-hex", idx))
                            .px(px(7.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .bg(rgb(RECESS_BG))
                            .border_1()
                            .border_color(rgb(if swatches_open { GOLD } else { BORDER }))
                            .hover(|s| s.border_color(rgb(GOLD)))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.expanded_color_tier = if this.expanded_color_tier == Some(idx) {
                                    None
                                } else {
                                    Some(idx)
                                };
                                cx.notify();
                            }))
                            .child(div().size(px(12.0)).rounded_full().bg(rgb(col)))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(11.0))
                                    .text_color(rgb(TEXT_SOFT))
                                    .child(tier.color.to_ascii_uppercase()),
                            ),
                    ),
            )
            // Collapsible 18-swatch color grid (opens cleanly on click)
            .when(swatches_open, |d| {
                d.child(
                    div()
                        .p(px(7.0))
                        .rounded(px(4.0))
                        .bg(rgb(RECESS_BG))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .flex()
                        .flex_wrap()
                        .gap(px(5.0))
                        .children(COLOR_SWATCHES.iter().enumerate().map(|(ci, &hex)| {
                            let selected = tier.color.eq_ignore_ascii_case(hex);
                            let t_c = tiers.to_vec();
                            div()
                                .id(("sw", idx * 32 + ci))
                                .size(px(18.0))
                                .rounded_full()
                                .cursor_pointer()
                                .bg(rgb(parse_hex_u32(hex)))
                                .border_2()
                                .border_color(rgb(if selected { 0xffffff } else { RECESS_BG }))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let mut next = t_c.clone();
                                    if let Some(t) = next.get_mut(idx) {
                                        t.color = hex.to_string();
                                        this.push_theme(
                                            next,
                                            this.snap.theme.unit_hint_min_div,
                                            this.snap.floor_div,
                                            None,
                                            cx,
                                        );
                                    }
                                }))
                        })),
                )
            })
            // Row 3: Font/Icon Size visual progress slider + steppers
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(div().text_size(px(11.0)).text_color(rgb(MUTED)).child("Size"))
                    .child(mini_btn(("sz-m", idx), "−").on_click(cx.listener(
                        move |this, _, _, cx| {
                            let mut next = t_sz_m.clone();
                            if let Some(t) = next.get_mut(idx) {
                                t.size = (t.size - 0.5).clamp(8.0, 24.0);
                                this.push_theme(
                                    next,
                                    this.snap.theme.unit_hint_min_div,
                                    this.snap.floor_div,
                                    None,
                                    cx,
                                );
                            }
                        },
                    )))
                    .child(
                        div()
                            .flex_1()
                            .h(px(6.0))
                            .rounded_full()
                            .bg(rgb(RECESS_BG))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(size_frac))
                                    .rounded_full()
                                    .bg(rgb(GOLD)),
                            ),
                    )
                    .child(mini_btn(("sz-p", idx), "+").on_click(cx.listener(
                        move |this, _, _, cx| {
                            let mut next = t_sz_p.clone();
                            if let Some(t) = next.get_mut(idx) {
                                t.size = (t.size + 0.5).clamp(8.0, 24.0);
                                this.push_theme(
                                    next,
                                    this.snap.theme.unit_hint_min_div,
                                    this.snap.floor_div,
                                    None,
                                    cx,
                                );
                            }
                        },
                    )))
                    .child(
                        div()
                            .w(px(40.0))
                            .flex()
                            .justify_end()
                            .font_family("Consolas")
                            .text_size(px(11.0))
                            .text_color(rgb(TEXT_SOFT))
                            .child(format!("{:.1}px", tier.size)),
                    ),
            )
    }

    // ------------------------------------------------------------------------- Tab 3: Screenshots & Diag

    fn render_diag_tab(&self, cx: &mut Context<Self>) -> Div {
        let modes = [
            (DiagViewMode::Hud, "With HUD"),
            (DiagViewMode::Raw, "Clean Game"),
            (DiagViewMode::Split, "Split Compare"),
        ];

        let split_bounds_down = Rc::clone(&self.diag_split_bounds);
        let split_bounds_move = Rc::clone(&self.diag_split_bounds);

        let stage_body: AnyElement = match self.diag_mode {
            DiagViewMode::Split => {
                if let (Some(hud), Some(raw)) =
                    (self.diag_hud_image.as_ref(), self.diag_raw_image.as_ref())
                {
                    div()
                        .id("split-stage")
                        .w_full()
                        .h_full()
                        .cursor_col_resize()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                let b = split_bounds_down.get();
                                let bw = f32::from(b.size.width);
                                if bw > 20.0 {
                                    this.diag_split_pct =
                                        ((f32::from(ev.position.x) - f32::from(b.origin.x)) / bw)
                                            .clamp(0.02, 0.98);
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            if ev.pressed_button == Some(MouseButton::Left) {
                                let b = split_bounds_move.get();
                                let bw = f32::from(b.size.width);
                                if bw > 20.0 {
                                    this.diag_split_pct =
                                        ((f32::from(ev.position.x) - f32::from(b.origin.x)) / bw)
                                            .clamp(0.02, 0.98);
                                    cx.notify();
                                }
                            }
                        }))
                        .child(render_split_compare_canvas(
                            Arc::clone(hud),
                            Arc::clone(raw),
                            self.diag_split_pct,
                            Rc::clone(&self.diag_split_bounds),
                        ))
                        .into_any_element()
                } else {
                    div()
                        .text_size(px(13.0))
                        .text_color(rgb(MUTED))
                        .child("Capture a diagnostic snapshot (Alt+Shift+F) to use Split Compare.")
                        .into_any_element()
                }
            }
            DiagViewMode::Hud | DiagViewMode::Raw => {
                let target = if self.diag_mode == DiagViewMode::Hud {
                    self.diag_hud_image.as_ref().or(self.diag_raw_image.as_ref())
                } else {
                    self.diag_raw_image.as_ref()
                };
                if let Some(image) = target {
                    div()
                        .id("diag-img-zoom-trigger")
                        .w_full()
                        .h_full()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.lightbox_open = true;
                            this.lightbox_actual_size = false;
                            window.focus(&this.lightbox_focus);
                            cx.notify();
                        }))
                        .child(
                            img(Arc::clone(image))
                                .w_full()
                                .h_full()
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element()
                } else {
                    div()
                        .text_size(px(13.0))
                        .text_color(rgb(MUTED))
                        .child("No diagnostic capture yet. Click Capture Now or press Alt+Shift+F in PoE2.")
                        .into_any_element()
                }
            }
        };

        let preview_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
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
                            .gap(px(12.0))
                            .child(card_heading("Live Capture Preview"))
                            .child(poe_seg().children(modes.into_iter().enumerate().map(
                                |(i, (m, lbl))| {
                                    seg_btn(("dmode", i), lbl, self.diag_mode == m).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.diag_mode = m;
                                            this.reload_diag_assets(false);
                                            cx.notify();
                                        }),
                                    )
                                },
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                poe_primary_btn("diag-cap-now", "Capture Now").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        let _ = this.cmd_tx.send(WebCmd::TakeScreenshot);
                                        this.show_toast("Capturing diagnostic snapshot…", GOLD);
                                        cx.notify();
                                    }),
                                ),
                            )
                            .when(
                                self.diag_mode != DiagViewMode::Split
                                    && (self.diag_hud_image.is_some()
                                        || self.diag_raw_image.is_some()),
                                |d| {
                                    d.child(poe_btn("diag-zoom").child("Zoom").on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.lightbox_open = true;
                                            window.focus(&this.lightbox_focus);
                                            cx.notify();
                                        }),
                                    ))
                                },
                            )
                            .child(poe_btn("diag-open-dir").child("Open Diag Folder").on_click(
                                cx.listener(|this, _, _, _| {
                                    let _ = this.cmd_tx.send(WebCmd::OpenDiagFolder);
                                }),
                            )),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(430.0))
                    .rounded(px(5.0))
                    .bg(rgb(0x090806))
                    .border_1()
                    .border_color(rgb(0x282118))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(stage_body),
            )
            // Fixed nested latest.json metrics bar
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.0))
                    .when(self.diag_json_summary.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(DIM))
                                .child("No diag/latest.json frame summary found yet."),
                        )
                    })
                    .children(self.diag_json_summary.iter().map(|(k, v)| {
                        div()
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(4.0))
                            .bg(rgb(0x100e0b))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().text_size(px(11.0)).text_color(rgb(MUTED)).child(format!("{k}:")))
                            .child(
                                div()
                                    .font_family("Consolas")
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(GOLD_HI))
                                    .child(v.clone()),
                            )
                    })),
            );

        // 2. 2-Pane diag/ File Browser
        let filters = [
            (DiagFileFilter::All, "All"),
            (DiagFileFilter::Images, "Images"),
            (DiagFileFilter::Json, "JSON"),
        ];
        let visible_files: Vec<&DiagFileEntry> = self
            .diag_files
            .iter()
            .filter(|f| match self.diag_file_filter {
                DiagFileFilter::All => true,
                DiagFileFilter::Images => f.kind == "PNG",
                DiagFileFilter::Json => f.kind == "JSON" || f.kind == "JSONL",
            })
            .collect();

        let browser_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(card_heading("Diag Folder Browser"))
                            .child(poe_seg().children(filters.into_iter().enumerate().map(
                                |(i, (f, lbl))| {
                                    seg_btn(("dflt", i), lbl, self.diag_file_filter == f).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.diag_file_filter = f;
                                            cx.notify();
                                        }),
                                    )
                                },
                            ))),
                    )
                    .child(poe_btn("diag-refresh-files").child("Refresh List").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.reload_diag_assets(true);
                            cx.notify();
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.0))
                    .h(px(330.0))
                    // Left file list pane
                    .child(
                        div()
                            .id("diag-file-list")
                            .w(px(290.0))
                            .flex_shrink_0()
                            .h_full()
                            .overflow_y_scroll()
                            .rounded(px(5.0))
                            .bg(rgb(0x0f0d0b))
                            .border_1()
                            .border_color(rgb(0x282118))
                            .p(px(6.0))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .when(visible_files.is_empty(), |d| {
                                d.child(
                                    div()
                                        .p(px(14.0))
                                        .text_size(px(12.0))
                                        .text_color(rgb(DIM))
                                        .child("No matching files in diag/."),
                                )
                            })
                            .children(visible_files.iter().enumerate().map(|(i, f)| {
                                let selected =
                                    self.selected_diag_file.as_deref() == Some(f.name.as_str());
                                let fname = f.name.clone();
                                let tag_col = if f.kind == "PNG" { BLUE } else { GOLD };
                                div()
                                    .id(("dfile", i))
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .border_1()
                                    .bg(rgb(if selected { GOLD_DARK } else { 0x13110e }))
                                    .border_color(rgb(if selected { GOLD } else { 0x221c15 }))
                                    .hover(|s| s.border_color(rgb(BORDER_HI)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_diag_file(&fname);
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .text_color(rgb(if selected {
                                                        GOLD_HI
                                                    } else {
                                                        TEXT_SOFT
                                                    }))
                                                    .truncate()
                                                    .child(f.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(rgb(DIM))
                                                    .child(fmt_bytes(f.size)),
                                            ),
                                    )
                                    .child(status_pill(f.kind, None, tag_col, 0x181410, 0x30271d))
                            })),
                    )
                    // Right preview / JSON viewer pane
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .rounded(px(5.0))
                            .bg(rgb(0x0c0a08))
                            .border_1()
                            .border_color(rgb(0x282118))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(
                                div()
                                    .px(px(12.0))
                                    .py(px(7.0))
                                    .bg(rgb(0x14110e))
                                    .border_b_1()
                                    .border_color(rgb(BORDER))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_size(px(11.5))
                                            .text_color(rgb(GOLD_HI))
                                            .child(
                                                self.selected_diag_file
                                                    .clone()
                                                    .unwrap_or_else(|| "Select a file".into()),
                                            ),
                                    )
                                    .when_some(self.selected_diag_text.clone(), |d, txt| {
                                        d.child(poe_btn("copy-diag-json").child("Copy JSON").on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    txt.clone(),
                                                ));
                                                this.show_toast("Copied JSON to clipboard", GREEN);
                                                cx.notify();
                                            }),
                                        ))
                                    }),
                            )
                            .child(if let Some(ref image) = self.selected_diag_image {
                                div()
                                    .flex_1()
                                    .p(px(8.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        img(Arc::clone(image))
                                            .w_full()
                                            .h_full()
                                            .object_fit(ObjectFit::Contain),
                                    )
                                    .into_any_element()
                            } else if let Some(ref txt) = self.selected_diag_text {
                                div()
                                    .id("diag-json-scroll")
                                    .flex_1()
                                    .overflow_y_scroll()
                                    .p(px(12.0))
                                    .font_family("Consolas")
                                    .text_size(px(11.5))
                                    .text_color(rgb(TEXT_SOFT))
                                    .child(txt.clone())
                                    .into_any_element()
                            } else {
                                div()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.0))
                                    .text_color(rgb(DIM))
                                    .child("Choose a file on the left to inspect it.")
                                    .into_any_element()
                            }),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(preview_card)
            .child(browser_card)
    }

    // ------------------------------------------------------------------------- Tab 4: Map Runs Ledger

    fn render_runs_tab(&self, cx: &mut Context<Self>) -> Div {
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
                format!("Gross {}d · Cost {}d", fmt_div(total_gross), fmt_div(total_cost)),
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
            .child(div().w(px(RUN_TIME_W)).flex_shrink_0().flex().justify_end().child("Active"))
            .child(div().w(px(RUN_GROSS_W)).flex_shrink_0().flex().justify_end().child("Gross"))
            .child(div().w(px(RUN_COST_W)).flex_shrink_0().flex().justify_end().child("Cost"))
            .child(div().w(px(RUN_NET_W)).flex_shrink_0().flex().justify_end().child("Net"))
            .child(div().w(px(RUN_PACE_W)).flex_shrink_0().flex().justify_end().child("Pace"));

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
                            .child("Complete a map and return to your Hideout to record your first run.")
                    } else {
                        div().flex().flex_col().children(runs.iter().rev().take(60).enumerate().map(
                            |(i, run)| {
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
                                    .and_then(|w| w.tier.map(|t| format!("T{t} · {}m", w.mods.len())))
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
                                    .when(expanded, |d| {
                                        d.child(self.render_run_drawer(run))
                                    })
                            },
                        ))
                    }),
            );

        div().flex().flex_col().gap(px(16.0)).child(kpis).child(table_card)
    }

    fn render_run_drawer(&self, run: &poe2_core::state::MapRunRecord) -> Div {
        let mut ws_pills: Vec<AnyElement> = Vec::new();
        let mut ws_mods: Vec<String> = Vec::new();
        if let Some(ref ws) = run.waystone {
            if let Some(t) = ws.tier {
                ws_pills.push(status_pill(&format!("Tier {t}"), None, GOLD_HI, GOLD_DARK, GOLD).into_any_element());
            }
            if let Some(r) = ws.item_rarity {
                ws_pills.push(status_pill(&format!("+{r}% IIR"), None, BLUE, 0x131b24, 0x2c4257).into_any_element());
            }
            if let Some(p) = ws.pack_size {
                ws_pills.push(status_pill(&format!("+{p}% Pack"), None, TEXT_SOFT, 0x171410, BORDER).into_any_element());
            }
            if let Some(m) = ws.monster_rarity {
                ws_pills.push(status_pill(&format!("+{m}% Rares"), None, GOLD_HI, 0x171410, BORDER).into_any_element());
            }
            if let Some(rev) = ws.revives {
                ws_pills.push(status_pill(&format!("{rev} Revives"), None, MUTED, 0x171410, BORDER).into_any_element());
            }
            for m in &ws.mods {
                ws_mods.push(m.text.clone());
            }
        }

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
                    .when(!ws_pills.is_empty(), |d| {
                        d.child(div().flex().flex_wrap().gap(px(5.0)).children(ws_pills))
                    })
                    .when(ws_mods.is_empty() && run.tablets.is_empty(), |d| {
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

    // ------------------------------------------------------------------------- Tab 2: Build & Ctrl+C Sim

    fn save_oauth_pob_inputs(&mut self, cx: &mut Context<Self>) {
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

    fn render_build_tab(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let s = &self.snap.settings;
        let has_client_id = s
            .oauth_client_id
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty());
        let code_focused = self.build_code_focus.is_focused(window);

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
                    .child(div().text_size(px(10.0)).text_color(rgb(DIM)).child(label.to_string()))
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
                                    .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child(
                                        format!(
                                            "{asc}  ·  {}  ·  {} passives",
                                            b.main_skill.as_deref().unwrap_or("No main skill"),
                                            b.allocated_nodes
                                        ),
                                    )),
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
                            .child(stat_chip(&b.dps_label, fmt_comma_int(b.dps.round() as i64), GOLD_HI))
                            .child(stat_chip("Total EHP", fmt_comma_int(b.ehp.round() as i64), 0x6ae682))
                            .child(stat_chip(
                                "Life / ES",
                                format!("{} / {}", b.life.round() as i64, b.energy_shield.round() as i64),
                                TEXT,
                            ))
                            .child(stat_chip("Spirit", format!("{}", b.spirit.round() as i64), 0x7ac7ff))
                            .child(stat_chip("Fire Res", format!("{}%", b.fire_res.round() as i64), if b.fire_res >= 75.0 { 0x6ae682 } else { 0xf26464 }))
                            .child(stat_chip("Cold Res", format!("{}%", b.cold_res.round() as i64), if b.cold_res >= 75.0 { 0x6ae682 } else { 0xf26464 }))
                            .child(stat_chip("Light Res", format!("{}%", b.lightning_res.round() as i64), if b.lightning_res >= 75.0 { 0x6ae682 } else { 0xf26464 }))
                            .child(stat_chip("Chaos Res", format!("{}%", b.chaos_res.round() as i64), if b.chaos_res >= 50.0 { 0x6ae682 } else { 0xc8aa6e })),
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
                    .child("No build loaded yet. Select a local PoB2 build below, paste a share code, or connect GGG OAuth to enable instant Ctrl+C upgrade sims."),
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
                                    "Set your OAuth Client ID in Settings to sync characters directly".into()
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
                            .child("No .xml / .json / .build files found in Documents\\Path of Building (PoE2)\\Builds\\ or %LOCALAPPDATA%\\poe2-ledger\\builds\\")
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
                                    format!("{}… ({} chars)", &self.build_code_buf[..48], self.build_code_buf.len())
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

        // Bottom Left Card: Equipped Items
        let mut gear_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(card_heading("Equipped Gear"));
        if let Some(ref b) = self.snap.active_build {
            if b.items.is_empty() {
                gear_card = gear_card.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(DIM))
                        .child("No equipped gear in this build (e.g. .build planner skeleton). Press Ctrl+C on items in-game and click Equip to populate slots."),
                );
            } else {
                gear_card = gear_card.children(b.items.iter().enumerate().map(|(idx, it)| {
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
                        .bg(rgb(0x100e0b))
                        .border_1()
                        .border_color(rgb(0x241e16))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w(px(96.0))
                                .text_size(px(11.0))
                                .text_color(rgb(MUTED))
                                .child(it.slot.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(r_col))
                                .child(if it.name.is_empty() {
                                    it.base.clone()
                                } else {
                                    it.name.clone()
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
                                            format!("Computing Flux-aware Trade2 for {slot_for_btn} (all prices)…"),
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

        // Bottom Right Card: Last Ctrl+C Upgrade Sim + 1-Click Equip to Build
        let mut sim_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(card_heading("Last Ctrl+C Upgrade Sim"));
        if let Some(ref sim) = self.snap.last_item_sim {
            let c = &sim.card;
            // Refined PoE2 obsidian/antique palette: subtle bronze card border, 3px left accent,
            // muted verdict pill, per-metric delta chips, soft warm amber caveat notes.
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
                    ("PRICE GUIDE", 0x261f12, 0x7a643e, 0xf2d488, 0xd4ad5a)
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
                    .child(div().text_size(px(10.0)).text_color(rgb(DIM)).child(label.to_string()))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(col))
                            .child(val),
                    )
            };

            let mut metrics_row = div()
                .flex()
                .flex_wrap()
                .gap(px(8.0))
                .child(sim_chip("DPS", format!("{:+.1}%", c.dps_pct), delta_col(c.dps_pct, 0.2)))
                .child(sim_chip("EHP", format!("{:+.1}%", c.ehp_pct), delta_col(c.ehp_pct, 0.2)));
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
                    if c.spirit_delta > 0.0 { 0x7ac7ff } else { 0xe09892 },
                ));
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
                                        .child(c.item_title.clone()),
                                )
                                .child(metrics_row)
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
                                                    .child(format!("Tradeoff: {rf}"))
                                            })),
                                    )
                                }),
                        ),
                )
                .child({
                    let can_equip = self.snap.active_build.is_some()
                        && !matches!(c.verdict, poe2_core::models::UpgradeVerdict::PriceCheck);
                    let tip = if can_equip {
                        "Tip: press Ctrl+V in-game to equip copied gear directly"
                    } else {
                        "Local kNN price check (load a build XML above to simulate DPS/EHP upgrades)"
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
                                        this.show_toast("Equipping item into active build…", GOLD);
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
                    .child("Hover any gear item in Path of Exile 2 and press Ctrl+C. poe2-ledger reads the clipboard once, runs pob2-core, and shows the DPS/EHP/Red-Flag upgrade card right next to your cursor."),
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

    // ------------------------------------------------------------------------- Tab 6: Settings

    fn render_settings_tab(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let s = &self.snap.settings;
        let age = fmt_relative_age(self.snap.prices_updated_at);

        // Card 1: League & Market
        let refresh_mins: &[u32] = &[2, 5, 10, 15, 30, 60];
        let league_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(card_heading("League & Market"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child("Active PoE2 League:"))
                    .child(div().flex().flex_wrap().gap(px(6.0)).children(
                        self.snap.available_leagues.iter().enumerate().map(|(i, lg)| {
                            let active = lg == &self.snap.league;
                            let lg_owned = lg.clone();
                            tier_filter_pill(("slg", i), lg, GOLD_HI, active).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let mut p = this.current_settings_payload();
                                    p.league = lg_owned.clone();
                                    this.push_settings(
                                        p,
                                        Some(&format!("Switched league to {lg_owned}")),
                                        cx,
                                    );
                                },
                            ))
                        }),
                    )),
            )
            .child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(4.0))
                    .bg(rgb(0x100e0b))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(TEXT_SOFT))
                                    .child(format!(
                                        "Prices updated {age} ({} items)",
                                        fmt_comma_int(self.snap.price_items as i64)
                                    )),
                            )
                            .child(div().text_size(px(11.0)).text_color(rgb(DIM)).child(
                                "Per-league state saved under %LOCALAPPDATA%\\poe2-ledger\\leagues\\",
                            )),
                    )
                    .child(poe_btn("set-refresh-now").child("Refresh Now").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.snap.prices_refreshing = true;
                            let _ = this.cmd_tx.send(WebCmd::RefreshPrices);
                            this.show_toast("Refreshing poe.ninja prices…", GOLD);
                            cx.notify();
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(MUTED))
                            .child(format!(
                                "Auto Price Refresh Interval ({} min):",
                                s.price_refresh_minutes
                            )),
                    )
                    .child(poe_seg().children(refresh_mins.iter().enumerate().map(|(i, &m)| {
                        seg_btn(("rmin", i), &format!("{m}m"), s.price_refresh_minutes == m)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let mut p = this.current_settings_payload();
                                p.price_refresh_minutes = m;
                                this.push_settings(p, None, cx);
                            }))
                    }))),
            );

        // Card 2: Active Features (with genuine 38×21 sliding pill toggle switches)
        let features: &[(&str, &str, bool)] = &[
            ("Stash Tab Pricing (on Scan)", "Draw Divine overlays on specialty stash tabs when triggered", s.auto_stash),
            ("Ctrl+C Upgrade Sim (pob2)", "Run 1 clipboard read on Ctrl+C to show DPS/EHP upgrade card", s.enable_ctrl_c_sim),
            ("Map Runs Ledger (Client.txt)", "Track Client.txt areas and manual hideout bag loot deltas", s.auto_map_runs),
            ("Tooltip Cutout on Scan", "Carve tooltips visible in the scanned frame out of the HUD", s.tooltip_cutout),
            ("Rare Check (Alt+C)", "Price copied rares via Trade2 + optional PoB2 (1 read/press)", s.enable_rare_check),
            ("Trade In-Person Mode", "Prefer live in-person listings for Trade2", s.trade_in_person),
            ("Start Minimized to Tray", "Launch silently into the Windows System Tray", s.start_minimized),
        ];
        let features_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(card_heading("Active Features"))
            .children(features.iter().enumerate().map(|(i, (title, desc, on))| {
                let enabled = *on;
                div()
                    .id(("ft-row", i))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .bg(rgb(0x100e0b))
                    .border_1()
                    .border_color(rgb(0x282118))
                    .hover(|st| st.border_color(rgb(BORDER_HI)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut p = this.current_settings_payload();
                        match i {
                            0 => p.auto_stash = !p.auto_stash,
                            1 => p.enable_ctrl_c_sim = !p.enable_ctrl_c_sim,
                            2 => p.auto_map_runs = !p.auto_map_runs,
                            3 => p.tooltip_cutout = !p.tooltip_cutout,
                            4 => p.enable_rare_check = !p.enable_rare_check,
                            5 => p.trade_in_person = !p.trade_in_person,
                            6 => p.start_minimized = !p.start_minimized,
                            _ => {}
                        }
                        this.push_settings(p, None, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(TEXT))
                                    .child(*title),
                            )
                            .child(div().text_size(px(11.0)).text_color(rgb(DIM)).child(*desc)),
                    )
                    .child(poe_toggle_switch(enabled))
            }));

        // Card 3: Manual Scan Hotkey & Language (GGG Developer Policy compliant)
        let active_scan_key = ScanKey::parse(&s.scan_key);
        let perf_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(card_heading("Scan Hotkey & Language"))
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
                            .child(div().text_size(px(12.5)).text_color(rgb(TEXT)).child("OCR Language"))
                            .child(div().text_size(px(11.0)).text_color(rgb(DIM)).child("Windows WinRT OCR & item dictionary")),
                    )
                    .child(
                        poe_seg()
                            .child(
                                seg_btn("lang-en", "English (EN)", s.language != "de").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        let mut p = this.current_settings_payload();
                                        p.language = "en".into();
                                        this.push_settings(p, Some("OCR language: English"), cx);
                                    }),
                                ),
                            )
                            .child(
                                seg_btn("lang-de", "Deutsch (DE)", s.language == "de").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        let mut p = this.current_settings_payload();
                                        p.language = "de".into();
                                        this.push_settings(p, Some("OCR language: Deutsch"), cx);
                                    }),
                                ),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(6.0))
                    .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child(format!(
                        "Manual Screen Scan Hotkey (active: {}):",
                        active_scan_key.as_str()
                    )))
                    .child(poe_seg().children(ScanKey::ALL.iter().enumerate().map(|(i, &key)| {
                        let lbl = key.as_str();
                        seg_btn(("skey", i), lbl, active_scan_key == key).on_click(cx.listener(
                            move |this, _, _, cx| {
                                let mut p = this.current_settings_payload();
                                p.scan_key = lbl.to_string();
                                this.push_settings(
                                    p,
                                    Some(&format!("Manual scan hotkey set to {lbl}")),
                                    cx,
                                );
                            },
                        ))
                    }))),
            )
            .child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(4.0))
                    .bg(rgb(0x100e0b))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(GOLD_HI))
                            .child("GGG Developer Policy Compliant (Manual Trigger Only)"),
                    )
                    .child(div().text_size(px(11.0)).text_color(rgb(DIM)).child(
                        "Strictly 1 screen capture per manual key press — zero background polling. Overlay auto-clears when you move (WASD / click-to-move), press Esc, Alt-Tab, or change zones.",
                    )),
            );

        // Card 4: GGG OAuth 2.1, PoB2 Engine & Storage
        let cid_focused = self.oauth_client_id_focus.is_focused(window);
        let port_focused = self.oauth_port_focus.is_focused(window);
        let path_focused = self.oauth_path_focus.is_focused(window);
        let exe_focused = self.pob2_exe_focus.is_focused(window);
        let preview_port = self
            .oauth_port_buf
            .trim()
            .parse::<u16>()
            .unwrap_or(s.oauth_redirect_port);
        let preview_uri =
            poe2_core::oauth::build_redirect_uri(preview_port, &self.oauth_path_buf);

        let pob_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(card_heading("GGG OAuth & PoB2 Engine"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(MUTED))
                            .child("GGG OAuth Client ID (optional — enter your own registered client ID):"),
                    )
                    .child(
                        div()
                            .id("set-oauth-cid")
                            .track_focus(&self.oauth_client_id_focus)
                            .h(px(30.0))
                            .px(px(10.0))
                            .rounded(px(4.0))
                            .bg(rgb(0x0d0b09))
                            .border_1()
                            .border_color(rgb(if cid_focused { GOLD } else { BORDER }))
                            .flex()
                            .items_center()
                            .cursor_text()
                            .on_click(cx.listener(|this, _, window, cx| {
                                window.focus(&this.oauth_client_id_focus);
                                cx.notify();
                            }))
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                                if handle_text_input_key(ev, &mut this.oauth_client_id_buf, window, cx) {
                                    this.save_oauth_pob_inputs(cx);
                                }
                            }))
                            .child(if self.oauth_client_id_buf.is_empty() {
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(DIM))
                                    .child("Not configured (click to type or Ctrl+V paste)")
                            } else {
                                div()
                                    .text_size(px(11.5))
                                    .text_color(rgb(TEXT))
                                    .child(self.oauth_client_id_buf.clone())
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(120.0))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.0)).text_color(rgb(MUTED)).child("Redirect Port:"))
                            .child(
                                div()
                                    .id("set-oauth-port")
                                    .track_focus(&self.oauth_port_focus)
                                    .h(px(28.0))
                                    .px(px(8.0))
                                    .rounded(px(4.0))
                                    .bg(rgb(0x0d0b09))
                                    .border_1()
                                    .border_color(rgb(if port_focused { GOLD } else { BORDER }))
                                    .flex()
                                    .items_center()
                                    .cursor_text()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        window.focus(&this.oauth_port_focus);
                                        cx.notify();
                                    }))
                                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                                        if handle_text_input_key(ev, &mut this.oauth_port_buf, window, cx) {
                                            this.save_oauth_pob_inputs(cx);
                                        }
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(rgb(TEXT))
                                            .child(self.oauth_port_buf.clone()),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(div().text_size(px(11.0)).text_color(rgb(MUTED)).child("Callback Path:"))
                            .child(
                                div()
                                    .id("set-oauth-path")
                                    .track_focus(&self.oauth_path_focus)
                                    .h(px(28.0))
                                    .px(px(8.0))
                                    .rounded(px(4.0))
                                    .bg(rgb(0x0d0b09))
                                    .border_1()
                                    .border_color(rgb(if path_focused { GOLD } else { BORDER }))
                                    .flex()
                                    .items_center()
                                    .cursor_text()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        window.focus(&this.oauth_path_focus);
                                        cx.notify();
                                    }))
                                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                                        if handle_text_input_key(ev, &mut this.oauth_path_buf, window, cx) {
                                            this.save_oauth_pob_inputs(cx);
                                        }
                                    }))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(rgb(TEXT))
                                            .child(self.oauth_path_buf.clone()),
                                    ),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(rgb(DIM))
                    .child(format!("Callback URI: {preview_uri}")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child("pob2.exe Path (leave blank to auto-detect):"))
                    .child(
                        div()
                            .id("set-pob2-exe")
                            .track_focus(&self.pob2_exe_focus)
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(4.0))
                            .bg(rgb(0x0d0b09))
                            .border_1()
                            .border_color(rgb(if exe_focused { GOLD } else { BORDER }))
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .cursor_text()
                            .on_click(cx.listener(|this, _, window, cx| {
                                window.focus(&this.pob2_exe_focus);
                                cx.notify();
                            }))
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                                if handle_text_input_key(ev, &mut this.pob2_exe_buf, window, cx) {
                                    this.save_oauth_pob_inputs(cx);
                                }
                            }))
                            .child(if self.pob2_exe_buf.is_empty() {
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(DIM))
                                    .child(
                                        self.snap
                                            .pob2_exe_detected
                                            .as_deref()
                                            .map(|p| format!("Auto: {p}"))
                                            .unwrap_or_else(|| "Not found — paste path to pob2.exe".into()),
                                    )
                            } else {
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(TEXT))
                                    .child(self.pob2_exe_buf.clone())
                            }),
                    ),
            )
            .child(path_readout_row(
                "Data Dir",
                &self.state_dir.display().to_string(),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(poe_btn("set-open-data").child("Open Data Folder").on_click(
                        cx.listener(|this, _, _, _| {
                            let _ = this.cmd_tx.send(WebCmd::OpenDataFolder);
                        }),
                    ))
                    .child(
                        poe_primary_btn("set-save-oauth", "Save OAuth & PoB2").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.save_oauth_pob_inputs(cx);
                            }),
                        ),
                    ),
            );

        // Full-width Hotkeys Reference card with beveled <kbd> keycaps
        let hotkeys_card = poe_card()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(card_heading("In-Game Hotkeys (Focus-Gated to PoE2)"))
            .child(
                div()
                    .grid()
                    .grid_cols(4)
                    .gap(px(10.0))
                    .child(hotkey_tile(active_scan_key.keycap_parts(), "Scan Stash & Bag", "1 manual screen capture -> price overlay & ledger"))
                    .child(hotkey_tile(&["Ctrl", "C"], "Instant Upgrade Sim", "1 clipboard read -> pob2 DPS/EHP/Red-Flag card"))
                    .child(hotkey_tile(&["Ctrl", "V"], "Equip Item to Build", "If clipboard has PoE2 gear, commits it into active build"))
                    .child(hotkey_tile(&["WASD", "Esc"], "Dismiss Overlay", "Auto-clears on movement, click-to-move, Esc, or zone")),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap(px(16.0))
                    .child(league_card)
                    .child(features_card)
                    .child(perf_card)
                    .child(pob_card),
            )
            .child(hotkeys_card)
    }

    // ------------------------------------------------------------------------- Lightbox & Toast Overlays

    fn render_lightbox_overlay(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.lightbox_open {
            return None;
        }
        let target = if self.diag_mode == DiagViewMode::Raw {
            self.diag_raw_image.as_ref()
        } else {
            self.diag_hud_image.as_ref()
        }?;

        Some(
            div()
                .id("lightbox-backdrop")
                .track_focus(&self.lightbox_focus)
                .absolute()
                .inset_0()
                .bg(rgba(0x050403eb))
                .p(px(20.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" {
                        this.lightbox_open = false;
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_family("Georgia")
                                .text_size(px(15.0))
                                .text_color(rgb(GOLD_HI))
                                .child(if self.diag_mode == DiagViewMode::Raw {
                                    "latest.png (Clean Game)"
                                } else {
                                    "latest_hud.png (With HUD)"
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    poe_btn("lb-scale")
                                        .child(if self.lightbox_actual_size {
                                            "Fit to Window"
                                        } else {
                                            "1:1 Actual Size"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.lightbox_actual_size = !this.lightbox_actual_size;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    poe_primary_btn("lb-close", "Close [Esc]").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.lightbox_open = false;
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("lb-img-scroll")
                        .flex_1()
                        .overflow_scroll()
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.lightbox_open = false;
                            cx.notify();
                        }))
                        .child(if self.lightbox_actual_size {
                            img(Arc::clone(target)).into_any_element()
                        } else {
                            img(Arc::clone(target))
                                .w_full()
                                .h_full()
                                .object_fit(ObjectFit::Contain)
                                .into_any_element()
                        }),
                ),
        )
    }

    fn render_toast(&self) -> Option<Div> {
        let (msg, accent, until) = self.toast.as_ref()?;
        if Instant::now() >= *until {
            return None;
        }
        Some(
            div()
                .absolute()
                .right(px(22.0))
                .bottom(px(22.0))
                .px(px(14.0))
                .py(px(9.0))
                .rounded(px(5.0))
                .bg(rgb(0x16130f))
                .border_1()
                .border_color(rgb(*accent))
                .shadow(vec![BoxShadow {
                    color: rgba(0x000000aa).into(),
                    offset: point(px(0.0), px(8.0)),
                    blur_radius: px(24.0),
                    spread_radius: px(0.0),
                }])
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().size(px(7.0)).rounded_full().bg(rgb(*accent)))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(TEXT))
                        .child(msg.clone()),
                ),
        )
    }
}

impl Render for LedgerApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active_body = match self.active_tab {
            ActiveTab::Stash => self.render_stash_tab(window, cx),
            ActiveTab::Build => self.render_build_tab(window, cx),
            ActiveTab::CraftLab => crate::gpui_craft_lab::render_craft_lab_tab(self, cx),
            ActiveTab::Merchant => crate::gpui_merchant::render_merchant_tab(self, cx),
            ActiveTab::Theme => self.render_theme_tab(cx),
            ActiveTab::Diag => self.render_diag_tab(cx),
            ActiveTab::Runs => self.render_runs_tab(cx),
            ActiveTab::Settings => self.render_settings_tab(window, cx),
        };

        let mut root = div()
            .relative()
            .size_full()
            .bg(linear_gradient(
                180.0,
                linear_color_stop(rgb(0x13100b), 0.0),
                linear_color_stop(rgb(BG), 0.45),
            ))
            .font_family("Segoe UI")
            .text_color(rgb(TEXT))
            .flex()
            .flex_col()
            .child(self.render_top_status_bar(cx))
            .child(
                div()
                    .id("main-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(1400.0))
                            .mx_auto()
                            .px(px(20.0))
                            .pt(px(16.0))
                            .pb(px(48.0))
                            .flex()
                            .flex_col()
                            .gap(px(16.0))
                            .child(self.render_hero_frame(cx))
                            .child(active_body),
                    ),
            );

        if let Some(lb) = self.render_lightbox_overlay(cx) {
            root = root.child(lb);
        }
        if let Some(toast) = self.render_toast() {
            root = root.child(toast);
        }
        root
    }
}

// ----------------------------------------------------------------------------- PoE2 UI Primitives

fn poe_card() -> Div {
    div()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(CARD_TOP), 0.0),
            linear_color_stop(rgb(CARD_BOT), 1.0),
        ))
        .border_1()
        .border_color(rgb(BORDER))
        .rounded(px(6.0))
        .p(px(18.0))
        .shadow(vec![BoxShadow {
            color: rgba(0x00000052).into(),
            offset: point(px(0.0), px(6.0)),
            blur_radius: px(20.0),
            spread_radius: px(0.0),
        }])
}

fn card_heading(title: &str) -> Div {
    div()
        .font_family("Georgia")
        .text_size(px(16.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(title.to_string())
}

fn poe_seg() -> Div {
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

fn seg_btn(id: impl Into<ElementId>, label: &str, active: bool) -> Stateful<Div> {
    let base = div()
        .id(id)
        .px(px(10.0))
        .py(px(3.5))
        .rounded(px(3.0))
        .cursor_pointer()
        .border_1()
        .text_size(px(11.5))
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

fn poe_btn(id: impl Into<ElementId>) -> Stateful<Div> {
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
        .text_size(px(12.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .hover(|s| {
            s.border_color(rgb(GOLD))
                .text_color(rgb(GOLD_HI))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(rgb(0x2b241a), 0.0),
                    linear_color_stop(rgb(0x1d1812), 1.0),
                ))
        })
}

fn poe_primary_btn(id: impl Into<ElementId>, label: &str) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(11.0))
        .py(px(5.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(0x3b2f1c), 0.0),
            linear_color_stop(rgb(0x261e12), 1.0),
        ))
        .border_1()
        .border_color(rgb(GOLD))
        .text_size(px(12.0))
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

fn mini_btn(id: impl Into<ElementId>, label: &str) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(22.0))
        .h(px(22.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .bg(rgb(CARD_2))
        .border_1()
        .border_color(rgb(BORDER))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.0))
        .text_color(rgb(TEXT_SOFT))
        .hover(|s| s.border_color(rgb(GOLD)).text_color(rgb(GOLD_HI)))
        .child(SharedString::from(label.to_string()))
}

fn glow_dot(color: u32) -> Div {
    div()
        .size(px(7.0))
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

fn status_pill(
    text: &str,
    dot_color: Option<u32>,
    fg: u32,
    bg_hex: u32,
    border_hex: u32,
) -> Div {
    div()
        .px(px(8.5))
        .py(px(2.5))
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

fn tier_filter_pill(
    id: impl Into<ElementId>,
    label: &str,
    accent: u32,
    active: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(9.0))
        .py(px(3.5))
        .rounded_full()
        .cursor_pointer()
        .border_1()
        .bg(if active {
            rgba((accent << 8) | 0x26)
        } else {
            rgb(0x171410)
        })
        .border_color(rgb(if active { accent } else { BORDER }))
        .text_size(px(11.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(rgb(if active { accent } else { MUTED }))
        .hover(|s| s.border_color(rgb(accent)))
        .child(SharedString::from(label.to_string()))
}

fn col_sort_btn(id: impl Into<ElementId>, label: &str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(if active { GOLD_HI } else { MUTED }))
        .hover(|s| s.text_color(rgb(GOLD_HI)))
        .child(SharedString::from(label.to_string()))
}

fn kpi_rich_card(label: &str, value: String, color: u32, subtitle: String) -> Div {
    poe_card()
        .p(px(15.0))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(label.to_string()),
        )
        .child(
            div()
                .text_size(px(21.0))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(color))
                .child(value),
        )
        .child(div().text_size(px(11.5)).text_color(rgb(DIM)).child(subtitle))
}

fn poe_toggle_switch(on: bool) -> Div {
    div()
        .w(px(38.0))
        .h(px(21.0))
        .p(px(2.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(rgb(if on { GOLD_DARK } else { 0x15120f }))
        .border_1()
        .border_color(rgb(if on { GOLD } else { BORDER }))
        .flex()
        .items_center()
        .when(on, |d| d.justify_end())
        .when(!on, |d| d.justify_start())
        .child(
            div()
                .size(px(15.0))
                .rounded_full()
                .bg(rgb(if on { GOLD_HI } else { 0x6f675a })),
        )
}

fn path_readout_row(label: &str, path: &str) -> Div {
    div()
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(4.0))
        .bg(rgb(0x100e0b))
        .border_1()
        .border_color(rgb(0x282118))
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(68.0))
                .flex_shrink_0()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family("Consolas")
                .text_size(px(11.0))
                .text_color(rgb(TEXT_SOFT))
                .truncate()
                .child(path.to_string()),
        )
}

fn poe_kbd(key: &str) -> Div {
    div()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(0x262019), 0.0),
            linear_color_stop(rgb(0x171410), 1.0),
        ))
        .border_1()
        .border_b_2()
        .border_color(rgb(BORDER_HI))
        .font_family("Consolas")
        .text_size(px(11.5))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(GOLD_HI))
        .child(key.to_string())
}

fn hotkey_tile(keys: &[&str], title: &str, desc: &str) -> Div {
    let mut key_row = div().flex().items_center().gap(px(4.0));
    for (i, k) in keys.iter().enumerate() {
        if i > 0 {
            key_row = key_row.child(div().text_size(px(11.0)).text_color(rgb(DIM)).child("+"));
        }
        key_row = key_row.child(poe_kbd(k));
    }
    div()
        .p(px(12.0))
        .rounded(px(5.0))
        .bg(rgb(0x100e0b))
        .border_1()
        .border_color(rgb(0x282118))
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(key_row)
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(title.to_string()),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(DIM))
                .child(desc.to_string()),
        )
}

// ----------------------------------------------------------------------------- Data & IO Helpers

pub(crate) fn resolve_tier_index(tiers: &[HudTier], value_div: f64) -> usize {
    let mut best = 0usize;
    for (idx, tier) in tiers.iter().enumerate() {
        if value_div + 1e-9 >= tier.min_div {
            best = idx;
        }
    }
    best
}

fn build_spline_points_and_ticks(
    raw: &[(chrono::DateTime<Utc>, f64)],
    range: ChartRange,
) -> (Vec<SplinePoint>, Vec<(f32, String)>) {
    if raw.is_empty() {
        return (Vec::new(), Vec::new());
    }
    // Downsample gently to at most 80 smooth points while preserving endpoints
    let sampled: Vec<(chrono::DateTime<Utc>, f64)> = if raw.len() <= 80 {
        raw.to_vec()
    } else {
        let mut out = Vec::with_capacity(80);
        let step = (raw.len() - 1) as f64 / 79.0;
        for i in 0..80 {
            let idx = (i as f64 * step).round() as usize;
            out.push(raw[idx.min(raw.len() - 1)]);
        }
        out
    };

    let t0 = sampled.first().unwrap().0.timestamp_millis();
    let t1 = sampled.last().unwrap().0.timestamp_millis();
    let span = (t1 - t0).max(1) as f64;
    let fmt = match range {
        ChartRange::All => "%b %d %H:%M",
        _ => "%H:%M",
    };

    let pts = sampled
        .iter()
        .enumerate()
        .map(|(i, (ts, val))| {
            let x_norm = if sampled.len() == 1 {
                0.5
            } else if t1 == t0 {
                i as f32 / (sampled.len() - 1) as f32
            } else {
                ((ts.timestamp_millis() - t0) as f64 / span).clamp(0.0, 1.0) as f32
            };
            let label = ts.with_timezone(&Local).format(fmt).to_string();
            SplinePoint {
                x_norm,
                value: *val,
                label,
            }
        })
        .collect();
    let x_ticks = build_uniform_x_ticks(t0, t1, fmt, 5);
    (pts, x_ticks)
}

fn load_png_image(path: &Path) -> Option<Arc<Image>> {
    let bytes = std::fs::read(path).ok().filter(|b| !b.is_empty())?;
    let format = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg" | "jpeg") => ImageFormat::Jpeg,
        Some("webp") => ImageFormat::Webp,
        _ => ImageFormat::Png,
    };
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

fn scan_diag_dir(dir: &Path) -> Vec<DiagFileEntry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for e in entries.flatten() {
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let Some(name) = e.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
            .unwrap_or(0);
        let kind = match Path::new(&name)
            .extension()
            .and_then(|x| x.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("png" | "jpg" | "jpeg" | "webp") => "PNG",
            Some("json") => "JSON",
            Some("jsonl") => "JSONL",
            _ => "FILE",
        };
        files.push(DiagFileEntry {
            name,
            size: meta.len(),
            modified_ms,
            kind,
        });
    }
    files.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| a.name.cmp(&b.name))
    });
    files
}

/// Parse `diag/latest.json` supporting its real nested `window` + `report` schema.
pub(crate) fn parse_diag_summary_json(raw: &str) -> Vec<(String, String)> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    if let Some(w) = val.get("window")
        && let (Some(ww), Some(wh)) = (
            w.get("width").and_then(|v| v.as_u64()),
            w.get("height").and_then(|v| v.as_u64()),
        )
    {
        out.push(("Resolution".into(), format!("{ww}×{wh}")));
    }

    let report = val.get("report").unwrap_or(&val);
    if let Some(kind) = report
        .get("stash_detected")
        .and_then(|sd| sd.get("kind").and_then(|k| k.as_str()).or_else(|| sd.as_str()))
    {
        out.push(("Stash Tab".into(), kind.to_string()));
    }
    if let Some(slots) = report.get("stash_present_slots").and_then(|v| v.as_u64()) {
        out.push(("Present Slots".into(), slots.to_string()));
    }
    if let Some(labels) = report.get("last_scene_labels").and_then(|v| v.as_u64()) {
        out.push(("HUD Labels".into(), labels.to_string()));
    } else if let Some(arr) = report.get("last_scene_labels").and_then(|v| v.as_array()) {
        out.push(("HUD Labels".into(), arr.len().to_string()));
    }
    if let Some(items) = report.get("price_book_items").and_then(|v| v.as_u64()) {
        out.push(("Priced Catalog".into(), fmt_comma_int(items as i64)));
    }
    if let Some(ms) = val.get("draw_ms").and_then(|v| v.as_u64()) {
        out.push(("Draw".into(), format!("{ms}ms")));
    }
    if let Some(ts) = val.get("captured_at").or_else(|| val.get("timestamp")).and_then(|v| v.as_str()) {
        out.push(("Captured".into(), ts.chars().take(19).collect()));
    }
    out
}

fn read_diag_summary(path: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(path)
        .map(|raw| parse_diag_summary_json(&raw))
        .unwrap_or_default()
}

fn handle_text_input_key(
    ev: &KeyDownEvent,
    buf: &mut String,
    window: &mut Window,
    cx: &mut Context<LedgerApp>,
) -> bool {
    let ks = &ev.keystroke;
    if ks.modifiers.control && ks.key.eq_ignore_ascii_case("v") {
        if let Some(txt) = cx.read_from_clipboard().and_then(|c| c.text()) {
            buf.push_str(txt.trim());
            cx.notify();
        }
        cx.stop_propagation();
        return false;
    }
    if ks.modifiers.control && ks.key.eq_ignore_ascii_case("a") {
        buf.clear();
        cx.notify();
        cx.stop_propagation();
        return false;
    }
    match ks.key.as_str() {
        "enter" => {
            cx.stop_propagation();
            return true;
        }
        "backspace" => {
            if ks.modifiers.control {
                buf.clear();
            } else {
                buf.pop();
            }
            cx.notify();
            cx.stop_propagation();
        }
        "escape" => {
            window.blur();
            cx.notify();
            cx.stop_propagation();
        }
        "space" if !ks.modifiers.control && !ks.modifiers.alt => {
            buf.push(' ');
            cx.notify();
            cx.stop_propagation();
        }
        _ if !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.platform => {
            if let Some(ch) = ks.key_char.as_deref()
                && !ch.chars().any(char::is_control)
            {
                buf.push_str(ch);
                cx.notify();
                cx.stop_propagation();
            }
        }
        _ => {}
    }
    false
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
    fn parse_diag_summary_reads_nested_window_and_report_schema() {
        let sample = r#"{
            "captured_at": "2026-12-06T01:12:34Z",
            "window": { "width": 2560, "height": 1440 },
            "report": {
                "stash_detected": { "kind": "Orbs" },
                "stash_present_slots": 39,
                "last_scene_labels": 39,
                "price_book_items": 1031
            }
        }"#;
        let metrics = parse_diag_summary_json(sample);
        assert!(metrics.iter().any(|(k, v)| k == "Resolution" && v == "2560×1440"));
        assert!(metrics.iter().any(|(k, v)| k == "Stash Tab" && v == "Orbs"));
        assert!(metrics.iter().any(|(k, v)| k == "Present Slots" && v == "39"));
        assert!(metrics.iter().any(|(k, v)| k == "HUD Labels" && v == "39"));
        assert!(metrics.iter().any(|(k, v)| k == "Priced Catalog" && v == "1,031"));
    }
}
