//! State owned by the HUD worker thread, and its startup.

use super::decide::{HotkeyGate, base_scene};
use super::resync_now;
use super::surface::HudSlot;
use crate::build_worker::{BuildEvt, BuildReq};
use crate::craft_lab_worker::{CraftLabEvt, CraftLabReq};
use crate::web::CompanionSnapshot;
use crate::worker_commands::AsyncSyncTasks;
use anyhow::Result;
use poe2_core::engine::OverlayEngine;
use poe2_core::market::PriceBook;
use poe2_core::models::{HudScene, HudUpgradeCard, PixelBox};
use poe2_core::rare::{CraftPriceBook, MarketCompBook};
use poe2_craft_solver::Poe2Db;
use poe2_win::capture::GameWindowInfo;
use poe2_win::capture::win::{GdiCapturer, WindowTracker};
use poe2_win::input::ScanKey;
use poe2_win::input::win::KeyEdgeTracker;
use poe2_win::ocr::WinRtOcr;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};

/// One parsed data file, with the path and mtime it was read from.
pub(super) type FileCache<T> = Option<(PathBuf, SystemTime, T)>;

/// Data files reloaded when their mtime changes.
#[derive(Default)]
pub(super) struct DataCaches {
    pub(super) craft_prices: FileCache<CraftPriceBook>,
    pub(super) market_comps: FileCache<MarketCompBook>,
    pub(super) poe2db: FileCache<Poe2Db>,
}

/// `F6` / `F7` overlay position, and the screen areas whose clicks keep the HUD open.
#[derive(Default)]
pub(super) struct PanelState {
    pub(super) reprice_tab_name: Option<String>,
    pub(super) reprice_empty_banner: bool,
    pub(super) reprice_panel_rect: Option<PixelBox>,
    pub(super) craft_stash_tab_idx: Option<usize>,
    pub(super) craft_stash_panel_rect: Option<PixelBox>,
    pub(super) unveil_exempt_rects: Vec<PixelBox>,
}

/// `Ctrl+C` seen; waiting for PoE2 to write the clipboard.
#[derive(Debug, Clone, Copy)]
pub(super) struct PendingCopy {
    pub(super) started: Instant,
    pub(super) seq_before: u32,
    pub(super) x: i32,
    pub(super) y: i32,
}

/// Craft card requested from the Craft Lab worker and not fully drawn yet.
#[derive(Debug, Clone)]
pub(super) struct PendingCraftCard {
    pub(super) req_id: u64,
    pub(super) raw_text: String,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) started: Instant,
}

/// `Ctrl+C` card on screen, kept so `F9` can fetch live Trade2 comps for it.
#[derive(Debug, Clone)]
pub(super) struct ShownItem {
    pub(super) raw_text: String,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) is_unique: bool,
    pub(super) card: HudUpgradeCard,
}

/// Finished background roll-filtered Trade2 lookup for a Unique.
pub(super) struct UniqueCompsDone {
    pub(super) req_id: u64,
    pub(super) roll: poe2_merchant::UniqueRollReport,
    pub(super) ninja_floor_div: Option<f64>,
    pub(super) comps: Option<poe2_merchant::LiveCompsResult>,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) started: Instant,
}

/// Everything about the last `Ctrl+C` item.
pub(super) struct CopyState {
    pub(super) pending_copy: Option<PendingCopy>,
    /// Monotonic Craft Lab solve request ID (prevents stale snapshot hijack & 500 Hz spin).
    pub(super) next_craft_req_id: u64,
    pub(super) pending_craft: Option<PendingCraftCard>,
    pub(super) shown: Option<ShownItem>,
    pub(super) unique_tx: mpsc::Sender<UniqueCompsDone>,
    pub(super) unique_rx: mpsc::Receiver<UniqueCompsDone>,
    pub(super) next_unique_req_id: u64,
    pub(super) active_unique_req_id: Option<u64>,
}

impl CopyState {
    fn new() -> Self {
        let (unique_tx, unique_rx) = mpsc::channel();
        Self {
            pending_copy: None,
            next_craft_req_id: 0,
            pending_craft: None,
            shown: None,
            unique_tx,
            unique_rx,
            next_unique_req_id: 0,
            active_unique_req_id: None,
        }
    }

