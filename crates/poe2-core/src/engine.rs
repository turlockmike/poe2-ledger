//! Unified `OverlayEngine` tying together all passive vision windows (Stash, Ritual Favours,
//! Expedition Remnants + Rune Chain, Island Rumours, Waystones/Tablets), `Client.txt` map
//! boundaries, inventory bag diffing, and atomic `state.json` / `runs.jsonl` persistence.

use crate::client_log::{ClientLogTailer, LogEvent};
use crate::market::{Price, PriceBook};
use crate::models::{
    AppearanceModel, Catalog, GameConfig, GameView, HudLabel, HudScene, PixelBox, PriceTier,
};
use crate::occluder::{InventoryPanel, NumberGlyphs, OccluderDetector};
use crate::recognizer::{FavoursLocator, OmenGroups, RarityCorners, Recognizer, SelectionDetector};
use crate::rumours::{RumourBook, RumourPanelLocator, RumourShapes};
use crate::runes::{CounterDigits, RemnantReader, RuneBook, RuneChain};
use crate::stack_digits::StackDigitReader;
use crate::stash::{StashIdentifier, StashTabReader};
use crate::state::{MapRunTracker, NameDictionary, PlayerState, Settings};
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
    pub state_path: PathBuf,
    pub state: PlayerState,
    pub run_tracker: MapRunTracker,
    pub last_scene: Option<HudScene>,
}

pub enum FrameOutcome {
    Draw(HudScene),
    Unchanged,
    Clear,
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
        let state_dir = state_dir.as_ref();
        std::fs::create_dir_all(state_dir)?;

        let catalog = Catalog::load(cat_dir.join("catalog.json"))?;
        let model = AppearanceModel::load(cat_dir.join("recognition-model.json")).ok();
        let stash_reader = StashTabReader::load(&ui)?;
        let stash_id = StashIdentifier::new(&catalog, &cat_dir);
        let stack_digits = StackDigitReader::load(ui.join("stack-digits")).ok();
        let favours_locator = FavoursLocator::load(&ui)?;
        let recognizer = Recognizer::build(&catalog, &cat_dir, model.as_ref());
        let omen_groups = OmenGroups::build(&catalog);
        let rarity_corners = RarityCorners::load(&ui)?;
        let selection = SelectionDetector::load(&ui)?;
        let inventory = InventoryPanel::load(&ui)?;
        let occluders = OccluderDetector::load(&ui)?;
        let number_glyphs = NumberGlyphs::load(&ui)?;
        let remnant_reader = RemnantReader::load(&ui)?;
        let rune_book = RuneBook::load(data.join("runes"))?;
        let counter_digits = CounterDigits::load(&ui);
        let rumour_locator = RumourPanelLocator::load(&ui)?;
        let rumour_shapes = RumourShapes::load(data.join("rumours").join("en-lines.json"))?;
        let waystones = WaystoneCatalog::load(data.join("waystones").join("mods.json"))?;
        let tablets = TabletCatalog::load(data.join("tablets").join("mods.json"))?;
        let names_de = NameDictionary::load_de(data.join("names").join("de.json")).unwrap_or_default();

