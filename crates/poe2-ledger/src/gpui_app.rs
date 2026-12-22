//! Native Rust GPUI (`gpui 0.2.2`) Companion UI for `PoE2 Crafting Bench`.
//!
//! Renders all Companion tabs on the GPU (Direct3D 11.1) with zero Chromium/WebView2
//! child processes, matching the dark-fantasy PoE2 aesthetic and layout craft while
//! keeping idle/hidden rendering at 0 FPS.

#![cfg(windows)]

use crate::gpui_charts::{CornerPos, render_baroque_corner, render_split_compare_canvas};
use crate::gpui_ledger::{ChartRange, StashSortCol, StashViewMode};
use crate::theme_presets::{
    COLOR_SWATCHES, SIM_ITEMS, add_tier, adjust_tier_threshold, build_theme_payload,
    built_in_presets, cycle_tier_label, fmt_bytes, fmt_comma_int, fmt_compact_num, fmt_div,
    fmt_relative_age, item_monogram, parse_hex_u32, remove_tier,
};
use crate::web::{CompanionSnapshot, SettingsUpdatePayload, WebCmd};
use gpui::{
    AnyElement, Bounds, BoxShadow, ClipboardItem, Context, Div, ElementId, FocusHandle, FontWeight,
    Image, ImageFormat, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit,
    Pixels, SharedString, Stateful, Window, div, img, linear_color_stop, linear_gradient, point,
    prelude::*, px, relative, rgb, rgba,
};
use poe2_core::state::{HudTier, MAX_HUD_TIERS};
use poe2_win::input::ScanKey;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, UNIX_EPOCH};

// ----------------------------------------------------------------------------- PoE2 Design Tokens

pub(crate) const BG: u32 = 0x0a0908;
pub(crate) const TOPBAR_BG: u32 = 0x0c0a09;
pub(crate) const CARD_TOP: u32 = 0x151310;
pub(crate) const CARD_BOT: u32 = 0x110f0c;
pub(crate) const CARD_2: u32 = 0x1b1713;
pub(crate) const RECESS_BG: u32 = 0x0d0b09;
pub(crate) const BORDER: u32 = 0x32291e;
pub(crate) const BORDER_HI: u32 = 0x665236;
pub(crate) const HERO_BDR: u32 = 0x6b5638;
pub(crate) const GOLD: u32 = 0xc8aa6e;
pub(crate) const GOLD_HI: u32 = 0xf0d79e;
pub(crate) const GOLD_DIM: u32 = 0x7f6a44;
pub(crate) const GOLD_DARK: u32 = 0x2b2318;
pub(crate) const TEXT: u32 = 0xece6da;
pub(crate) const TEXT_SOFT: u32 = 0xcfc6b6;
pub(crate) const MUTED: u32 = 0x93897a;
pub(crate) const DIM: u32 = 0x6c6356;
pub(crate) const GREEN: u32 = 0x4df273;
pub(crate) const RED: u32 = 0xe86868;
pub(crate) const AMBER: u32 = 0xf0b94a;
pub(crate) const BLUE: u32 = 0x7ab8e8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveTab {
    CraftLab,
    CraftSim,
    Merchant,
    Market,
    Stash,
    Build,
    Theme,
    Diag,
    Runs,
    Settings,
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
    hud_pob2_upgrade_enabled: bool,
    craft_stash_scanning: bool,
    craft_stash_status: Option<String>,
    craft_stash_seq: u64,
    merchant_refreshing: bool,
    merchant_status: Option<String>,
    merchant_seq: u64,
    ange_connected: bool,
    ange_logging_in: bool,
    ange_refreshing: bool,
    ange_status: Option<String>,
    ange_seq: u64,
    trades_scanning: bool,
    trades_status: Option<String>,
    trades_seq: u64,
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
            hud_pob2_upgrade_enabled: s.hud_pob2_upgrade_enabled,
            craft_stash_scanning: s.craft_stash_scanning,
            craft_stash_status: s.craft_stash_status.clone(),
            craft_stash_seq: s.craft_stash_seq,
            merchant_refreshing: s.merchant_refreshing,
            merchant_status: s.merchant_status.clone(),
            merchant_seq: s.merchant_seq,
            ange_connected: s.ange_connected,
            ange_logging_in: s.ange_logging_in,
            ange_refreshing: s.ange_refreshing,
            ange_status: s.ange_status.clone(),
            ange_seq: s.ange_seq,
            trades_scanning: s.trades_scanning,
            trades_status: s.trades_status.clone(),
            trades_seq: s.trades_seq,
        }
    }
}

pub struct LedgerApp {
    pub(crate) snap_shared: Arc<Mutex<CompanionSnapshot>>,
    item_icons: Arc<HashMap<String, PathBuf>>,
    item_icons_norm: HashMap<String, PathBuf>,
    pub(crate) state_dir: PathBuf,
    pub(crate) cmd_tx: mpsc::Sender<WebCmd>,