    pub(super) fn is_pending(&self) -> bool {
        self.pending_craft.is_some() || self.pending_copy.is_some()
    }
}

/// What the current pass of the worker loop has seen and still has to do.
#[derive(Default)]
pub(super) struct Tick {
    pub(super) win: Option<GameWindowInfo>,
    pub(super) poe_attached: bool,
    pub(super) poe_in_front: bool,
    pub(super) trigger_scan: bool,
    pub(super) trigger_unveil: bool,
    pub(super) trigger_diag: bool,
    /// Why the HUD has to be cleared this pass; the last reason found wins.
    pub(super) clear_reason: Option<&'static str>,
}

/// Paths and league settings the worker is started with.
pub(super) struct WorkerConfig {
    pub(super) data_dir: PathBuf,
    pub(super) state_dir: PathBuf,
    pub(super) league: String,
    pub(super) auto_detect_league: bool,
    pub(super) available_leagues: Vec<String>,
    pub(super) pob2_exe: Option<PathBuf>,
    pub(super) build_xml: Option<PathBuf>,
}

/// Background jobs and OS handles made by [`HudWorker::start`]. Tests supply offline ones.
pub(super) struct WorkerParts {
    pub(super) tasks: AsyncSyncTasks,
    pub(super) price_rx: mpsc::Receiver<PriceBook>,
    pub(super) leagues_rx: mpsc::Receiver<Vec<String>>,
    pub(super) build_req_tx: mpsc::Sender<BuildReq>,
    pub(super) build_evt_rx: mpsc::Receiver<BuildEvt>,
    pub(super) craft_req_tx: mpsc::Sender<CraftLabReq>,
    pub(super) craft_evt_rx: mpsc::Receiver<CraftLabEvt>,
    pub(super) keys: KeyEdgeTracker,
    /// Types `/hideout` into the given game window. Tests replace it so nothing is typed.
    pub(super) send_hideout: fn(isize) -> Result<()>,
    pub(super) hud: HudSlot,
}

/// State of the HUD worker thread.
///
/// The fields from `hud` down are in shutdown order, because fields drop in declaration order:
/// overlay window, capture, hotkey thread, then worker channels. `engine` is borrowed so that it
/// outlives the worker-done flag, which is raised right after this struct is dropped.
pub(super) struct HudWorker<'a> {
    pub(super) engine: &'a mut OverlayEngine,
    pub(super) web_snap: &'a Arc<Mutex<CompanionSnapshot>>,
    pub(super) data_dir: PathBuf,
    pub(super) state_dir: PathBuf,
    pub(super) settings_path: PathBuf,
    pub(super) league: String,
    pub(super) auto_detect_league: bool,
    pub(super) available_leagues: Vec<String>,
    pub(super) pob2_exe: Option<PathBuf>,
    pub(super) build_xml: Option<PathBuf>,

    pub(super) enabled: bool,
    pub(super) hud_pob2_upgrade_enabled: bool,
    pub(super) last_item_sim: Option<poe2_core::pob2_bridge::ItemSimOutcome>,
    pub(super) last_seen_win: bool,
    pub(super) last_tray_status: Option<(bool, bool)>,
    pub(super) last_draw_ms: Option<u64>,
    pub(super) diag_seq: u64,
    pub(super) last_price_refresh: Instant,
    pub(super) last_ange_refresh: Instant,
    pub(super) last_log_poll: Instant,
    pub(super) last_snap_sync: Instant,
    pub(super) rare_check_in_flight: Arc<AtomicBool>,

    pub(super) panels: PanelState,
    pub(super) caches: DataCaches,
    pub(super) copy: CopyState,

    pub(super) hud: HudSlot,
    pub(super) capturer: GdiCapturer,
    pub(super) win_tracker: WindowTracker,
    pub(super) keys: KeyEdgeTracker,
    /// Types `/hideout` into the given game window. Tests replace it so nothing is typed.
    pub(super) send_hideout: fn(isize) -> Result<()>,
    pub(super) ocr: WinRtOcr,
    pub(super) craft_req_tx: mpsc::Sender<CraftLabReq>,
    pub(super) craft_evt_rx: mpsc::Receiver<CraftLabEvt>,
    pub(super) build_req_tx: mpsc::Sender<BuildReq>,
    pub(super) build_evt_rx: mpsc::Receiver<BuildEvt>,
    pub(super) leagues_rx: mpsc::Receiver<Vec<String>>,
    pub(super) tasks: AsyncSyncTasks,
    pub(super) price_rx: mpsc::Receiver<PriceBook>,
}

