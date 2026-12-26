//! Unified `OverlayEngine` tying together passive vision windows (Stash, Expedition Remnants +
//! Rune Chain, Island Rumours, Waystones/Tablets), `Client.txt` map boundaries, inventory bag
//! diffing, and atomic `state.json` / `runs.jsonl` persistence.

use crate::client_log::{ClientLogTailer, LogEvent};
use crate::trades::TradeWhisperMatcher;
use crate::item_filter::{
    FilterDb, ItemFilterConfig, ItemRarity, evaluate_first_match, parse_item_lines,
};
use crate::market::PriceBook;
use crate::models::{
    Catalog, GameConfig, GameView, HudFilterBadge, HudLabel, HudScene, PixelBox, UiMode,
};
use serde::Serialize;
use crate::occluder::{InventoryPanel, NumberGlyphs, OccluderDetector};
use crate::rumours::{RumourBook, RumourPanelLocator, RumourShapes};
use crate::runes::{CounterDigits, RemnantReader, RuneBook, RuneChain};
use crate::stack_digits::StackDigitReader;
use crate::stash::{StashIdentifier, StashTabReader, StashTabWindow};
use crate::state::{
    MAX_STASH_HISTORY_POINTS, MapRunTracker, NameDictionary, PlayerState, Settings,
    StashHistoryPoint, append_stash_history, league_state_dir, load_stash_history,
    migrate_legacy_state_if_matching,
};
use crate::waystones::{TabletCatalog, WaystoneCatalog};
use poe2_cv::ImageBgr;
use std::path::{Path, PathBuf};

/// Platform OCR abstraction implemented by `poe2-win` via WinRT `Windows.Media.Ocr`.
pub trait OcrProvider: Send + Sync {
    fn recognize_lines(&self, bgr: &ImageBgr) -> anyhow::Result<Vec<String>>;
}