    pub(crate) snap: CompanionSnapshot,
    last_fp: SnapshotFingerprint,
    pub(crate) active_tab: ActiveTab,
    last_seen_craft_solved_key: Option<(u64, String)>,
    pub(crate) craft_lab_ui: crate::gpui_craft_lab::CraftLabUiState,
    pub(crate) sim_ui: crate::gpui_sim::CraftSimUiState,
    pub(crate) merchant_ui: crate::gpui_merchant::MerchantUiState,
    pub(crate) market_ui: crate::gpui_market::MarketUiState,
    pub(crate) market_search_focus: FocusHandle,
    pub(crate) trades_ui: crate::gpui_trades::TradesUiState,
    pub(crate) trades_search_focus: FocusHandle,

    // Stash Tracker state (rendered in gpui_ledger.rs)
    pub(crate) stash_mode: StashViewMode,
    pub(crate) sort_col: StashSortCol,
    pub(crate) sort_asc: bool,
    pub(crate) chart_range: ChartRange,
    pub(crate) chart_hover_idx: Option<usize>,
    pub(crate) chart_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) donut_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) donut_hover_tab: Option<String>,
    pub(crate) selected_tab_filter: Option<String>,
    pub(crate) selected_tier_filter: Option<usize>,
    pub(crate) show_value_filters: bool,
    pub(crate) min_total_div: f64,
    pub(crate) min_unit_div: f64,
    pub(crate) show_all_rows: bool,
    pub(crate) show_muted_rows: bool,
    pub(crate) collapsed_tabs: HashSet<String>,
    pub(crate) muted_items: HashSet<(String, String)>,
    pub(crate) search_focus: FocusHandle,
    pub(crate) search_query: String,

    // Tab: HUD Colors & Thresholds
    expanded_color_tier: Option<usize>,

    // Tab: Screenshots & Diag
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

    // Map Runs state (rendered in gpui_maps.rs)
    pub(crate) expanded_run_id: Option<String>,

    // Build & Settings OAuth/PoB2 inputs (rendered in gpui_build.rs & Settings)
    pub(crate) build_code_focus: FocusHandle,
    pub(crate) build_code_buf: String,
    pub(crate) oauth_client_id_focus: FocusHandle,
    pub(crate) oauth_client_id_buf: String,
    pub(crate) oauth_port_focus: FocusHandle,
    pub(crate) oauth_port_buf: String,
    pub(crate) oauth_path_focus: FocusHandle,
    pub(crate) oauth_path_buf: String,
    pub(crate) pob2_exe_focus: FocusHandle,
    pub(crate) pob2_exe_buf: String,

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
        let market_search_focus = cx.focus_handle();
        let trades_search_focus = cx.focus_handle();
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

        let initial_craft_solved_key = initial_snap
            .craft_lab
            .as_ref()
            .and_then(|c| c.history.first().map(|h| (h.id, h.at_utc.clone())));

        let mut item_icons_norm = HashMap::with_capacity(item_icons.len());
        for (k, v) in item_icons.iter() {
            let nk = poe2_core::icons::normalize_icon_key(k);
            if !nk.is_empty() {
                item_icons_norm.entry(nk).or_insert_with(|| v.clone());
            }
        }
        Self {
            snap_shared,
            item_icons,
            item_icons_norm,
            state_dir,
            cmd_tx,
            snap: initial_snap,
            last_fp: initial_fp,
            active_tab: ActiveTab::CraftLab,
            last_seen_craft_solved_key: initial_craft_solved_key,
            craft_lab_ui: crate::gpui_craft_lab::CraftLabUiState::default(),
            sim_ui: crate::gpui_sim::CraftSimUiState::default(),
            merchant_ui: crate::gpui_merchant::MerchantUiState::default(),
            market_ui: crate::gpui_market::MarketUiState::default(),
            market_search_focus,
            trades_ui: crate::gpui_trades::TradesUiState::default(),
            trades_search_focus,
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
        let new_solved_key = latest
            .craft_lab
            .as_ref()
            .and_then(|c| c.history.first().map(|h| (h.id, h.at_utc.clone())));
        self.snap = latest;
        if new_solved_key.is_some() && new_solved_key != self.last_seen_craft_solved_key {
            self.last_seen_craft_solved_key = new_solved_key;
            self.active_tab = ActiveTab::CraftLab;
        }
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

    pub(crate) fn push_settings(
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

    pub(crate) fn current_settings_payload(&self) -> SettingsUpdatePayload {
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
            bag_skip_left_cols: s.bag_skip_left_cols,
        }
    }

    pub(crate) fn resolve_icon_path(&self, item_name: &str) -> Option<PathBuf> {
        if let Some(p) = self.item_icons.get(item_name)
            && p.is_file()
        {
            return Some(p.clone());
        }
        let nk = poe2_core::icons::normalize_icon_key(item_name);
        if nk.is_empty() {
            return None;
        }
        if let Some(p) = self.item_icons_norm.get(&nk)
            && p.is_file()
        {
            return Some(p.clone());
        }
        // Try prefixing "omen of " or suffixing " orb"
        for candidate in [format!("omen of {nk}"), format!("{nk} orb")] {
            if let Some(p) = self.item_icons_norm.get(&candidate)
                && p.is_file()
            {
                return Some(p.clone());
            }
        }
        None
    }

    pub(crate) fn icon_raw(&self, item_name: &str, size_px: f32) -> AnyElement {
        if let Some(path) = self.resolve_icon_path(item_name) {
            img(path)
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

    pub(crate) fn icon_framed(&self, item_name: &str, box_px: f32) -> AnyElement {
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

    pub(crate) fn div_icon(&self, size_px: f32) -> AnyElement {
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
                                            .child("PoE2 Crafting Bench"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(rgb(MUTED))
                                            .child(env!("POE2_BUILD_VERSION")),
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
            ActiveTab::CraftLab => (
                "Craft Lab",
                "PoE2 1.0 Expectimax + Infinite-Horizon MDP crafting advisor with interactive mod targets and risk rollouts.",
            ),
            ActiveTab::CraftSim => (
                "Craft Sim",
                "Exact PoE2 1.0 crafting odds, 63/80/90% CI tries, ilvl dilution-trap sweetspots, and Monte Carlo profit funnels.",
            ),
            ActiveTab::Merchant => (
                "Merchant & Playbook",
                "Visual 12×12 Merchant Tab reprice map with one-click copy & completion tracking, plus Craft Playbook cards.",
            ),
            ActiveTab::Market => (
                "Market & Exchange",
                "Ad-free live poe.ninja PoE2 currency exchange & unique browser with 7d sparklines, 24h volume, and favorites.",
            ),
            ActiveTab::Stash => (
                "Stash Tracker",
                "Track your stash wealth over time, category breakdown, and live priced stacks.",
            ),
            ActiveTab::Build => (
                "Build & PoB2 Sim",
                "Inspect your active PoE2 character, equipped gear, passive tree, and optional PoB2 Ctrl+C upgrade sims.",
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
            (ActiveTab::CraftLab, "Craft Lab", None),
            (ActiveTab::CraftSim, "Craft Sim", None),
            (ActiveTab::Merchant, "Merchant", None),
            (ActiveTab::Market, "Market", None),
            (ActiveTab::Stash, "Stash", None),
            (ActiveTab::Build, "Build & Sim", None),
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
                                "Per-league state saved under %LOCALAPPDATA%\\poe2-crafting-bench\\leagues\\",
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
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(6.0))
                    .child(div().text_size(px(12.0)).text_color(rgb(MUTED)).child(format!(
                        "Skip Left Bag Columns (supplies excluded from loot scans: {}):",
                        s.bag_skip_left_cols
                    )))
                    .child(poe_seg().children([0usize, 1, 2, 3].into_iter().map(|cols| {
                        let lbl = if cols == 0 {
                            "0 (All)".to_string()
                        } else {
                            format!("{cols} col{}", if cols == 1 { "" } else { "s" })
                        };
                        seg_btn(("skipcol", cols), &lbl, s.bag_skip_left_cols == cols).on_click(
                            cx.listener(move |this, _, _, cx| {
                                let mut p = this.current_settings_payload();
                                p.bag_skip_left_cols = cols;
                                this.push_settings(
                                    p,
                                    Some(&format!("Bag scan skipping {cols} left column(s)")),
                                    cx,
                                );
                            }),
                        )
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
            ActiveTab::CraftLab => crate::gpui_craft_lab::render_craft_lab_tab(self, cx),
            ActiveTab::CraftSim => crate::gpui_sim::render_craft_sim_tab(self, cx),
            ActiveTab::Merchant => crate::gpui_merchant::render_merchant_tab(self, cx),
            ActiveTab::Market => self.render_market_tab(window, cx),
            ActiveTab::Stash => self.render_stash_tab(window, cx),
            ActiveTab::Build => self.render_build_tab(window, cx),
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

pub(crate) fn poe_card() -> Div {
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

pub(crate) fn card_heading(title: &str) -> Div {
    div()
        .font_family("Georgia")
        .text_size(px(16.0))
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

pub(crate) fn poe_primary_btn(id: impl Into<ElementId>, label: &str) -> Stateful<Div> {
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

pub(crate) fn mini_btn(id: impl Into<ElementId>, label: &str) -> Stateful<Div> {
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

pub(crate) fn glow_dot(color: u32) -> Div {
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

pub(crate) fn status_pill(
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

pub(crate) fn tier_filter_pill(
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

pub(crate) fn col_sort_btn(id: impl Into<ElementId>, label: &str, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(if active { GOLD_HI } else { MUTED }))
        .hover(|s| s.text_color(rgb(GOLD_HI)))
        .child(SharedString::from(label.to_string()))
}

pub(crate) fn kpi_rich_card(label: &str, value: String, color: u32, subtitle: String) -> Div {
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

pub(crate) fn poe_toggle_switch(on: bool) -> Div {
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

pub(crate) fn path_readout_row(label: &str, path: &str) -> Div {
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

pub(crate) fn poe_kbd(key: &str) -> Div {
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

pub(crate) fn hotkey_tile(keys: &[&str], title: &str, desc: &str) -> Div {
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

pub(crate) fn handle_text_input_key(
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