impl<'a> HudWorker<'a> {
    /// Assemble the initial state. Starts nothing and opens no window.
    pub(super) fn new(
        engine: &'a mut OverlayEngine,
        web_snap: &'a Arc<Mutex<CompanionSnapshot>>,
        config: WorkerConfig,
        parts: WorkerParts,
    ) -> Self {
        let ocr = WinRtOcr::new(engine.settings.language.clone());
        Self {
            settings_path: config.state_dir.join("settings.json"),
            data_dir: config.data_dir,
            state_dir: config.state_dir,
            league: config.league,
            auto_detect_league: config.auto_detect_league,
            available_leagues: config.available_leagues,
            pob2_exe: config.pob2_exe,
            build_xml: config.build_xml,

            enabled: true,
            hud_pob2_upgrade_enabled: false,
            last_item_sim: None,
            last_seen_win: false,
            last_tray_status: None,
            last_draw_ms: None,
            diag_seq: 0,
            last_price_refresh: Instant::now(),
            last_ange_refresh: Instant::now(),
            last_log_poll: Instant::now() - Duration::from_secs(10),
            last_snap_sync: resync_now(),
            rare_check_in_flight: Arc::new(AtomicBool::new(false)),

            panels: PanelState::default(),
            caches: DataCaches::default(),
            copy: CopyState::new(),

            hud: parts.hud,
            capturer: GdiCapturer::new(),
            win_tracker: WindowTracker::new(),
            keys: parts.keys,
            send_hideout: parts.send_hideout,
            ocr,
            craft_req_tx: parts.craft_req_tx,
            craft_evt_rx: parts.craft_evt_rx,
            build_req_tx: parts.build_req_tx,
            build_evt_rx: parts.build_evt_rx,
            leagues_rx: parts.leagues_rx,
            tasks: parts.tasks,
            price_rx: parts.price_rx,

            engine,
            web_snap,
        }
    }