        let league = settings
            .league
            .clone()
            .unwrap_or_else(|| "Standard".to_string());
        let state_path = state_dir.join("state.json");
        let runs_path = state_dir.join("runs.jsonl");
        let mut state = PlayerState::load_or_default(&state_path);
        if state.league.is_empty() {
            state.league = league.clone();
        }
        let run_tracker = MapRunTracker::new(runs_path, league.clone());
        let client_log = client_txt.map(ClientLogTailer::new);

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
            state_path,
            state,
            run_tracker,
            last_scene: None,
        })
    }

    /// Poll `Client.txt` for map/hideout/AFK transitions and update rune chain & run ledger.
    pub fn poll_client_log(&mut self, latest_bag: Option<&crate::occluder::BagSnapshot>) {
        let Some(tailer) = &mut self.client_log else {
            return;
        };
        let events = tailer.poll();
        for ev in events {
            if let LogEvent::Area(ref area) = ev {
                self.state.current_zone = Some(area.area_name.clone());
                if !area.is_haven {
                    self.rune_chain.clear_for_new_map();
                }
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
        let view = GameView::new(raw_frame.width as i32, raw_frame.height as i32);
        let frame = view.normalize(raw_frame);
        let mut labels = Vec::new();
        let mut summary_lines = Vec::new();

        // 1. Check Stash tab (if enabled)
        if self.settings.auto_stash
            && let Some(win) = self.stash_reader.locate(&frame)
        {
            let mut slots = self.stash_reader.read(&frame, &win);
            let cats = self.stash_reader.categories_of(&win.kind).to_vec();
            let candidates: Vec<String> = self
                .price_book
                .by_name
                .iter()
                .filter(|(_, p)| cats.is_empty() || cats.contains(&p.category))
                .map(|(n, _)| n.clone())
                .collect();

            for slot in &mut slots {
                if !slot.present {
                    continue;
                }
                if slot.name.is_none() || slot.alternatives.is_some() {
                    slot.name = self
                        .stash_id
                        .verify_or_identify(&frame, &win.kind, slot, &candidates);
                }
                if slot.covered {
                    continue;
                }
                if let Some(name) = &slot.name
                    && let Some(price) = self.price_book.find(name)
                    && !price.below_floor(
                        self.settings.floor_value,
                        &self.settings.floor_unit,
                        self.price_book.ex_per_div,
                        self.price_book.chaos_per_div,
                    )
                {
                    let count = slot.stack_count.unwrap_or(1);
                    let text = if count > 1 {
                        let stack_div = price.divine * count as f64;
                        let stack_price = Price {
                            divine: stack_div,
                            exalted: stack_div * self.price_book.ex_per_div,
                            chaos: stack_div * self.price_book.chaos_per_div,
                            listings: price.listings,
                            category: price.category.clone(),
                        };
                        format!("{} ({})", price.format_in(&self.settings.price_unit), stack_price.format_in(&self.settings.price_unit))
                    } else {
                        price.format_in(&self.settings.price_unit)
                    };
                    labels.push(HudLabel {
                        bounds: slot.bounds,
                        text,
                        tier: price.tier(),
                        mark: None,
                        caption: Some(name.clone()),
                        highlight: false,
                    });
                }
            }

            self.state
                .update_stash_tab(&win.kind, &slots, &self.price_book);
            let _ = self.state.save_atomic(&self.state_path);
            if let Some(ts) = self.state.stash.get(&win.kind) {
                summary_lines.push(format!(
                    "{}: {:.2} div | Stash Total: {:.2} div",
                    win.kind, ts.total_div, self.state.stash_total_div
                ));
            }
        }

        // 2. Check Ritual Favours grid
        if labels.is_empty()
            && self.settings.auto_ritual
            && let Some(grid) = self.favours_locator.locate(&frame)
        {
            let mut items = self.recognizer.recognize(&frame, &grid);
            self.omen_groups.mark_greyed(&frame, &mut items);
            self.rarity_corners.unmask(&frame, &self.catalog, &mut items);
            let occs = self
                .occluders
                .find_tooltips(&frame, grid.bounds.inflate(200), self.config.popup_scale);
            let mut best_div = 0.0f64;
            let mut best_idx = None;

            for (idx, it) in items.iter().enumerate() {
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
                    });
                    continue;
                }
                if let Some(p) = self.price_book.find(&it.name) {
                    if p.divine > best_div {
                        best_div = p.divine;
                        best_idx = Some(labels.len());
                    }
                    labels.push(HudLabel {
                        bounds: it.bounds,
                        text: p.format_in(&self.settings.price_unit),
                        tier: p.tier(),
                        mark: None,
                        caption: Some(it.name.clone()),
                        highlight: false,
                    });
                }
                let _ = idx;
            }
            if let Some(bi) = best_idx
                && let Some(lbl) = labels.get_mut(bi)
            {
                lbl.highlight = true;
            }
        }

        // 3. Check Inventory panel -> Waystone/Tablet tooltips + bag snapshot
        if let Some(inv_win) = self.inventory.locate(&frame) {
            let tooltips = self.occluders.find_tooltips(
                &frame,
                PixelBox::new(0, 0, frame.width as i32, (frame.height as f64 * 0.85) as i32),
                self.config.popup_scale,
            );
            for tt in tooltips {
                let crop = frame.crop(tt.bounds.to_rect());
                if let Ok(lines) = ocr.recognize_lines(&crop) {
                    let ws = self.waystones.parse_tooltip(&lines);
                    if ws.tier.is_some() {
                        self.run_tracker.stage_waystone(ws.clone(), 0.0);
                        summary_lines.push(format!(
                            "Waystone T{} ({} mods)",
                            ws.tier.unwrap_or(0),
                            ws.mods.len()
                        ));
                        continue;
                    }
                    let tab = self.tablets.parse_tooltip(&lines);
                    if tab.kind.is_some() {
                        self.run_tracker.stage_tablet(tab.clone(), 0.0);
                        summary_lines.push(format!(
                            "{} ({} uses, {} mods)",
                            tab.kind.as_deref().unwrap_or("Tablet"),
                            tab.uses_remaining.unwrap_or(0),
                            tab.mods.len()
                        ));
                    }
                }
            }

            // Passive hideout inventory scan for pre/post map bag diffing
            let candidates: Vec<String> = self.price_book.by_name.keys().cloned().collect();
            if !candidates.is_empty() {
                let bag = InventoryPanel::scan_bag(
                    &frame,
                    &inv_win,
                    &mut self.stash_id,
                    self.stack_digits.as_ref(),
                    &candidates,
                );
                self.state.update_inventory(&bag, &self.price_book);
                self.run_tracker.observe_hideout_bag(bag.clone());
                self.poll_client_log(Some(&bag));
            }
        } else {
            self.poll_client_log(None);
        }

        // 4. Session profit HUD summary line
        if !self.run_tracker.session_runs.is_empty() {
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
            labels,
            summary_lines,
        };
        if self.last_scene.as_ref() == Some(&scene) {
            return FrameOutcome::Unchanged;
        }
        self.last_scene = Some(scene.clone());
        FrameOutcome::Draw(scene)
    }
}
