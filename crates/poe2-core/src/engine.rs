//! Unified `OverlayEngine` tying together all passive vision windows (Stash, Ritual Favours,
//! Expedition Remnants + Rune Chain, Island Rumours, Waystones/Tablets), `Client.txt` map
//! boundaries, inventory bag diffing, and atomic `state.json` / `runs.jsonl` persistence.

use crate::client_log::{ClientLogTailer, LogEvent};
use crate::market::PriceBook;
use crate::models::{
    AppearanceModel, Catalog, GameConfig, GameView, HudLabel, HudScene, PixelBox, PriceTier, UiMode,
};
use serde::Serialize;
use crate::occluder::{InventoryPanel, NumberGlyphs, OccluderDetector};
use crate::recognizer::{FavoursLocator, OmenGroups, RarityCorners, Recognizer, SelectionDetector};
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
    pub favours_locator: FavoursLocator,
    pub recognizer: Recognizer,
    pub omen_groups: OmenGroups,
    pub rarity_corners: RarityCorners,
    pub selection: SelectionDetector,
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
    pub client_log: Option<ClientLogTailer>,
    pub base_state_dir: PathBuf,
    pub state_path: PathBuf,
    pub history_path: PathBuf,
    pub runs_path: PathBuf,
    pub stash_history: Vec<StashHistoryPoint>,
    pub state: PlayerState,
    pub run_tracker: MapRunTracker,
    pub last_scene: Option<HudScene>,
    last_stash_sig: Option<u64>,
    last_stash_cache: Option<CachedStashRender>,
    last_clean_stash: Option<(String, Vec<HudLabel>)>,
    last_bag_sig: Option<u64>,
    last_inv_sig: Option<u64>,
    last_inv_win: Option<crate::occluder::InventoryWindow>,
    last_inv_tt_sig: Option<u64>,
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
    pub favours_detected: Option<crate::recognizer::FavoursGrid>,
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
        let (catalog_res, model_opt) = rayon::join(
            || Catalog::load(cat_dir.join("catalog.json")),
            || AppearanceModel::load(cat_dir.join("recognition-model.json")).ok(),
        );
        let catalog = catalog_res?;

        let ((stash_reader_res, (favours_res, rarity_res, sel_res)), ((inv_res, occ_res, glyphs_res), (remnant_res, rune_res, counter_digits))) =
            rayon::join(
                || {
                    rayon::join(
                        || StashTabReader::load(&ui),
                        || {
                            let (f, (r, s)) = rayon::join(
                                || FavoursLocator::load(&ui),
                                || rayon::join(|| RarityCorners::load(&ui), || SelectionDetector::load(&ui)),
                            );
                            (f, r, s)
                        },
                    )
                },
                || {
                    rayon::join(
                        || {
                            let (i, (o, g)) = rayon::join(
                                || InventoryPanel::load(&ui),
                                || rayon::join(|| OccluderDetector::load(&ui), || NumberGlyphs::load(&ui)),
                            );
                            (i, o, g)
                        },
                        || {
                            let (rm, (rb, cd)) = rayon::join(
                                || RemnantReader::load(&ui),
                                || rayon::join(|| RuneBook::load(data.join("runes")), || CounterDigits::load(&ui)),
                            );
                            (rm, rb, cd)
                        },
                    )
                },
            );

        let ((recognizer, omen_groups), ((rumour_loc_res, rumour_shapes_res), (ws_res, tab_res, names_de))) =
            rayon::join(
                || {
                    rayon::join(
                        || Recognizer::build(&catalog, &cat_dir, model_opt.as_ref()),
                        || OmenGroups::build(&catalog),
                    )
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
            );

        let stash_reader = stash_reader_res?;
        let stash_id = StashIdentifier::new(&catalog, &cat_dir);
        let stack_digits = stash_reader.digits().cloned();
        let favours_locator = favours_res?;
        let rarity_corners = rarity_res?;
        let selection = sel_res?;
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
        let run_tracker = MapRunTracker::new(&runs_path, league.clone());
        let client_log = client_txt.map(ClientLogTailer::new);
        if let Some(ref log) = client_log
            && let Some(ref area) = log.current_area
        {
            state.current_zone = Some(area.area_name.clone());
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
            favours_locator,
            recognizer,
            omen_groups,
            rarity_corners,
            selection,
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
            client_log,
            base_state_dir,
            state_path,
            history_path,
            runs_path,
            stash_history,
            state,
            run_tracker,
            last_scene: None,
            last_stash_sig: None,
            last_stash_cache: None,
            last_clean_stash: None,
            last_bag_sig: None,
            last_inv_sig: None,
            last_inv_win: None,
            last_inv_tt_sig: None,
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
            let _ = self.state.save_atomic(&self.state_path);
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
        self.stash_history = load_stash_history(&self.history_path);
        let prev_zone = self.state.current_zone.clone();
        let mut state = PlayerState::load_or_default(&self.state_path);
        state.league = new_league.clone();
        if state.current_zone.is_none() {
            state.current_zone = prev_zone;
        }
        self.state = state;
        self.run_tracker = MapRunTracker::new(&self.runs_path, new_league.clone());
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
    }

    fn record_history_point(&mut self) {
        let pt = StashHistoryPoint {
            timestamp: chrono::Utc::now(),
            total_div: self.state.stash_total_div,
        };
        let _ = append_stash_history(&self.history_path, &pt);
        self.stash_history.push(pt);
        if self.stash_history.len() > MAX_STASH_HISTORY_POINTS {
            let drain_to = self.stash_history.len() - MAX_STASH_HISTORY_POINTS;
            self.stash_history.drain(..drain_to);
        }
    }

    /// Poll `Client.txt` for map/hideout/AFK transitions and update rune chain & run ledger.
    pub fn poll_client_log(&mut self, latest_bag: Option<&crate::occluder::BagSnapshot>) {
        let Some(tailer) = &mut self.client_log else {
            return;
        };
        let events = tailer.poll();
        for ev in events {
            let prev_identity = self
                .run_tracker
                .active_map_identity()
                .map(|(n, s)| (n.to_string(), s));
            if let LogEvent::Area(ref area) = ev {
                self.state.current_zone = Some(area.area_name.clone());
                if !area.is_haven {
                    let is_same_map = prev_identity
                        .as_ref()
                        .is_some_and(|(n, s)| n == &area.area_name && *s == area.seed);
                    if !is_same_map {
                        self.rune_chain.clear_for_new_map();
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
    }

    /// Process a single raw captured game frame (any resolution) and produce the HUD outcome +
    /// update `state.json` passively.
    pub fn process_frame(
        &mut self,
        raw_frame: &ImageBgr,
        screen_box: PixelBox,
        ocr: &dyn OcrProvider,
    ) -> FrameOutcome {
        self.process_frame_with_mode(raw_frame, screen_box, ocr, false)
    }

    /// Process a frame with an optional `hover_only` hint (true when the user is only moving the
    /// mouse without clicking/typing over an already-open stash tab, allowing tooltip cutout updates
    /// in ~10-15ms without re-running full stash slot/digit OCR).
    pub fn process_frame_with_mode(
        &mut self,
        raw_frame: &ImageBgr,
        screen_box: PixelBox,
        ocr: &dyn OcrProvider,
        hover_only: bool,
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
            let can_reuse_stash = self.last_stash_sig == Some(stash_sig)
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
                        let min_div = self.settings.floor_value.max(0.01);
                        if stack_div + 1e-9 < min_div {
                            continue;
                        }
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
                            text: fmt_compact_num(stack_div),
                            tier: self.settings.theme.classify(stack_div),
                            mark: None,
                            caption: Some(name.clone()),
                            highlight: false,
                            unit_hint,
                            show_div_icon: true,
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
                let any_covered = slots.iter().any(|s| s.present && s.covered);
                let prev_clean_count = self
                    .last_clean_stash
                    .as_ref()
                    .filter(|(k, _)| k == &win.kind)
                    .map(|(_, l)| l.len())
                    .unwrap_or(0);
                let missing_slots = labels.len() < prev_clean_count;
                let need_tooltip_scan =
                    (self.settings.tooltip_cutout && (any_covered || missing_slots))
                        || (!any_covered && missing_slots);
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

                if !any_covered && !tooltip_occluded {
                    // Clean unoccluded frame with loaded prices: save full label snapshot for cutout mode
                    // (never save an empty snapshot before prices load, which caused labels=0 on hover startup!).
                    if has_prices && !labels.is_empty() {
                        self.last_clean_stash = Some((win.kind.clone(), labels.clone()));
                    }
                    if has_prices {
                        self.state
                            .update_stash_tab(&win.kind, &slots, &self.price_book);
                        let _ = self.state.save_atomic(&self.state_path);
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
                    // Stash just closed: clear immediately without burning 50-100ms on
                    // Ritual/Inventory checks on the close frame.
                    self.last_scene = None;
                    return FrameOutcome::Clear;
                }
            }
        } else {
            self.last_stash_sig = None;
            self.last_stash_cache = None;
        }

        // 2. Check Ritual Favours grid
        if labels.is_empty()
            && self.settings.auto_ritual
            && let Some(grid) = self.favours_locator.locate(frame)
        {
            let mut items = self.recognizer.recognize(frame, &grid);
            self.omen_groups.mark_greyed(frame, &mut items);
            self.rarity_corners.unmask(frame, &self.catalog, &mut items);
            let occs = self
                .occluders
                .find_tooltips(frame, grid.bounds.inflate(200), self.config.popup_scale);
            let mut best_div = 0.0f64;
            let mut best_idx = None;

            for it in &items {
                if occs.iter().any(|o| o.bounds.overlaps(it.bounds, 10)) {
                    continue;
                }
                if it.uncertain {
                    labels.push(HudLabel {
                        bounds: it.bounds,
                        text: if it.group.is_some() { "!" } else { "?" }.into(),
                        tier: PriceTier::Low,
                        mark: Some("uncertain".into()),
                        caption: None,
                        highlight: false,
                        unit_hint: None,
                        show_div_icon: false,
                        color: None,
                        font_size: None,
                        dim: true,
                    });
                    continue;
                }
                if let Some(p) = self.price_book.find(&it.name) {
                    if p.divine > best_div {
                        best_div = p.divine;
                        best_idx = Some(labels.len());
                    }
                    let (tier_idx, style) = self.settings.theme.resolve_tier(p.divine);
                    let is_dim =
                        tier_idx == 0 && self.settings.theme.effective_tiers().len() > 1;
                    labels.push(HudLabel {
                        bounds: it.bounds,
                        text: fmt_compact_num(p.divine),
                        tier: self.settings.theme.classify(p.divine),
                        mark: None,
                        caption: Some(it.name.clone()),
                        highlight: false,
                        unit_hint: None,
                        show_div_icon: true,
                        color: Some(style.color),
                        font_size: Some(style.size),
                        dim: is_dim,
                    });
                }
            }
            if let Some(bi) = best_idx
                && let Some(lbl) = labels.get_mut(bi)
            {
                lbl.highlight = true;
            }
        }

        // 3. Throttled Inventory panel -> Waystone/Tablet tooltips + bag snapshot
        // - Completely skipped while inside a combat map (no Waystone staging or hideout bag diff).
        // - Never run on the same tick a stash tab switched.
        // - Uses an ultra-fast ~0.02ms right-half pixel hash (`last_inv_sig`) to skip redundant FFTs
        //   completely whenever the right side of the screen hasn't changed!
        let run_inv_checks = !self.is_in_map()
            && !stash_changed
            && (self.last_inv_locate.elapsed() >= std::time::Duration::from_millis(900)
                || self.last_inv_win.is_some())
            && (self.last_tooltip_scan.elapsed() >= std::time::Duration::from_millis(450)
                || self.last_bag_scan.elapsed() >= std::time::Duration::from_secs(2));

        let inv_found = if run_inv_checks {
            let right_x = (frame.width as f64 * 0.45) as i32;
            let inv_area = PixelBox::new(right_x, 40, frame.width as i32 - right_x, frame.height as i32 - 80);
            let inv_sig = region_hash(frame, inv_area);
            if self.last_inv_sig == Some(inv_sig) {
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
                && self.last_inv_tt_sig != Some(tt_sig)
                && self.last_tooltip_scan.elapsed() >= std::time::Duration::from_millis(650)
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

            // Passive hideout inventory scan at most once every 2s and only when bag pixels change
            let bag_box = PixelBox::new(inv_win.panel.x, inv_win.panel.y + 650, inv_win.panel.width, 380);
            let bag_sig = region_hash(frame, bag_box);
            if self.last_bag_scan.elapsed() >= std::time::Duration::from_secs(2)
                && self.last_bag_sig != Some(bag_sig)
            {
                self.last_bag_scan = std::time::Instant::now();
                self.last_bag_sig = Some(bag_sig);
                let candidates: Vec<String> = self
                    .price_book
                    .by_name
                    .iter()
                    .filter(|(_, p)| crate::market::EXCHANGE_TYPES.contains(&p.category.as_str()))
                    .map(|(n, _)| n.clone())
                    .collect();
                if !candidates.is_empty() {
                    let bag = InventoryPanel::scan_bag(
                        frame,
                        &inv_win,
                        &mut self.stash_id,
                        self.stack_digits.as_ref(),
                        &candidates,
                    );
                    self.state.update_inventory(&bag, &self.price_book);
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
                        self.poll_client_log(Some(&bag));
                    } else {
                        self.poll_client_log(None);
                    }
                } else {
                    self.poll_client_log(None);
                }
            } else {
                self.poll_client_log(None);
            }
        } else {
            self.poll_client_log(None);
        }

        // 4. Session profit HUD summary line
        if self.settings.auto_map_runs && !self.run_tracker.session_runs.is_empty() {
            let last = self.run_tracker.session_runs.last().unwrap();
            summary_lines.push(format!(
                "Last: {} {:+.2} div | Session: {:.2} div/hr ({} maps)",
                last.area,
                last.net_div,
                self.run_tracker.session_div_per_hr(),
                self.run_tracker.session_runs.len()
            ));
        }

        if labels.is_empty() && summary_lines.is_empty() {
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
        let favours_detected = self.favours_locator.locate(frame);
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
            favours_detected,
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