    /// Load cached prices, start the background jobs and workers, and assemble the state.
    pub(super) fn start(
        engine: &'a mut OverlayEngine,
        web_snap: &'a Arc<Mutex<CompanionSnapshot>>,
        config: WorkerConfig,
    ) -> Result<Self> {
        let (price_tx, price_rx) = mpsc::channel::<PriceBook>();
        let mut tasks = AsyncSyncTasks::new(
            config.state_dir.clone(),
            config.data_dir.clone(),
            Arc::clone(web_snap),
            price_tx,
        );

        // Pre-seed price_book immediately from on-disk cache (~10ms, zero network) so Frame 1
        // renders real prices immediately even when cached prices are stale and refreshing in background.
        let cached_book = tasks.ninja.load_cached_book(&config.league);
        if !cached_book.by_name.is_empty() {
            tracing::info!(
                league = %config.league,
                items = cached_book.by_name.len(),
                "loaded on-disk cached price book for instant startup"
            );
            engine.apply_price_book(cached_book);
        }

        // Resolve live poe.ninja league list asynchronously (never blocks startup!)
        let (leagues_tx, leagues_rx) = mpsc::channel::<Vec<String>>();
        {
            let ninja_bg = Arc::clone(&tasks.ninja);
            let _ = std::thread::Builder::new()
                .name("poe2-ninja-leagues".into())
                .spawn(move || match ninja_bg.list_leagues() {
                    Ok(leagues) => {
                        let _ = leagues_tx.send(leagues);
                    }
                    Err(e) => tracing::warn!(error = %e, "poe.ninja league list fetch failed"),
                });
        }

        tasks.try_spawn_price_fetch(false, config.league.clone());

        let div_icon_path: Option<PathBuf> = engine
            .catalog
            .items
            .iter()
            .find(|i| i.name_en == "Divine Orb")
            .map(|i| config.data_dir.join("catalog").join(&i.image));

        let (build_evt_tx, build_evt_rx) = mpsc::channel::<BuildEvt>();
        let init_pob2_exe_str = config
            .pob2_exe
            .as_ref()
            .map(|p| p.display().to_string())
            .or_else(|| engine.settings.pob2_exe.clone());
        let init_build_xml_str = config
            .build_xml
            .as_ref()
            .map(|p| p.display().to_string())
            .or_else(|| engine.settings.pob2_build_xml.clone());
        let build_req_tx = crate::build_worker::spawn_build_worker(
            config.state_dir.clone(),
            init_pob2_exe_str,
            init_build_xml_str,
            engine.settings.oauth_client_id.clone(),
            engine.settings.oauth_redirect_port,
            engine.settings.oauth_redirect_path.clone(),
            build_evt_tx,
        )?;

        let (craft_evt_tx, craft_evt_rx) = mpsc::channel::<CraftLabEvt>();
        let craft_req_tx = crate::craft_lab_worker::spawn_craft_lab_worker(
            config.state_dir.clone(),
            config.data_dir.clone(),
            config.league.clone(),
            engine.price_book.clone(),
            craft_evt_tx,
        )?;
        let _ = craft_req_tx.send(CraftLabReq::SetMinCraftNet(
            engine.settings.min_craft_net_div,
        ));

        let mut keys = KeyEdgeTracker::new(ScanKey::parse(&engine.settings.scan_key));
        keys.enable_global_hotkeys();

        let worker = Self::new(
            engine,
            web_snap,
            config,
            WorkerParts {
                tasks,
                price_rx,
                leagues_rx,
                build_req_tx,
                build_evt_rx,
                craft_req_tx,
                craft_evt_rx,
                keys,
                send_hideout: poe2_win::chat::win::send_hideout_command,
                hud: HudSlot::new(div_icon_path),
            },
        );

        // Automatic startup Ange sales sync when a session is stored in Windows Credential Manager
        // OR an isolated saved `login_profile` exists (respects the 5-minute disk cache TTL).
        if poe2_win::credential::read_poe_session().is_some()
            || poe2_win::poe_login::has_saved_login_profile()
        {
            worker.tasks.spawn_ange_refresh(
                worker.league.clone(),
                worker.engine.price_book.ex_per_div,
                worker.engine.price_book.chaos_per_div,
                false,
            );
        }

        tracing::info!(
            league = %worker.league,
            scan_key = worker.keys.scan_key().as_str(),
            "PoE2 Crafting Bench worker running (manual scan on hotkey, zero background screen captures)"
        );
        Ok(worker)
    }

    pub(super) fn hotkey_gate(&self, tick: &Tick) -> HotkeyGate {
        HotkeyGate {
            poe_attached: tick.poe_attached,
            poe_in_front: tick.poe_in_front,
            enabled: self.enabled,
            hud_visible: self.hud.visible,
            scene_active: self.engine.has_active_scene(),
            copy_pending: self.copy.is_pending(),
            ctrl_c_sim: self.engine.settings.enable_ctrl_c_sim,
            hideout_key: self.engine.settings.enable_hideout_key,
        }
    }

    /// Whether a click at screen `(x, y)` lands on a panel the HUD belongs to.
    pub(super) fn click_keeps_hud(&self, x: i32, y: i32) -> bool {
        self.engine.point_in_active_panels(x, y)
            || self
                .panels
                .reprice_panel_rect
                .is_some_and(|r| r.holds(x, y))
            || self
                .panels
                .craft_stash_panel_rect
                .is_some_and(|r| r.holds(x, y))
            || self
                .panels
                .unveil_exempt_rects
                .iter()
                .any(|r| r.holds(x, y))
    }

    /// Whether there is a scene, or a pending `Ctrl+C`, that a focus loss or zone change clears.
    pub(super) fn has_something_to_clear(&self) -> bool {
        self.hud.visible || self.engine.has_active_scene() || self.copy.is_pending()
    }

    /// Mirror overlay visibility into the companion snapshot.
    pub(super) fn publish_hud_visible(&self, visible: bool) {
        if let Ok(mut snap) = self.web_snap.lock() {
            snap.hud_visible = visible;
        }
    }

    /// The current scene with `card` as its item card.
    pub(super) fn card_scene(&self, win: &GameWindowInfo, card: HudUpgradeCard) -> HudScene {
        let theme = &self.engine.settings.theme;
        HudScene {
            upgrade_card: Some(card),
            ..base_scene(self.engine.last_scene.as_ref(), win.client_box, theme)
        }
    }
}