pub struct NoopOcr;
impl OcrProvider for NoopOcr {
    fn recognize_lines(&self, _bgr: &ImageBgr) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

#[derive(Clone)]
struct CachedStashRender {
    window: StashTabWindow,
    floor_value: f64,
    tooltip_cutout: bool,
    labels: Vec<HudLabel>,
    cutouts: Vec<PixelBox>,
    summary_line: Option<String>,
    summary_anchor: Option<PixelBox>,
}

pub struct OverlayEngine {
    pub settings: Settings,
    pub config: GameConfig,
    pub catalog: Catalog,
    pub price_book: PriceBook,
    pub names_de: NameDictionary,
    pub stash_reader: StashTabReader,
    pub stash_id: StashIdentifier,
    pub stack_digits: Option<StackDigitReader>,
    pub inventory: InventoryPanel,
    pub occluders: OccluderDetector,
    pub number_glyphs: NumberGlyphs,
    pub remnant_reader: RemnantReader,
    pub rune_book: RuneBook,
    pub rune_chain: RuneChain,
    pub counter_digits: CounterDigits,
    pub rumour_locator: RumourPanelLocator,
    pub rumour_shapes: RumourShapes,
    pub rumour_book: RumourBook,
    pub waystones: WaystoneCatalog,
    pub tablets: TabletCatalog,
    pub biomes: crate::waystones::BiomeCatalog,
    pub filter_db: std::sync::Arc<FilterDb>,
    pub filter_config: ItemFilterConfig,
    pub filter_config_path: PathBuf,
    pub client_log: Option<ClientLogTailer>,
    pub base_state_dir: PathBuf,
    pub state_path: PathBuf,
    pub history_path: PathBuf,
    pub runs_path: PathBuf,
    pub trades_path: PathBuf,
    pub trade_matcher: TradeWhisperMatcher,
    pub trades_logged_count: u64,
    pub stash_history: Vec<StashHistoryPoint>,
    pub state: PlayerState,
    pub run_tracker: MapRunTracker,
    pub last_scene: Option<HudScene>,
    pub last_manual_stash_diag: Option<StashScanDiag>,
    last_stash_sig: Option<u64>,
    last_stash_cache: Option<CachedStashRender>,
    last_clean_stash: Option<(String, Vec<HudLabel>)>,
    last_bag_sig: Option<u64>,
    last_inv_sig: Option<u64>,
    last_inv_win: Option<crate::occluder::InventoryWindow>,
    last_inv_tt_sig: Option<u64>,
    pinned_filter_badges: Vec<HudFilterBadge>,
    last_bag_scan: std::time::Instant,
    last_tooltip_scan: std::time::Instant,
    last_inv_locate: std::time::Instant,
}

pub enum FrameOutcome {
    Draw(Box<HudScene>),
    Unchanged,
    Clear,
}

#[derive(Debug, Clone, Serialize)]
pub struct StashScoreDiag {
    pub kind: String,
    pub mode: UiMode,
    pub dx: i32,
    pub dy: i32,
    pub score: f64,
    pub blank_score: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct TooltipDiag {
    pub kind: String,
    pub bounds: PixelBox,
    pub ocr_lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StashSlotDiag {
    pub index: usize,
    pub bounds: PixelBox,
    pub free: bool,
    pub present: bool,
    pub blue: f64,
    pub bright: u8,
    pub covered: bool,
    pub name: Option<String>,
    pub stack_count: Option<u32>,
    pub unit_div: Option<f64>,
    pub total_div: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StashScanDiag {
    pub scanned_at: String,
    pub kind: String,
    pub mode: UiMode,
    pub anchor_score: f64,
    pub offset_x: i32,
    pub offset_y: i32,
    pub present_slots: usize,
    pub identified_slots: usize,
    pub unidentified_present_slots: usize,
    pub slots: Vec<StashSlotDiag>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticReport {
    pub raw_width: usize,
    pub raw_height: usize,
    pub ref_width: i32,
    pub ref_height: i32,
    pub scale: f64,
    pub league: String,
    pub price_book_items: usize,
    pub ex_per_div: f64,
    pub stash_top_scores: Vec<StashScoreDiag>,
    pub stash_detected: Option<crate::stash::StashTabWindow>,
    pub stash_present_slots: usize,
    pub stash_sample_slots: Vec<(usize, Option<String>, Option<u32>, bool)>,
    pub inventory_detected: Option<crate::occluder::InventoryWindow>,
    pub remnants_detected: Option<crate::runes::RemnantWindow>,
    pub rumours_detected: Option<PixelBox>,
    pub tooltips: Vec<TooltipDiag>,
    pub last_scene_labels: usize,
    pub last_scene_summary: Vec<String>,
}

impl OverlayEngine {
    pub fn load(
        data_dir: impl AsRef<Path>,
        state_dir: impl AsRef<Path>,
        settings: Settings,
        client_txt: Option<&Path>,
    ) -> anyhow::Result<Self> {
        let data = data_dir.as_ref();
        let ui = data.join("ui");
        let cat_dir = data.join("catalog");
        let base_state_dir = state_dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&base_state_dir)?;

        // Parallelize independent disk/PNG/model asset loaders across available CPU cores
        let (catalog_res, filter_db) = rayon::join(
            || Catalog::load(cat_dir.join("catalog.json")),
            || std::sync::Arc::new(FilterDb::load(data.join("items").join("filter-db.json")).unwrap_or_default()),
        );
        let catalog = catalog_res?;

        let ((stash_reader_res, (inv_res, occ_res, glyphs_res)), ((remnant_res, rune_res, counter_digits), ((rumour_loc_res, rumour_shapes_res), (ws_res, tab_res, names_de)))) =
            rayon::join(
                || {
                    rayon::join(
                        || StashTabReader::load(&ui),
                        || {
                            let (i, (o, g)) = rayon::join(
                                || InventoryPanel::load(&ui),
                                || rayon::join(|| OccluderDetector::load(&ui), || NumberGlyphs::load(&ui)),
                            );
                            (i, o, g)
                        },
                    )
                },
                || {
                    rayon::join(
                        || {
                            let (rm, (rb, cd)) = rayon::join(
                                || RemnantReader::load(&ui),
                                || rayon::join(|| RuneBook::load(data.join("runes")), || CounterDigits::load(&ui)),
                            );
                            (rm, rb, cd)
                        },
                        || {
                            rayon::join(
                                || {
                                    rayon::join(
                                        || RumourPanelLocator::load(&ui),
                                        || RumourShapes::load(data.join("rumours").join("en-lines.json")),
                                    )
                                },
                                || {
                                    let (w, (t, n)) = rayon::join(
                                        || WaystoneCatalog::load(data.join("waystones").join("mods.json")),
                                        || {
                                            rayon::join(
                                                || TabletCatalog::load(data.join("tablets").join("mods.json")),
                                                || NameDictionary::load_de(data.join("names").join("de.json")).unwrap_or_default(),
                                            )
                                        },
                                    );
                                    (w, t, n)
                                },
                            )
                        },
                    )
                },
            );

        let stash_reader = stash_reader_res?;
        let stash_id = StashIdentifier::new(&catalog, &cat_dir);
        let stack_digits = stash_reader.digits().cloned();
        let inventory = inv_res?;
        let occluders = occ_res?;
        let number_glyphs = glyphs_res?;
        let remnant_reader = remnant_res?;
        let rune_book = rune_res?;
        let rumour_locator = rumour_loc_res?;
        let rumour_shapes = rumour_shapes_res?;
        let waystones = ws_res?;
        let tablets = tab_res?;

        let league = settings
            .league
            .clone()
            .unwrap_or_else(|| "Standard".to_string());
        migrate_legacy_state_if_matching(&base_state_dir, &league);
        let league_dir = league_state_dir(&base_state_dir, &league);
        std::fs::create_dir_all(&league_dir)?;
        let state_path = league_dir.join("state.json");
        let history_path = league_dir.join("history.jsonl");
        let runs_path = league_dir.join("runs.jsonl");
        let stash_history = load_stash_history(&history_path);
        let mut state = PlayerState::load_or_default(&state_path);
        if state.league.is_empty() {
            state.league = league.clone();
        }
        let biomes = crate::waystones::BiomeCatalog::load(data.join("waystones").join("biomes.json"))
            .unwrap_or_default();
        let mut run_tracker = MapRunTracker::new(&runs_path, league.clone());
        run_tracker.set_biome_lookup(biomes.clone(), settings.atlas_biome_bridges.clone());
        if let Some(ref csv_p) = settings.farming_csv_path
            && !csv_p.trim().is_empty()
        {
            run_tracker.set_csv_export_path(Some(PathBuf::from(csv_p.trim())));
        }
        let trades_path = poe2_merchant::paths::trades_path(&base_state_dir, &league);
        let trade_matcher = TradeWhisperMatcher::new((!league.trim().is_empty()).then_some(league.as_str()));
        let filter_config_path = base_state_dir.join("item-filters.json");
        let filter_config = ItemFilterConfig::load_or_default(&filter_config_path);
        let client_log = client_txt.map(ClientLogTailer::new);
        if let Some(ref log) = client_log
            && let Some(ref area) = log.current_area
        {
            state.current_zone = Some(area.area_name.clone());
            run_tracker.seed_active_area(area.clone());
        }

        Ok(Self {
            settings,
            config: GameConfig::default(),
            catalog,
            price_book: PriceBook::new(league),
            names_de,
            stash_reader,
            stash_id,
            stack_digits,
            inventory,
            occluders,
            number_glyphs,
            remnant_reader,
            rune_book,
            rune_chain: RuneChain::default(),
            counter_digits,
            rumour_locator,
            rumour_shapes,
            rumour_book: RumourBook::default(),
            waystones,
            tablets,
            biomes,
            filter_db,
            filter_config,
            filter_config_path,
            client_log,
            base_state_dir,
            state_path,
            history_path,
            runs_path,
            trades_path,
            trade_matcher,
            trades_logged_count: 0,
            stash_history,
            state,
            run_tracker,
            last_scene: None,
            last_manual_stash_diag: None,
            last_stash_sig: None,
            last_stash_cache: None,
            last_clean_stash: None,
            last_bag_sig: None,
            last_inv_sig: None,
            last_inv_win: None,
            last_inv_tt_sig: None,
            pinned_filter_badges: Vec::new(),
            last_bag_scan: std::time::Instant::now() - std::time::Duration::from_secs(10),
            last_tooltip_scan: std::time::Instant::now() - std::time::Duration::from_secs(10),
            last_inv_locate: std::time::Instant::now() - std::time::Duration::from_secs(10),
        })
    }

    /// Apply a freshly fetched `PriceBook`, repricing saved stash/inventory totals and clearing
    /// stale identification/render caches. Returns `false` if the book is empty or belongs to a
    /// different league than `self.state.league`.
    pub fn apply_price_book(&mut self, book: PriceBook) -> bool {
        if book.by_name.is_empty() || book.league != self.state.league {
            return false;
        }
        self.price_book = book;
        self.stash_id.clear_slot_cache();
        if self.state.reprice(&self.price_book) {
            if let Err(e) = self.state.save_atomic(&self.state_path) {
                tracing::warn!(
                    path = %self.state_path.display(),
                    error = %e,
                    "failed to save state.json after repricing"
                );
            }
            let should_record = match self.stash_history.last() {
                None => self.state.stash_total_div > 0.0,
                Some(last) => (self.state.stash_total_div - last.total_div).abs() >= 0.5,
            };
            if should_record {
                self.record_history_point();
            }
        }
        self.last_scene = None;
        self.last_stash_sig = None;
        self.last_stash_cache = None;
        self.last_clean_stash = None;
        self.last_bag_sig = None;
        true
    }

    /// Switch active league live with full per-league state isolation (`leagues/<league>/`).
    pub fn switch_league(&mut self, new_league: String) {
        migrate_legacy_state_if_matching(&self.base_state_dir, &new_league);
        let league_dir = league_state_dir(&self.base_state_dir, &new_league);
        let _ = std::fs::create_dir_all(&league_dir);
        self.state_path = league_dir.join("state.json");
        self.history_path = league_dir.join("history.jsonl");
        self.runs_path = league_dir.join("runs.jsonl");
        self.trades_path = poe2_merchant::paths::trades_path(&self.base_state_dir, &new_league);
        self.trade_matcher
            .set_league_filter((!new_league.trim().is_empty()).then_some(new_league.as_str()));
        self.stash_history = load_stash_history(&self.history_path);
        let prev_zone = self.state.current_zone.clone();
        let mut state = PlayerState::load_or_default(&self.state_path);
        state.league = new_league.clone();
        if state.current_zone.is_none() {
            state.current_zone = prev_zone;
        }
        self.state = state;
        self.run_tracker = MapRunTracker::new(&self.runs_path, new_league.clone());
        self.run_tracker
            .set_biome_lookup(self.biomes.clone(), self.settings.atlas_biome_bridges.clone());
        if let Some(ref csv_p) = self.settings.farming_csv_path
            && !csv_p.trim().is_empty()
        {
            self.run_tracker
                .set_csv_export_path(Some(PathBuf::from(csv_p.trim())));
        }
        self.price_book = PriceBook::new(new_league.clone());
        self.stash_id.clear_slot_cache();
        self.last_scene = None;
        self.last_stash_sig = None;
        self.last_stash_cache = None;
        self.last_clean_stash = None;
        self.last_bag_sig = None;
        self.settings.league = Some(new_league);
    }

    pub fn has_active_scene(&self) -> bool {
        self.last_scene.is_some()
    }

    /// Returns true when `Client.txt` confirms the player is inside a non-haven combat zone
    /// (maps, logbooks, pinnacle arenas, trials, campaign zones) where stash tabs cannot be opened.
    /// Safe fallback: `false` when unknown, in a Hideout, or in Town.
    pub fn is_in_map(&self) -> bool {
        self.client_log
            .as_ref()
            .and_then(|t| t.current_area.as_ref())
            .is_some_and(|a| !a.is_haven)
    }

    pub fn active_stash_window(&self) -> Option<&StashTabWindow> {
        self.last_stash_cache.as_ref().map(|c| &c.window)
    }

    pub fn clear_active_stash(&mut self) {
        self.last_scene = None;
        self.last_stash_sig = None;
        self.last_stash_cache = None;
        self.last_clean_stash = None;
        self.last_inv_win = None;
        self.last_inv_sig = None;
        self.last_inv_tt_sig = None;
        self.last_bag_sig = None;
        self.clear_filter_pins();
    }

    /// Returns `true` if screen coordinate `(x, y)` lies inside the currently visible Stash item
    /// grid or Inventory panel from the last scanned frame (zero screen capture).
    /// Clicks outside these panels (e.g. click-to-move on the ground, stash `X` close button, or
    /// switching stash tabs on the header bar) return `false` so the HUD clears immediately.
    pub fn point_in_active_panels(&self, x: i32, y: i32) -> bool {
        let Some(ref scene) = self.last_scene else {
            return false;
        };
        if scene.scale <= 0.0 {
            return false;
        }
        let ref_x = ((x - scene.screen.x - scene.crop_left) as f64 / scene.scale).round() as i32;
        let ref_y = ((y - scene.screen.y) as f64 / scene.scale).round() as i32;

        if let Some(stash) = self.active_stash_window() {
            let b = stash.window_box;
            if ref_x >= b.x - 16
                && ref_x <= b.x + b.width + 16
                && ref_y >= b.y
                && ref_y <= b.y + b.height + 16
            {
                return true;
            }
        }
        if let Some(ref inv) = self.last_inv_win {
            let b = inv.panel;
            if ref_x >= b.x - 16
                && ref_x <= b.x + b.width + 16
                && ref_y >= b.y
                && ref_y <= b.y + b.height + 16
            {
                return true;
            }
        }
        false
    }

    fn record_history_point(&mut self) {
        let pt = StashHistoryPoint {
            timestamp: chrono::Utc::now(),
            total_div: self.state.stash_total_div,
        };
        if let Err(e) = append_stash_history(&self.history_path, &pt) {
            tracing::warn!(
                path = %self.history_path.display(),
                error = %e,
                "failed to append stash history"
            );
        }
        self.stash_history.push(pt);
        if self.stash_history.len() > MAX_STASH_HISTORY_POINTS {
            let drain_to = self.stash_history.len() - MAX_STASH_HISTORY_POINTS;
            self.stash_history.drain(..drain_to);
        }
    }

    /// Poll `Client.txt` for map/hideout/AFK transitions and update rune chain & run ledger.
    /// Returns `true` if an area transition occurred (so the live HUD can auto-clear immediately
    /// without reading the screen).
    pub fn poll_client_log(&mut self, latest_bag: Option<&crate::occluder::BagSnapshot>) -> bool {
        let Some(tailer) = &mut self.client_log else {
            return false;
        };
        let mut area_changed = false;
        let events = tailer.poll();
        for ev in events {
            let prev_identity = self
                .run_tracker
                .active_map_identity()
                .map(|(n, s)| (n.to_string(), s));
            if let LogEvent::TradeWhisper(ref whisper) = ev {
                self.trade_matcher.on_whisper(whisper.clone());
                continue;
            }
            if let LogEvent::TradeAccepted {
                timestamp,
                ref raw_line,
            } = ev
            {
                if let Some(record) =
                    self.trade_matcher
                        .on_trade_accepted(timestamp, raw_line, &self.price_book)
                {
                    match poe2_merchant::trades::append_trade_records_dedup(
                        &self.trades_path,
                        std::slice::from_ref(&record),
                    ) {
                        Ok(added) if added > 0 => {
                            self.trades_logged_count = self.trades_logged_count.wrapping_add(1);
                            tracing::info!(
                                side = %record.side,
                                player = %record.player,
                                item = %record.item_name,
                                div_value = record.div_value,
                                "confirmed trade appended to trades.jsonl"
                            );
                        }
                        Ok(_) => {}
                        Err(err) => {
                            tracing::warn!(error = %err, "failed to append confirmed trade");
                        }
                    }
                }
                continue;
            }
            if let LogEvent::Area(ref area) = ev {
                area_changed = true;
                self.state.current_zone = Some(area.area_name.clone());
                if !area.is_haven {
                    let is_same_map = prev_identity
                        .as_ref()
                        .is_some_and(|(n, s)| n == &area.area_name && *s == area.seed);
                    if !is_same_map {
                        self.rune_chain.clear_for_new_map();
                        self.clear_filter_pins();
                    }
                }
            }
            if !self.settings.auto_map_runs {
                continue;
            }
            if let Some(run) = self
                .run_tracker
                .on_log_event(&ev, latest_bag, &self.price_book)
            {
                tracing::info!(
                    area = %run.area,
                    net_div = run.net_div,
                    div_hr = run.div_per_hr,
                    "completed map run logged"
                );
            }
        }
        area_changed
    }

    /// Process a single raw captured game frame from an explicit manual key press (e.g. `~`).
    /// Bypasses background scan throttles so stash, inventory bag, and any visible waystone/tablet
    /// tooltip are all read from this single capture (GGG policy: once per manual key press).
    pub fn process_manual_scan(
        &mut self,
        raw_frame: &ImageBgr,
        screen_box: PixelBox,
        ocr: &dyn OcrProvider,
    ) -> FrameOutcome {
        self.process_manual_scan_at(raw_frame, screen_box, ocr, None)
    }

    /// [`Self::process_manual_scan`] with the cursor position (screen coordinates), so the custom
    /// item filter can pick the tooltip the player is hovering.
    pub fn process_manual_scan_at(
        &mut self,
        raw_frame: &ImageBgr,
        screen_box: PixelBox,
        ocr: &dyn OcrProvider,
        cursor_screen: Option<(i32, i32)>,
    ) -> FrameOutcome {
        self.last_manual_stash_diag = None;
        self.process_frame_internal(raw_frame, screen_box, ocr, false, true, cursor_screen)
    }

    pub fn set_filter_config(&mut self, mut cfg: ItemFilterConfig) {
        cfg.normalize();
        self.filter_config = cfg;
        if let Err(e) = self.filter_config.save_atomic(&self.filter_config_path) {
            tracing::warn!(
                path = %self.filter_config_path.display(),
                error = %e,
                "failed to save item filter config"
            );
        }
        self.pinned_filter_badges.clear();
        self.last_scene = None;
    }

    pub fn clear_filter_pins(&mut self) {
        self.pinned_filter_badges.clear();
    }

    pub fn has_active_filter_rules(&self) -> bool {
        self.filter_config.enabled && self.filter_config.rules.iter().any(|r| r.enabled)
    }

    /// Process a single raw captured game frame (any resolution) and produce the HUD outcome +
    /// update `state.json` passively.
    pub fn process_frame(
        &mut self,
        raw_frame: &ImageBgr,
        screen_box: PixelBox,
        ocr: &dyn OcrProvider,
    ) -> FrameOutcome {
        self.process_frame_internal(raw_frame, screen_box, ocr, false, false, None)
    }

    /// Process a frame with an optional `hover_only` hint (used by offline `simulate-hud` benches).
    pub fn process_frame_with_mode(
        &mut self,
        raw_frame: &ImageBgr,
        screen_box: PixelBox,
        ocr: &dyn OcrProvider,
        hover_only: bool,
    ) -> FrameOutcome {
        self.process_frame_internal(raw_frame, screen_box, ocr, hover_only, false, None)
    }

    fn process_frame_internal(
        &mut self,
        raw_frame: &ImageBgr,
        screen_box: PixelBox,
        ocr: &dyn OcrProvider,
        hover_only: bool,
        manual_scan: bool,
        cursor_screen: Option<(i32, i32)>,
    ) -> FrameOutcome {
        let view = GameView::new(raw_frame.width as i32, raw_frame.height as i32);
        let frame_cow = view.normalize(raw_frame);
        let frame: &ImageBgr = frame_cow.as_ref();
        let mut labels = Vec::new();
        let mut cutouts = Vec::new();
        let mut summary_lines = Vec::new();
        let mut summary_anchor: Option<PixelBox> = None;
        let mut stash_changed = false;

        // 1. Fast path: Check Stash tab (~3-15ms), completely skipped while inside a combat map!
        if self.settings.auto_stash && !self.is_in_map() {
            let stash_sig = region_hash(frame, PixelBox::new(40, 200, 860, 840));
            let scene_matches_geom = self.last_scene.as_ref().is_some_and(|s| {
                s.screen == screen_box
                    && (s.scale - view.scale).abs() < 1e-6
                    && s.crop_left == view.crop_left
                    && s.theme == self.settings.theme
            });
            let can_reuse_stash = !manual_scan
                && self.last_stash_sig == Some(stash_sig)
                && match &self.last_stash_cache {
                    None => true,
                    Some(c) => {
                        scene_matches_geom
                            && (c.floor_value - self.settings.floor_value).abs() < 1e-9
                            && c.tooltip_cutout == self.settings.tooltip_cutout
                    }
                };

            if can_reuse_stash {
                if let Some(ref cached) = self.last_stash_cache {
                    labels = cached.labels.clone();
                    cutouts = cached.cutouts.clone();
                    if let Some(ref line) = cached.summary_line {
                        summary_lines.push(line.clone());
                    }
                    summary_anchor = cached.summary_anchor;
                }
            } else if hover_only
                && self.settings.tooltip_cutout
                && scene_matches_geom
                && let Some(cached) = self.last_stash_cache.clone()
                && (cached.floor_value - self.settings.floor_value).abs() < 1e-9
                && cached.tooltip_cutout
                && let Some((ref clean_kind, ref clean_labels)) = self.last_clean_stash
                && clean_kind == &cached.window.kind
                && !clean_labels.is_empty()
                && {
                    let t_rect = self.stash_reader.template_screen_rect(
                        &cached.window,
                        PixelBox::new(0, 0, frame.width as i32, frame.height as i32),
                        1.0,
                        0,
                    );
                    let crop = frame.crop(t_rect.to_rect());
                    self.stash_reader
                        .is_tab_still_present(&crop, &cached.window.kind)
                }
            {
                // Ultra-fast hover-only cutout update (~10ms): skip locate/read/stack-digit OCR!
                self.last_stash_sig = Some(stash_sig);
                stash_changed = true;
                labels = clean_labels.clone();
                let wb = cached.window.window_box;
                let sx = (wb.x - 40).max(0);
                let sy = (wb.y - 200).max(0);
                let sw = (wb.width + 140).min(980);
                let sh = (wb.height + 220).min(980);
                let detected_tooltips: Vec<PixelBox> = self
                    .occluders
                    .find_tooltips_fast(
                        frame,
                        PixelBox::new(sx, sy, sw, sh),
                        self.config.popup_scale,
                        true,
                    )
                    .into_iter()
                    .map(|tt| tt.bounds)
                    .filter(|b| b.overlaps(wb, 10))
                    .collect();
                for tt in &detected_tooltips {
                    cutouts.push(*tt);
                    let hint_box = PixelBox::new(
                        (tt.x + tt.width - 340).max(0),
                        (tt.y + tt.height - 40).max(0),
                        460,
                        220,
                    );
                    cutouts.extend(self.occluders.find_hint_cutouts(
                        frame,
                        hint_box,
                        self.config.popup_scale,
                    ));
                }
                if let Some(ref line) = cached.summary_line {
                    summary_lines.push(line.clone());
                }
                summary_anchor = cached.summary_anchor;
                self.last_stash_cache = Some(CachedStashRender {
                    cutouts: cutouts.clone(),
                    labels: labels.clone(),
                    ..cached
                });
            } else if let Some(win) = self.stash_reader.locate(frame) {
                self.last_stash_sig = Some(stash_sig);
                stash_changed = true;
                let mut slots = self.stash_reader.read(frame, &win);
                let cats = self.stash_reader.categories_of(&win.kind).to_vec();
                let tab_candidates: Vec<String> = self
                    .price_book
                    .by_name
                    .iter()
                    .filter(|(_, p)| cats.is_empty() || cats.contains(&p.category))
                    .map(|(n, _)| n.clone())
                    .collect();
                let all_exchange: Vec<String> = self
                    .price_book
                    .by_name
                    .iter()
                    .filter(|(_, p)| crate::market::EXCHANGE_TYPES.contains(&p.category.as_str()))
                    .map(|(n, _)| n.clone())
                    .collect();

                for slot in &mut slots {
                    if !slot.present {
                        continue;
                    }
                    if slot.name.is_none() || slot.alternatives.is_some() {
                        let pool = if slot.free {
                            &all_exchange
                        } else {
                            &tab_candidates
                        };
                        slot.name = self
                            .stash_id
                            .verify_or_identify(frame, &win.kind, slot, pool);
                    }
                    if slot.covered {
                        continue;
                    }
                    if let Some(name) = &slot.name
                        && let Some(price) = self.price_book.find(name)
                    {
                        let count = slot.stack_count.unwrap_or(1);
                        let stack_div = price.divine * count as f64;
                        let min_div = self.settings.floor_value.max(0.0);
                        if stack_div <= 0.0 || (min_div > 0.0 && stack_div + 1e-9 < min_div) {
                            continue;
                        }
                        let (label_text, show_div_icon) = if stack_div >= 0.01 {
                            (fmt_compact_num(stack_div), true)
                        } else {
                            let stack_chaos = price.chaos * count as f64;
                            let stack_ex = price.exalted * count as f64;
                            if stack_chaos >= 0.1 {
                                (format!("{stack_chaos:.1}c"), false)
                            } else if stack_ex >= 0.1 {
                                (format!("{stack_ex:.1}ex"), false)
                            } else {
                                ("<.01".to_string(), true)
                            }
                        };
                        let unit_hint = if count > 1
                            && price.divine >= self.settings.theme.unit_hint_min_div
                        {
                            Some(fmt_compact_num(price.divine))
                        } else {
                            None
                        };
                        let (tier_idx, style) = self.settings.theme.resolve_tier(stack_div);
                        let is_dim =
                            tier_idx == 0 && self.settings.theme.effective_tiers().len() > 1;
                        labels.push(HudLabel {
                            bounds: slot.bounds,
                            text: label_text,
                            tier: self.settings.theme.classify(stack_div),
                            mark: None,
                            caption: Some(name.clone()),
                            highlight: false,
                            unit_hint,
                            show_div_icon,
                            color: Some(style.color),
                            font_size: Some(style.size),
                            dim: is_dim,
                        });
                    }
                }

                // Detect hovered tooltips over the stash ONLY when slots appear covered/missing
                // (never on clean frames!). Search box is clamped <= 980x980 so sub_half fits
                // inside a single 512x512 FFT (~8-12ms instead of ~330ms!).
                let has_prices = !self.price_book.by_name.is_empty();
                let covered_count = slots.iter().filter(|s| s.present && s.covered).count();
                let any_covered = covered_count > 0;
                let prev_clean_count = self
                    .last_clean_stash
                    .as_ref()
                    .filter(|(k, _)| k == &win.kind)
                    .map(|(_, l)| l.len())
                    .unwrap_or(0);
                let missing_slots = labels.len() < prev_clean_count;
                let need_tooltip_scan = any_covered || missing_slots;
                let detected_tooltips: Vec<PixelBox> = if need_tooltip_scan {
                    let sx = (win.window_box.x - 40).max(0);
                    let sy = (win.window_box.y - 200).max(0);
                    let sw = (win.window_box.width + 140).min(980);
                    let sh = (win.window_box.height + 220).min(980);
                    self.occluders
                        .find_tooltips_fast(
                            frame,
                            PixelBox::new(sx, sy, sw, sh),
                            self.config.popup_scale,
                            true,
                        )
                        .into_iter()
                        .map(|tt| tt.bounds)
                        .filter(|b| b.overlaps(win.window_box, 10))
                        .collect()
                } else {
                    Vec::new()
                };
                let tooltip_occluded = !detected_tooltips.is_empty();
                // Defense-in-depth: if no tooltip overlaps the stash and at most 2 slots tripped
                // the dark-edge heuristic (e.g. dark-rimmed item art), recover their stack counts
                // instead of silently freezing state.json for the entire stash tab.
                let unoccluded_clean = !tooltip_occluded && covered_count <= 2;
                if unoccluded_clean
                    && any_covered
                    && let Some(dr) = &self.stack_digits
                {
                    for slot in &mut slots {
                        if slot.present && slot.covered {
                            slot.covered = false;
                            if slot.stack_count.is_none() {
                                slot.stack_count =
                                    Some(dr.read_slot(frame, slot.bounds.to_rect()).unwrap_or(1));
                            }
                        }
                    }
                }

                if unoccluded_clean {
                    // Clean unoccluded frame with loaded prices: save full label snapshot for cutout mode
                    // (never save an empty snapshot before prices load, which caused labels=0 on hover startup!).
                    if has_prices && !labels.is_empty() {
                        self.last_clean_stash = Some((win.kind.clone(), labels.clone()));
                    }
                    if has_prices {
                        self.state
                            .update_stash_tab(&win.kind, &slots, &self.price_book);
                        if let Err(e) = self.state.save_atomic(&self.state_path) {
                            tracing::warn!(
                                path = %self.state_path.display(),
                                error = %e,
                                "failed to save state.json after stash scan"
                            );
                        }
                        let should_record_hist = match self.stash_history.last() {
                            None => self.state.stash_total_div > 0.0,
                            Some(last) => {
                                (self.state.stash_total_div - last.total_div).abs() >= 0.5
                                    || (chrono::Utc::now() - last.timestamp).num_seconds() >= 300
                            }
                        };
                        if should_record_hist {
                            self.record_history_point();
                        }
                    }
                } else if self.settings.tooltip_cutout && !detected_tooltips.is_empty() {
                    // Render full clean stash labels and punch pixel-exact holes for each tooltip
                    // (plus any adjacent [ALT] Inspect / [CTRL] Quick Move hint pills) in Direct2D.
                    if let Some((ref clean_kind, ref clean_labels)) = self.last_clean_stash
                        && clean_kind == &win.kind
                        && !clean_labels.is_empty()
                    {
                        labels = clean_labels.clone();
                    }
                    for tt in &detected_tooltips {
                        cutouts.push(*tt);
                        let hint_box = PixelBox::new(
                            (tt.x + tt.width - 340).max(0),
                            (tt.y + tt.height - 40).max(0),
                            460,
                            220,
                        );
                        cutouts.extend(self.occluders.find_hint_cutouts(
                            frame,
                            hint_box,
                            self.config.popup_scale,
                        ));
                    }
                }

                let mut stash_summary_line = None;
                if let Some(ts) = self.state.stash.get(&win.kind) {
                    let line = format!(
                        "{} {}d  ·  Stash {}d",
                        win.kind,
                        ts.total_div.round() as i64,
                        self.state.stash_total_div.round() as i64
                    );
                    summary_lines.push(line.clone());
                    stash_summary_line = Some(line);
                    // Dock cleanly in the unused stash top-right header (including folder offset_y!)
                    summary_anchor =
                        Some(PixelBox::new(562 + win.offset_x, 63 + win.offset_y, 286, 26));
                }
                if manual_scan {
                    let diag_slots: Vec<StashSlotDiag> = slots
                        .iter()
                        .map(|s| {
                            let unit_div = s
                                .name
                                .as_deref()
                                .and_then(|n| self.price_book.find(n))
                                .map(|p| p.divine);
                            let total_div = unit_div
                                .map(|u| u * s.stack_count.unwrap_or(1) as f64);
                            StashSlotDiag {
                                index: s.index,
                                bounds: s.bounds,
                                free: s.free,
                                present: s.present,
                                blue: s.blue,
                                bright: s.bright,
                                covered: s.covered,
                                name: s.name.clone(),
                                stack_count: s.stack_count,
                                unit_div,
                                total_div,
                            }
                        })
                        .collect();
                    let present_slots = diag_slots.iter().filter(|s| s.present).count();
                    let identified_slots = diag_slots
                        .iter()
                        .filter(|s| s.present && s.name.is_some())
                        .count();
                    self.last_manual_stash_diag = Some(StashScanDiag {
                        scanned_at: chrono::Utc::now().to_rfc3339(),
                        kind: win.kind.clone(),
                        mode: win.mode,
                        anchor_score: win.anchor_score,
                        offset_x: win.offset_x,
                        offset_y: win.offset_y,
                        present_slots,
                        identified_slots,
                        unidentified_present_slots: present_slots.saturating_sub(identified_slots),
                        slots: diag_slots,
                    });
                }
                self.last_stash_cache = Some(CachedStashRender {
                    window: win,
                    floor_value: self.settings.floor_value,
                    tooltip_cutout: self.settings.tooltip_cutout,
                    labels: labels.clone(),
                    cutouts: cutouts.clone(),
                    summary_line: stash_summary_line,
                    summary_anchor,
                });
            } else {
                let was_open = self.last_stash_cache.is_some();
                self.last_stash_sig = Some(stash_sig);
                self.last_stash_cache = None;
                if was_open && self.last_scene.is_some() {
                    // Stash just closed: clear immediately without burning time on
                    // Inventory checks on the close frame.
                    self.last_scene = None;
                    return FrameOutcome::Clear;
                }
            }
        } else {
            self.last_stash_sig = None;
            self.last_stash_cache = None;
        }

        // 1b. Strictly manual in-map scan (`~`): capture the top-right `Tab` map-mods overlay via OCR.
        // Zero background polling — only runs when `manual_scan` is explicitly triggered by the user.
        if manual_scan && self.is_in_map() && self.settings.auto_map_runs {
            let _ = self.poll_client_log(None);
            let overlay_x = ((frame.width as f64) * 0.56).round() as i32;
            let overlay_w = (frame.width as i32 - overlay_x).max(1);
            let overlay_h = ((frame.height as f64) * 0.78).round() as i32;
            let rect = poe2_cv::Rect::new(overlay_x, 0, overlay_w, overlay_h).intersect(frame.bounds());
            if !rect.is_empty() {
                let crop = frame.crop(rect);
                let parsed = ocr
                    .recognize_lines(&crop)
                    .ok()
                    .and_then(|lines| crate::waystones::parse_map_overlay_lines(&lines));
                if let Some(overlay) = parsed {
                    let updated = self.run_tracker.capture_map_overlay(overlay);
                    if let Some(best) = self.run_tracker.active_map_overlay() {
                        let area_id = self
                            .run_tracker
                            .active_map_identity()
                            .map(|(a, _)| a)
                            .unwrap_or("");
                        let bio = self.run_tracker.resolve_biomes(
                            area_id,
                            best.map_name.as_deref(),
                            Some(best),
                        );
                        let bio_tag = if bio.is_empty() {
                            String::new()
                        } else {
                            format!(" [{}]", bio.join(", "))
                        };
                        let toast = if updated {
                            format!("{}{}", best.hud_summary(), bio_tag)
                        } else {
                            format!("Already Captured — {}{}", best.hud_summary(), bio_tag)
                        };
                        summary_lines.push(toast);
                    }
                } else if let Some(existing) = self.run_tracker.active_map_overlay() {
                    summary_lines.push(format!("Already Captured — {}", existing.hud_summary()));
                } else {
                    summary_lines.push(
                        "No Map Mods detected — open Tab (expand ^ arrow top-right) and press ~"
                            .to_string(),
                    );
                }
            }
        }

        // 2. Inventory panel -> Waystone/Tablet tooltips + bag snapshot
        // - Completely skipped while inside a combat map (no Waystone staging or hideout bag diff).
        // - On an explicit manual scan (`~`), ALWAYS check inventory in the same single frame even
        //   when stash also changed, bypassing background time throttles.
        let run_inv_checks = !self.is_in_map()
            && (manual_scan
                || (!stash_changed
                    && (self.last_inv_locate.elapsed() >= std::time::Duration::from_millis(900)
                        || self.last_inv_win.is_some())
                    && (self.last_tooltip_scan.elapsed() >= std::time::Duration::from_millis(450)
                        || self.last_bag_scan.elapsed() >= std::time::Duration::from_secs(2))));

        let inv_found = if run_inv_checks {
            let right_x = (frame.width as f64 * 0.45) as i32;
            let inv_area = PixelBox::new(right_x, 40, frame.width as i32 - right_x, frame.height as i32 - 80);
            let inv_sig = region_hash(frame, inv_area);
            if !manual_scan && self.last_inv_sig == Some(inv_sig) {
                self.last_inv_win.clone()
            } else {
                self.last_inv_locate = std::time::Instant::now();
                let found = self.inventory.locate(frame);
                self.last_inv_sig = Some(inv_sig);
                self.last_inv_win = found.clone();
                found
            }
        } else {
            None
        };

        if let Some(inv_win) = inv_found {
            let ix = (inv_win.panel.x - 160).max(0);
            let iw = (frame.width as i32 - ix).min(980);
            let tt_box = PixelBox::new(ix, 40, iw, 980);
            let tt_sig = region_hash(frame, tt_box);
            if self.settings.auto_map_runs
                && (manual_scan
                    || (self.last_inv_tt_sig != Some(tt_sig)
                        && self.last_tooltip_scan.elapsed() >= std::time::Duration::from_millis(650)))
            {
                self.last_tooltip_scan = std::time::Instant::now();
                self.last_inv_tt_sig = Some(tt_sig);
                let tooltips = self.occluders.find_tooltips_fast(
                    frame,
                    tt_box,
                    self.config.popup_scale,
                    false,
                );
                for tt in tooltips {
                    let crop = frame.crop(tt.bounds.to_rect());
                    if let Ok(lines) = ocr.recognize_lines(&crop) {
                        let ws = self.waystones.parse_tooltip(&lines);
                        if ws.tier.is_some() {
                            if self.settings.auto_map_runs {
                                self.run_tracker.stage_waystone(ws.clone(), 0.0);
                            }
                            summary_lines.push(format!(
                                "Waystone T{} ({} mods)",
                                ws.tier.unwrap_or(0),
                                ws.mods.len()
                            ));
                            continue;
                        }
                        let tab = self.tablets.parse_tooltip(&lines);
                        if tab.kind.is_some() {
                            if self.settings.auto_map_runs {
                                self.run_tracker.stage_tablet(tab.clone(), 0.0);
                            }
                            summary_lines.push(format!(
                                "{} ({} uses, {} mods)",
                                tab.kind.as_deref().unwrap_or("Tablet"),
                                tab.uses_remaining.unwrap_or(0),
                                tab.mods.len()
                            ));
                        }
                    }
                }
            }

            // Hideout inventory scan: always runs on manual scan (`~`), or throttled in offline mode
            let bag_box = PixelBox::new(inv_win.panel.x, inv_win.panel.y + 685, inv_win.panel.width, 370);
            let bag_sig = region_hash(frame, bag_box);
            if manual_scan
                || (self.last_bag_scan.elapsed() >= std::time::Duration::from_secs(2)
                    && self.last_bag_sig != Some(bag_sig))
            {
                self.last_bag_scan = std::time::Instant::now();
                self.last_bag_sig = Some(bag_sig);
                let mut candidates: Vec<String> = self
                    .price_book
                    .by_name
                    .iter()
                    .filter(|(n, p)| {
                        let cat = p.category.as_str();
                        let is_exchange = crate::market::EXCHANGE_TYPES.contains(&cat);
                        let is_1x1_unique = matches!(
                            cat,
                            "UniqueTablets"
                                | "PrecursorTablets"
                                | "UniqueAccessories"
                                | "UniqueJewels"
                        ) && self.stash_id.is_1x1(n);
                        is_exchange || is_1x1_unique
                    })
                    .map(|(n, _)| n.clone())
                    .collect();
                // Include Waystone (Tier 1..16) & Wombgift catalog items as negative distractors so
                // map/wombgift icons match themselves and get ignored instead of false-matching loot.
                for item in &self.catalog.items {
                    if crate::occluder::is_ignored_bag_item(&item.name_en)
                        && !candidates.iter().any(|c| c == &item.name_en)
                    {
                        candidates.push(item.name_en.clone());
                    }
                }
                if !candidates.is_empty() {
                    let bag = InventoryPanel::scan_bag(
                        frame,
                        &inv_win,
                        &mut self.stash_id,
                        self.stack_digits.as_ref(),
                        &candidates,
                        self.settings.bag_skip_left_cols,
                    );
                    self.state.update_inventory(&bag, &self.price_book);
                    if manual_scan && !bag.items.is_empty() {
                        let bag_div: f64 = bag
                            .items
                            .iter()
                            .map(|(n, &qty)| {
                                self.price_book.find(n).map(|p| p.divine).unwrap_or(0.0)
                                    * qty as f64
                            })
                            .sum();
                        let total_qty: u32 = bag.items.values().sum();
                        summary_lines.push(format!(
                            "Bag: {:.2} div ({} items across {} kinds)",
                            bag_div,
                            total_qty,
                            bag.items.len()
                        ));
                    }
                    if self.settings.auto_map_runs {
                        if let Some(run) =
                            self.run_tracker.on_hideout_bag(&bag, &self.price_book)
                        {
                            tracing::info!(
                                area = %run.area,
                                net_div = run.net_div,
                                div_hr = run.div_per_hr,
                                "completed map run logged (hideout bag diff)"
                            );
                        }
                        let _ = self.poll_client_log(Some(&bag));
                    } else {
                        let _ = self.poll_client_log(None);
                    }
                } else {
                    let _ = self.poll_client_log(None);
                }
            } else {
                let _ = self.poll_client_log(None);
            }
        } else {
            let _ = self.poll_client_log(None);
        }

        // 3. Custom item filter (hovered tooltip OCR + tier matching + slot pins). Like every other
        // screen read it runs only on the scan key, never in the background.
        let mut filter_banner: Option<HudFilterBadge> = None;
        // Slot pins add up over several scans; leaving the tab or area clears them.
        if manual_scan
            && !self.is_in_map()
            && self.has_active_filter_rules()
            && !self.filter_db.is_empty()
        {
            let cursor_ref = cursor_screen.and_then(|(cx, cy)| {
                let lx = cx - screen_box.x;
                let ly = cy - screen_box.y;
                if lx < 0 || ly < 0 || lx >= screen_box.width || ly >= screen_box.height {
                    return None;
                }
                let rx = ((lx - view.crop_left) as f64 / view.scale).round() as i32;
                let ry = (ly as f64 / view.scale).round() as i32;
                if rx >= 0 && ry >= 0 && rx < frame.width as i32 && ry < frame.height as i32 {
                    Some((rx, ry))
                } else {
                    None
                }
            });

            // Keep search region <= 960x960 around cursor so header matching stays in the 512x512 FFT fast path
            let search_area = if let Some((rx, ry)) = cursor_ref {
                let w = 960i32.min(frame.width as i32);
                let h = 960i32.min(frame.height as i32);
                let x = (rx - w / 2).clamp(0, (frame.width as i32 - w).max(0));
                let y = (ry - (h * 2) / 3).clamp(0, (frame.height as i32 - h).max(0));
                PixelBox::new(x, y, w, h)
            } else {
                PixelBox::new(0, 0, frame.width as i32, frame.height as i32)
            };

            let tooltips = self.occluders.find_tooltips_fast(
                frame,
                search_area,
                self.config.popup_scale,
                false,
            );

            // Pick the non-currency/non-gem tooltip closest to cursor (or first when offline)
            let chosen = tooltips
                .into_iter()
                .filter(|tt| {
                    let k = tt.kind.to_ascii_lowercase();
                    !k.contains("currency") && !k.contains("gem")
                })
                .min_by_key(|tt| {
                    if let Some((rx, ry)) = cursor_ref {
                        let cx = tt.bounds.x + tt.bounds.width / 2;
                        let cy = tt.bounds.y + tt.bounds.height / 2;
                        (cx - rx).unsigned_abs() + (cy - ry).unsigned_abs()
                    } else {
                        0
                    }
                });

            if let Some(tt) = chosen {
                let crop = frame.crop(tt.bounds.to_rect());
                if let Ok(lines) = ocr.recognize_lines(&crop)
                    && let Some(parsed) = parse_item_lines(
                        &lines,
                        ItemRarity::from_header_kind(&tt.kind),
                        &self.filter_db,
                    )
                    && let Some(m) = evaluate_first_match(&parsed, &self.filter_config) {
                        let subline = if m.style.show_matched_mods
                            && !m.matched_mod_chips.is_empty()
                        {
                            Some(m.matched_mod_chips.join("  ·  "))
                        } else {
                            None
                        };
                        let banner_h = if subline.is_some() { 50 } else { 30 };
                        let banner_w = tt.bounds.width.clamp(250, 560);
                        let bx = tt
                            .bounds
                            .x
                            .clamp(8, (frame.width as i32 - banner_w - 8).max(8));
                        let by = if tt.bounds.y >= banner_h + 10 {
                            tt.bounds.y - banner_h - 6
                        } else {
                            (tt.bounds.y + tt.bounds.height + 6)
                                .min(frame.height as i32 - banner_h - 8)
                        };
                        filter_banner = Some(HudFilterBadge {
                            bounds: PixelBox::new(bx, by, banner_w, banner_h),
                            label: m.style.label_text.clone(),
                            subline,
                            icon: m.style.icon,
                            color: m.style.color.clone(),
                            bg_color: m.style.bg_color.clone(),
                            font_size: m.style.font_size as f32,
                            is_pin: false,
                        });

                        // Optionally stamp a compact persistent slot pin right where the cursor sits
                        if m.style.pin_on_slot
                            && let Some((rx, ry)) = cursor_ref
                        {
                            let pin_w = 108;
                            let pin_h = 22;
                            let px = (rx - pin_w / 2)
                                .clamp(6, (frame.width as i32 - pin_w - 6).max(6));
                            let py = (ry - pin_h / 2)
                                .clamp(6, (frame.height as i32 - pin_h - 6).max(6));
                            let already = self.pinned_filter_badges.iter().any(|p| {
                                (p.bounds.x - px).abs() < 34 && (p.bounds.y - py).abs() < 34
                            });
                            if !already {
                                if self.pinned_filter_badges.len() >= 48 {
                                    self.pinned_filter_badges.remove(0);
                                }
                                let short_lbl: String =
                                    m.style.label_text.chars().take(12).collect();
                                self.pinned_filter_badges.push(HudFilterBadge {
                                    bounds: PixelBox::new(px, py, pin_w, pin_h),
                                    label: short_lbl,
                                    subline: None,
                                    icon: m.style.icon,
                                    color: m.style.color,
                                    bg_color: m.style.bg_color,
                                    font_size: 11.5,
                                    is_pin: true,
                                });
                            }
                        }
                    }
            }
        }

        let mut filter_badges = self.pinned_filter_badges.clone();
        filter_badges.extend(filter_banner);

        // 4. Session profit HUD summary line
        if self.settings.auto_map_runs
            && let Some(last) = self.run_tracker.session_runs.last()
        {
            summary_lines.push(format!(
                "Last: {} {:+.2} div | Session: {:.2} div/hr ({} maps)",
                last.area,
                last.net_div,
                self.run_tracker.session_div_per_hr(),
                self.run_tracker.session_runs.len()
            ));
        }

        if labels.is_empty() && summary_lines.is_empty() && filter_badges.is_empty() {
            if self.last_scene.is_some() {
                self.last_scene = None;
                return FrameOutcome::Clear;
            }
            return FrameOutcome::Unchanged;
        }

        let scene = HudScene {
            screen: screen_box,
            scale: view.scale,
            crop_left: view.crop_left,
            labels,
            summary_lines,
            summary_anchor,
            cutouts,
            upgrade_card: None,
            unveil_card: None,
            expedition_card: None,
            filter_badges,
            theme: self.settings.theme.clone(),
        };
        if self.last_scene.as_ref() == Some(&scene) {
            return FrameOutcome::Unchanged;
        }
        self.last_scene = Some(scene.clone());
        FrameOutcome::Draw(Box::new(scene))
    }

    /// Run full non-mutating diagnostic pass on a captured frame (`Alt+Shift+F`).
    pub fn diagnose_frame(&self, raw_frame: &ImageBgr, ocr: &dyn OcrProvider) -> DiagnosticReport {
        let view = GameView::new(raw_frame.width as i32, raw_frame.height as i32);
        let frame_cow = view.normalize(raw_frame);
        let frame: &ImageBgr = frame_cow.as_ref();
        let stash_top_scores = self
            .stash_reader
            .diagnose_top_scores(frame, 6)
            .into_iter()
            .map(|(kind, mode, dx, dy, score, blank_score)| StashScoreDiag {
                kind,
                mode,
                dx,
                dy,
                score,
                blank_score,
            })
            .collect();
        let stash_detected = self.stash_reader.locate(frame);
        let (stash_present_slots, stash_sample_slots) = if let Some(ref w) = stash_detected {
            let slots = self.stash_reader.read(frame, w);
            let present: Vec<_> = slots.into_iter().filter(|s| s.present).collect();
            let count = present.len();
            let sample = present
                .into_iter()
                .take(12)
                .map(|s| (s.index, s.name, s.stack_count, s.covered))
                .collect();
            (count, sample)
        } else {
            (0, Vec::new())
        };
        let inventory_detected = self.inventory.locate(frame);
        let remnants_detected = self.remnant_reader.locate(frame);
        let rumours_detected = self
            .rumour_locator
            .locate(frame, self.config.popup_scale);
        let tooltips = self
            .occluders
            .find_tooltips(
                frame,
                PixelBox::new(0, 0, frame.width as i32, frame.height as i32),
                self.config.popup_scale,
            )
            .into_iter()
            .map(|tt| {
                let crop = frame.crop(tt.bounds.to_rect());
                let ocr_lines = ocr.recognize_lines(&crop).unwrap_or_default();
                TooltipDiag {
                    kind: tt.kind,
                    bounds: tt.bounds,
                    ocr_lines,
                }
            })
            .collect();
        DiagnosticReport {
            raw_width: raw_frame.width,
            raw_height: raw_frame.height,
            ref_width: view.ref_w,
            ref_height: view.ref_h,
            scale: view.scale,
            league: self.price_book.league.clone(),
            price_book_items: self.price_book.by_name.len(),
            ex_per_div: self.price_book.ex_per_div,
            stash_top_scores,
            stash_detected,
            stash_present_slots,
            stash_sample_slots,
            inventory_detected,
            remnants_detected,
            rumours_detected,
            tooltips,
            last_scene_labels: self.last_scene.as_ref().map(|s| s.labels.len()).unwrap_or(0),
            last_scene_summary: self
                .last_scene
                .as_ref()
                .map(|s| s.summary_lines.clone())
                .unwrap_or_default(),
        }
    }
}

/// Compact divine number formatting matching the #5 corner HUD design:
/// `>=100 -> 1259`, `>=10 -> 48.1`, `>=1 -> 6.77`, `>=0.01 -> .85`.
fn fmt_compact_num(v: f64) -> String {
    if v >= 100.0 {
        format!("{}", v.round() as i64)
    } else if v >= 10.0 {
        format!("{v:.1}")
    } else if v >= 1.0 {
        format!("{v:.2}")
    } else {
        let s = format!("{v:.2}");
        s.strip_prefix('0').unwrap_or(&s).to_string()
    }
}

/// Ultra-fast subsampled FNV-1a pixel hash (~0.05 ms) to detect whether a UI region changed.
fn region_hash(img: &ImageBgr, area: PixelBox) -> u64 {
    let r = area.to_rect().intersect(img.bounds());
    if r.is_empty() {
        return 0;
    }
    let mut h: u64 = 0xcbf29ce484222325;
    let step_y = (r.height as usize / 24).max(1);
    let step_x = (r.width as usize / 24).max(1);
    for y in (r.y as usize..r.bottom() as usize).step_by(step_y) {
        let row = y * img.width;
        for x in (r.x as usize..r.right() as usize).step_by(step_x) {
            let i = (row + x) * 3;
            // Quantize to top 4 bits per channel to ignore 1-LSB dithering noise
            let q = ((img.data[i] >> 4) as u64)
                | (((img.data[i + 1] >> 4) as u64) << 4)
                | (((img.data[i + 2] >> 4) as u64) << 8);
            h ^= q;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_data_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("data")
    }

    /// Reads the same magic Energy Shield tiara from every crop and counts the reads.
    #[derive(Default)]
    struct TiaraOcr(std::sync::atomic::AtomicUsize);
    impl OcrProvider for TiaraOcr {
        fn recognize_lines(&self, _bgr: &ImageBgr) -> anyhow::Result<Vec<String>> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok([
                "Exarch's Ancestral Tiara of Bameth",
                "Energy Shield: 196",
                "Requires Level 75, 138 Int",
                "36% increased Energy Shield",
                "+38 to maximum Life",
                "+26% to Chaos Resistance",
            ]
            .map(str::to_string)
            .to_vec())
        }
    }

    #[test]
    fn item_filter_is_opt_in_and_reads_the_screen_only_on_the_scan_key() {
        let tmp = std::env::temp_dir().join(format!("poe2_engine_filter_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let mut engine = OverlayEngine::load(test_data_dir(), &tmp, Settings::default(), None)
            .expect("engine load");
        let mut frame = ImageBgr::new(2560, 1440, [12, 12, 12]);
        crate::occluder::paint_test_magic_tooltip(
            &mut frame,
            &test_data_dir().join("ui"),
            (1000, 400),
            520,
            engine.config.popup_scale,
        );
        let screen = PixelBox::new(0, 0, 2560, 1440);
        let cursor = Some((1250, 600));
        let ocr = TiaraOcr::default();
        let reads = || ocr.0.load(std::sync::atomic::Ordering::Relaxed);

        // Off by default: the scan key does not read the tooltip.
        assert!(!engine.has_active_filter_rules());
        let off = engine.process_manual_scan_at(&frame, screen, &ocr, cursor);
        assert!(!matches!(off, FrameOutcome::Draw(_)));
        assert_eq!(reads(), 0);

        // Switched on: background frames still never read it.
        let mut cfg = engine.filter_config.clone();
        cfg.enabled = true;
        engine.set_filter_config(cfg);
        for _ in 0..3 {
            engine.process_frame(&frame, screen, &ocr);
            engine.process_frame_with_mode(&frame, screen, &ocr, true);
        }
        assert_eq!(reads(), 0, "the item filter must not read the screen in the background");

        // The scan key reads it once and draws the matching rule's badge.
        let FrameOutcome::Draw(scene) = engine.process_manual_scan_at(&frame, screen, &ocr, cursor)
        else {
            panic!("the hovered tiara matches a starter rule, so the scan must draw a badge");
        };
        assert_eq!(reads(), 1);
        assert_eq!(scene.filter_badges.iter().filter(|b| !b.is_pin).count(), 1);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn point_in_active_panels_keeps_panel_clicks_and_dismisses_outside_clicks() {
        let tmp = std::env::temp_dir().join(format!("poe2_engine_panels_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let mut engine = OverlayEngine::load(test_data_dir(), &tmp, Settings::default(), None)
            .expect("engine load");

        // 2560x1440 screen -> scale = 1.0 (matches REFERENCE_WIDTH=2560, REFERENCE_HEIGHT=1440)
        let scale = 1.0;
        engine.last_scene = Some(HudScene {
            screen: PixelBox::new(0, 0, 2560, 1440),
            scale,
            crop_left: 0,
            labels: Vec::new(),
            summary_lines: Vec::new(),
            summary_anchor: None,
            cutouts: Vec::new(),
            filter_badges: Vec::new(),
            upgrade_card: None,
            unveil_card: None,
            expedition_card: None,
            theme: engine.settings.theme.clone(),
        });
        engine.last_stash_cache = Some(CachedStashRender {
            window: StashTabWindow {
                kind: "Orbs".into(),
                mode: UiMode::KeyboardMouse,
                offset_x: 0,
                offset_y: 0,
                anchor_score: 0.95,
                window_box: PixelBox::new(50, 205, 810, 785),
            },
            floor_value: 0.0,
            tooltip_cutout: true,
            labels: Vec::new(),
            cutouts: Vec::new(),
            summary_line: None,
            summary_anchor: None,
        });
        engine.last_inv_win = Some(crate::occluder::InventoryWindow {
            mode: UiMode::KeyboardMouse,
            panel: PixelBox::new(1700, 110, 820, 1200),
            score: 0.92,
        });

        // Click inside stash grid (ref 400, 500) -> stays open
        assert!(engine.point_in_active_panels(400, 500));
        // Click inside inventory panel (ref 2000, 700) -> stays open
        assert!(engine.point_in_active_panels(2000, 700));
        // Click stash X close button (838, 90 — above window_box) -> clears!
        assert!(!engine.point_in_active_panels(838, 90));
        // Click stash tab header bar (200, 150 — above window_box) -> clears!
        assert!(!engine.point_in_active_panels(200, 150));
        // Click open ground in middle of screen to walk (1280, 720) -> clears!
        assert!(!engine.point_in_active_panels(1280, 720));

        // After clearing active stash, no point matches
        engine.clear_active_stash();
        assert!(!engine.point_in_active_panels(400, 500));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
