//! `PoE2 Crafting Bench`: GGG-policy-compliant, manual-trigger PoE2 HUD overlay + native GPUI desktop app.
//! - Strictly 1 screen capture per manual key press (default `~`, configurable) — zero background polling
//! - Instant zero-capture HUD dismiss on `Esc`, movement (`WASD`/arrows/`Space`), click-to-move, Alt-Tab, or zone change
//! - Native Rust GPUI (`gpui 0.2.2`) Companion window + Windows System Tray (`tray-icon`)
//! - DirectComposition + Direct2D/DirectWrite click-through overlay (WDA_EXCLUDEFROMCAPTURE)
//! - Stash unit + stack prices & total net worth -> atomic `state.json` + `history.jsonl`
//! - `Client.txt` map timer + manual inventory bag diffing + Waystone/Tablet mods -> `runs.jsonl`
//! - Live `Ctrl+C` Craft Lab Expectimax/MDP HUD suggestions + unified 20-slot GBDT/kNN pricing + opt-in `pob2-core` upgrade deltas

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod build_worker;
mod craft_lab_worker;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod gpui_ange;
#[cfg(windows)]
mod gpui_app;
#[cfg(windows)]
mod gpui_build;
#[cfg(windows)]
mod gpui_charts;
#[cfg(windows)]
mod gpui_craft_lab;
#[cfg(windows)]
mod gpui_craft_stash;
#[cfg(windows)]
mod gpui_ledger;
#[cfg(windows)]
mod gpui_maps;
#[cfg(windows)]
mod gpui_market;
#[cfg(windows)]
mod gpui_merchant;
#[cfg(windows)]
mod gpui_playbook;
#[cfg(windows)]
mod gpui_primitives;
#[cfg(windows)]
mod gpui_sim;
#[cfg(windows)]
mod gpui_trades;
mod theme_presets;
mod web;

use anyhow::Result;
use clap::Parser;
use poe2_core::engine::{FrameOutcome, OverlayEngine};
use poe2_core::market::{NinjaClient, PriceBook, TradeClient};
use poe2_core::rare::{
    CraftPriceBook, CraftPriceRule, MarketCompBook, build_rare_trade_query, evaluate_pob2_upgrade,
    evaluate_rare_price_unified, parse_clipboard_item, parse_item_features,
};
use poe2_core::state::{Settings, league_state_dir, migrate_legacy_app_dir};
use poe2_craft_solver::{GbdtBank, Poe2Db, SolveReport};
use poe2_win::input::{
    HotkeyAction, ScanKey, clipboard_sequence_number, read_clipboard_text,
};
use poe2_win::ocr::WinRtOcr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use web::{CompanionSnapshot, WebCmd, spawn_companion_server};

#[derive(Parser, Debug)]
#[command(
    name = "poe2-crafting-bench",
    version,
    about = "PoE2 Crafting Bench — Passive Rust HUD overlay, Craft Solver, Simulator, Merchant Repricer & Stash Ledger"
)]
struct Args {
    /// Directory containing shipped `data/` assets.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Directory for `state.json`, `runs.jsonl`, `settings.json`, and price cache.
    #[arg(long)]
    state_dir: Option<PathBuf>,
    /// Override PoE2 league name.
    #[arg(long)]
    league: Option<String>,
    /// Path to `pob2.exe` for opt-in `Alt+C` rare upgrade DPS/EHP deltas.
    #[arg(long)]
    pob2_exe: Option<PathBuf>,
    /// Path to PoB2 build XML for upgrade deltas.
    #[arg(long)]
    build_xml: Option<PathBuf>,
    /// Port for the built-in local companion server (127.0.0.1).
    #[arg(long, default_value_t = 47821)]
    port: u16,
    /// Start hidden in the Windows System Tray (no initial desktop window).
    #[arg(long)]
    minimized: bool,
    /// Run without opening the native desktop window (HUD + local HTTP server only).
    #[arg(long)]
    headless: bool,
    /// Run offline self-test (verify assets + engine load) and exit.
    #[arg(long)]
    selftest: bool,
}

fn default_state_dir() -> PathBuf {
    poe2_merchant::paths::resolve_app_data_root()
}

fn legacy_poe2_hud_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("poe2-hud")
}

fn has_catalog_asset(dir: &Path) -> bool {
    dir.join("catalog").join("catalog.json").is_file()
}

fn resolve_data_dir(arg: Option<PathBuf>) -> PathBuf {
    if let Some(p) = arg {
        return p;
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    if let Some(ref dir) = exe_dir {
        let beside = dir.join("data");
        if has_catalog_asset(&beside) {
            return beside;
        }
    }
    let cwd_data = PathBuf::from("data");
    if has_catalog_asset(&cwd_data) {
        return cwd_data;
    }
    if let Some(ref dir) = exe_dir
        && let Some(repo_root) = dir.parent().and_then(Path::parent)
    {
        let repo_data = repo_root.join("data");
        if has_catalog_asset(&repo_data) {
            return repo_data;
        }
    }
    cwd_data
}

#[cfg(windows)]
fn attach_parent_console_if_present() -> bool {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS).is_ok() }
}

fn validate_data_dir(data_dir: &Path) -> Result<()> {
    let catalog_json = data_dir.join("catalog").join("catalog.json");
    if !catalog_json.is_file() {
        anyhow::bail!(
            "Missing shipped assets: expected '{}' to exist.\n\nEnsure the `data/` folder is placed beside poe2-crafting-bench.exe (or pass --data-dir).",
            catalog_json.display()
        );
    }
    Ok(())
}

fn rotate_log_file(state_dir: &Path) {
    let log_path = state_dir.join("poe2-crafting-bench.log");
    let prev_path = state_dir.join("poe2-crafting-bench.prev.log");
    if log_path.exists() {
        let _ = std::fs::remove_file(&prev_path);
        let _ = std::fs::rename(&log_path, &prev_path);
    }
}

fn init_logging(state_dir: &Path, has_console: bool) {
    if has_console {
        let _ = tracing_subscriber::fmt().try_init();
        return;
    }
    rotate_log_file(state_dir);
    let log_path = state_dir.join("poe2-crafting-bench.log");
    if let Ok(file) = std::fs::File::create(&log_path) {
        let _ = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(Mutex::new(file))
            .try_init();
    }
}

/// Fast local disk read of `state_dir/ninja/leagues.json` (zero network I/O on startup).
#[cfg(any(windows, test))]
fn read_cached_leagues(ninja_cache: &Path) -> Vec<String> {
    let cache_path = ninja_cache.join("leagues.json");
    let Ok(raw) = std::fs::read_to_string(&cache_path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    let arr_val = if let Some(body_str) = val.get("body").and_then(|b| b.as_str()) {
        serde_json::from_str::<serde_json::Value>(body_str).ok()
    } else {
        Some(val)
    };
    let Some(arr) = arr_val.and_then(|v| v.as_array().cloned()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in &arr {
        if let Some(name) = item.get("name").and_then(|n| n.as_str())
            && !name.is_empty()
            && !out.iter().any(|existing: &String| existing == name)
        {
            out.push(name.to_string());
        }
    }
    out
}

#[cfg(any(windows, test))]
fn pick_default_league(leagues: &[String]) -> Option<String> {
    for name in leagues {
        if !name.starts_with("HC ")
            && name != "Standard"
            && name != "Hardcore"
            && name != "Early Access"
        {
            return Some(name.clone());
        }
    }
    leagues.first().cloned()
}

/// Decide whether the active league should switch once the live `poe.ninja` league list arrives.
/// - When `auto_detect` is true, switches to the current challenge league.
/// - When `current` is an archived/retired league no longer present in `live_leagues` (e.g.
///   `Forbidden Rites` after PoE2 1.0 `Conquerors of Wraeclast` launched), automatically migrates
///   to the matching live SC or HC challenge league so prices and state don't stay stuck on a dead league.
#[cfg(any(windows, test))]
fn resolve_live_league(
    current: &str,
    live_leagues: &[String],
    auto_detect: bool,
) -> Option<String> {
    if live_leagues.is_empty() {
        return None;
    }
    if auto_detect {
        let live_default = pick_default_league(live_leagues)?;
        return (live_default != current).then_some(live_default);
    }
    if live_leagues.iter().any(|l| l == current) {
        return None;
    }
    if current.starts_with("HC ")
        && let Some(hc_challenge) = live_leagues
            .iter()
            .find(|name| name.starts_with("HC ") && name.as_str() != "HC Early Access")
    {
        return Some(hc_challenge.clone());
    }
    pick_default_league(live_leagues)
}

#[cfg(any(windows, test))]
struct AtomicFlagGuard {
    flag: Arc<AtomicBool>,
    value_on_drop: bool,
}

#[cfg(any(windows, test))]
impl Drop for AtomicFlagGuard {
    fn drop(&mut self) {
        self.flag.store(self.value_on_drop, Ordering::Release);
    }
}

fn main() -> Result<()> {
    let is_selftest = std::env::args_os().any(|a| a == "--selftest");
    #[cfg(windows)]
    let has_console = cfg!(debug_assertions) || is_selftest || attach_parent_console_if_present();
    #[cfg(not(windows))]
    let has_console = true;

    if let Err(e) = run_app(has_console) {
        tracing::error!(error = %e, "fatal startup error");
        if is_selftest {
            eprintln!("poe2-crafting-bench selftest failed: {e:#}");
            return Err(e);
        }
        #[cfg(windows)]
        if !has_console {
            desktop::show_error_dialog(
                "PoE2 Crafting Bench — Startup Error",
                &format!("PoE2 Crafting Bench failed to start:\n\n{e:#}"),
            );
        }
        return Err(e);
    }
    Ok(())
}

fn run_app(has_console: bool) -> Result<()> {
    let args = Args::parse();
    let data_dir = resolve_data_dir(args.data_dir);
    let using_default_state_dir = args.state_dir.is_none();
    let state_dir = args.state_dir.unwrap_or_else(default_state_dir);
    let migrated_from_legacy = if using_default_state_dir && !args.selftest {
        migrate_legacy_app_dir(&legacy_poe2_hud_dir(), &state_dir)
    } else {
        false
    };
    std::fs::create_dir_all(&state_dir)?;

    init_logging(&state_dir, has_console || args.selftest || args.headless);
    if migrated_from_legacy {
        tracing::info!(
            target = %state_dir.display(),
            "migrated settings, leagues, and price cache from legacy %LOCALAPPDATA%\\poe2-hud"
        );
    }

    validate_data_dir(&data_dir)?;

    let mut settings = Settings::load_with_backup(&state_dir.join("settings.json"));
    let user_had_explicit_league = settings.league.is_some() || args.league.is_some();
    if let Some(l) = args.league {
        settings.league = Some(l);
    }

    if args.selftest {
        let engine = OverlayEngine::load(&data_dir, &state_dir, settings, None)?;
        println!(
            "poe2-crafting-bench {} selftest OK: {} catalog items, {} stash tabs, {} runes, {} tablet kinds",
            env!("POE2_BUILD_VERSION"),
            engine.catalog.items.len(),
            engine.stash_reader.tab_kinds().len(),
            engine.rune_book.len(),
            engine.tablets.kinds.len()
        );
        return Ok(());
    }

    #[cfg(windows)]
    run_windows_app(
        data_dir,
        state_dir,
        settings,
        !user_had_explicit_league,
        args.pob2_exe,
        args.build_xml,
        args.port,
        args.minimized,
        args.headless,
    )?;

    #[cfg(not(windows))]
    {
        let _ = user_had_explicit_league;
        anyhow::bail!("PoE2 Crafting Bench live overlay requires Windows");
    }

    Ok(())
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn run_windows_app(
    data_dir: PathBuf,
    state_dir: PathBuf,
    mut settings: Settings,
    auto_detect_league: bool,
    pob2_exe: Option<PathBuf>,
    build_xml: Option<PathBuf>,
    port: u16,
    minimized: bool,
    headless: bool,
) -> Result<()> {
    use poe2_win::capture::win::find_poe2_window;
    use poe2_win::overlay::win::enable_per_monitor_dpi;

    // Single-instance guard in desktop mode: re-launching focuses the existing app window
    let _instance_guard = if !headless {
        match desktop::acquire_single_instance()? {
            Some(guard) => Some(guard),
            None => {
                tracing::info!(
                    "another PoE2 Crafting Bench instance is already running; focused existing window"
                );
                return Ok(());
            }
        }
    } else {
        None
    };

    enable_per_monitor_dpi();

    // Instant startup with zero network blocking: read cached leagues from disk if available,
    // then resolve live leagues asynchronously in the background worker.
    let ninja_cache = state_dir.join("ninja");
    let cached_leagues = read_cached_leagues(&ninja_cache);
    let league = settings
        .league
        .clone()
        .or_else(|| pick_default_league(&cached_leagues))
        .unwrap_or_else(|| "Standard".to_string());
    settings.league = Some(league.clone());

    let mut available_leagues = cached_leagues;
    if !available_leagues.iter().any(|l| l == &league) {
        available_leagues.push(league.clone());
    }

    let init_win = find_poe2_window();
    if let Some(ref w) = init_win {
        tracing::info!(
            pid = w.pid,
            width = w.client_box.width,
            height = w.client_box.height,
            in_front = w.in_front,
            client_txt = ?w.client_txt_path(),
            "detected PoE2 window"
        );
    } else {
        tracing::info!("PoE2 window not found yet; waiting...");
    }

    let client_txt = init_win.as_ref().and_then(|w| w.client_txt_path());
    let engine = OverlayEngine::load(&data_dir, &state_dir, settings, client_txt.as_deref())?;
    let start_minimized = minimized || engine.settings.start_minimized;

    // Build item_name -> PNG path map for the Companion UI icons
    let item_icons: Arc<std::collections::HashMap<String, PathBuf>> = Arc::new(
        engine
            .catalog
            .items
            .iter()
            .map(|i| (i.name_en.clone(), data_dir.join("catalog").join(&i.image)))
            .collect(),
    );

    let ange_connected_init = poe2_win::credential::read_poe_session().is_some();
    let web_snap = Arc::new(Mutex::new(CompanionSnapshot {
        league: league.clone(),
        prices_refreshing: true,
        available_leagues: available_leagues.clone(),
        hud_enabled: true,
        hud_pob2_upgrade_enabled: false,
        floor_div: engine.settings.floor_value,
        theme: engine.settings.theme.clone(),
        settings: engine.settings.clone(),
        state: engine.state.clone(),
        history: engine.stash_history.clone(),
        ange_connected: ange_connected_init,
        ..Default::default()
    }));

    let (web_tx, web_rx) = mpsc::channel::<WebCmd>();
    let bound_port = spawn_companion_server(
        port,
        state_dir.clone(),
        Arc::clone(&item_icons),
        Arc::clone(&web_snap),
        web_tx.clone(),
    )
    .or_else(|_| {
        // Fallback to any free loopback port if the default port is busy
        spawn_companion_server(
            0,
            state_dir.clone(),
            Arc::clone(&item_icons),
            Arc::clone(&web_snap),
            web_tx.clone(),
        )
    })?;

    let app_url = format!("http://127.0.0.1:{bound_port}/");
    tracing::info!(url = %app_url, "companion server ready");

    let (desktop_loop, tray_handle) = if !headless {
        let (dl, th) = desktop::DesktopLoop::new();
        (Some(dl), Some(th))
    } else {
        (None, None)
    };

    let shutdown_flag = Arc::new(AtomicBool::new(false));
    let worker_done = Arc::new(AtomicBool::new(false));

    // Spawn the passive DirectComposition HUD + capture/CV engine on a dedicated worker thread
    // so resizing/interacting with the desktop window never stalls the in-game overlay.
    let worker_state_dir = state_dir.clone();
    let worker_data_dir = data_dir.clone();
    let worker_snap = Arc::clone(&web_snap);
    let worker_shutdown = Arc::clone(&shutdown_flag);
    let worker_done_bg = Arc::clone(&worker_done);
    let worker_handle = std::thread::Builder::new()
        .name("poe2-crafting-bench-worker".into())
        .spawn(move || {
            if let Err(e) = run_hud_worker(
                engine,
                worker_data_dir,
                worker_state_dir,
                league,
                auto_detect_league,
                available_leagues,
                pob2_exe,
                build_xml,
                worker_snap,
                web_rx,
                tray_handle,
                worker_shutdown,
                worker_done_bg,
            ) {
                tracing::error!(error = %e, "hud worker exited with error");
            }
        })?;

    if let Some(dl) = desktop_loop {
        desktop::run_desktop_app(
            dl,
            &state_dir,
            start_minimized,
            Arc::clone(&web_snap),
            Arc::clone(&item_icons),
            web_tx,
            shutdown_flag,
            worker_done,
            worker_handle,
        )
    } else {
        let _ = worker_handle.join();
        Ok(())
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn run_hud_worker(
    mut engine: OverlayEngine,
    data_dir: PathBuf,
    state_dir: PathBuf,
    mut league: String,
    mut auto_detect_league: bool,
    mut available_leagues: Vec<String>,
    pob2_exe: Option<PathBuf>,
    build_xml: Option<PathBuf>,
    web_snap: Arc<Mutex<CompanionSnapshot>>,
    web_rx: mpsc::Receiver<WebCmd>,
    tray_handle: Option<desktop::TrayHandle>,
    shutdown_flag: Arc<AtomicBool>,
    worker_done: Arc<AtomicBool>,
) -> Result<()> {
    use poe2_win::capture::win::{GdiCapturer, WindowTracker};
    use poe2_win::input::win::KeyEdgeTracker;
    use poe2_win::overlay::win::{CompositionHud, pump_messages};

    let _done_guard = AtomicFlagGuard {
        flag: worker_done,
        value_on_drop: true,
    };

    let ninja = Arc::new(NinjaClient::new(state_dir.join("ninja")));
    let trade = Arc::new(TradeClient::with_state_dir(&state_dir));
    let price_fetch_in_flight = Arc::new(AtomicBool::new(false));
    let rare_check_in_flight = Arc::new(AtomicBool::new(false));

    // Pre-seed price_book immediately from on-disk cache (~10ms, zero network) so Frame 1
    // renders real prices immediately even when cached prices are stale and refreshing in background.
    let cached_book = ninja.load_cached_book(&league);
    if !cached_book.by_name.is_empty() {
        tracing::info!(
            league = %league,
            items = cached_book.by_name.len(),
            "loaded on-disk cached price book for instant startup"
        );
        engine.apply_price_book(cached_book);
    }

    // Resolve live poe.ninja league list asynchronously (never blocks startup!)
    let (leagues_tx, leagues_rx) = mpsc::channel::<Vec<String>>();
    {
        let ninja_bg = Arc::clone(&ninja);
        let _ = std::thread::Builder::new()
            .name("poe2-ninja-leagues".into())
            .spawn(move || match ninja_bg.list_leagues() {
                Ok(leagues) => {
                    let _ = leagues_tx.send(leagues);
                }
                Err(e) => tracing::warn!(error = %e, "poe.ninja league list fetch failed"),
            });
    }

    // Deduplicated background price fetcher sharing a single NinjaClient
    let (price_tx, price_rx) = mpsc::channel::<PriceBook>();
    let mut pending_price_fetch: Option<(bool, String)> = None;
    let try_spawn_price_fetch = |force: bool,
                                 target_league: String,
                                 pending: &mut Option<(bool, String)>| {
        if price_fetch_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            *pending = Some((force, target_league));
            return;
        }
        if let Ok(mut snap) = web_snap.lock() {
            snap.prices_refreshing = true;
        }
        let ninja_bg = Arc::clone(&ninja);
        let flag = Arc::clone(&price_fetch_in_flight);
        let tx = price_tx.clone();
        let snap_bg = Arc::clone(&web_snap);
        let spawn_res = std::thread::Builder::new()
            .name("poe2-ninja-prices".into())
            .spawn(move || {
                let _flag_guard = AtomicFlagGuard {
                    flag,
                    value_on_drop: false,
                };
                match ninja_bg.fetch_book(&target_league, force) {
                    Ok(book) => {
                        tracing::info!(
                            league = %book.league,
                            items = book.by_name.len(),
                            ex_per_div = book.ex_per_div,
                            chaos_per_div = book.chaos_per_div,
                            force,
                            "poe.ninja price book ready"
                        );
                        let _ = tx.send(book);
                    }
                    Err(e) => tracing::warn!(
                        error = %e,
                        league = %target_league,
                        force,
                        "poe.ninja fetch failed"
                    ),
                }
                if let Ok(mut snap) = snap_bg.lock() {
                    snap.prices_refreshing = false;
                }
            });
        if let Err(e) = spawn_res {
            tracing::warn!(error = %e, "failed to spawn poe.ninja price fetch thread");
            price_fetch_in_flight.store(false, Ordering::Release);
            if let Ok(mut snap) = web_snap.lock() {
                snap.prices_refreshing = false;
            }
        }
    };
    try_spawn_price_fetch(false, league.clone(), &mut pending_price_fetch);

    let div_icon_path: Option<PathBuf> = engine
        .catalog
        .items
        .iter()
        .find(|i| i.name_en == "Divine Orb")
        .map(|i| data_dir.join("catalog").join(&i.image));

    let (build_evt_tx, build_evt_rx) = mpsc::channel::<build_worker::BuildEvt>();
    let init_pob2_exe_str = pob2_exe
        .as_ref()
        .map(|p| p.display().to_string())
        .or_else(|| engine.settings.pob2_exe.clone());
    let init_build_xml_str = build_xml
        .as_ref()
        .map(|p| p.display().to_string())
        .or_else(|| engine.settings.pob2_build_xml.clone());
    let build_req_tx = build_worker::spawn_build_worker(
        state_dir.clone(),
        init_pob2_exe_str,
        init_build_xml_str,
        engine.settings.oauth_client_id.clone(),
        engine.settings.oauth_redirect_port,
        engine.settings.oauth_redirect_path.clone(),
        build_evt_tx,
    )?;

    let (craft_evt_tx, craft_evt_rx) = mpsc::channel::<craft_lab_worker::CraftLabEvt>();
    let craft_req_tx = craft_lab_worker::spawn_craft_lab_worker(
        state_dir.clone(),
        data_dir.clone(),
        league.clone(),
        engine.price_book.clone(),
        craft_evt_tx,
    )?;
    let _ = craft_req_tx.send(craft_lab_worker::CraftLabReq::SetMinCraftNet(
        engine.settings.min_craft_net_div,
    ));

    let ocr = WinRtOcr::new(engine.settings.language.clone());
    let mut keys = KeyEdgeTracker::new(ScanKey::parse(&engine.settings.scan_key));
    keys.enable_global_hotkeys(false);
    let mut win_tracker = WindowTracker::new();
    let mut capturer = GdiCapturer::new();
    let mut hud: Option<CompositionHud> = None;
    let mut hud_visible = false;
    let mut hud_retry_after: Option<Instant> = None;
    let mut enabled = true;
    let mut last_price_refresh = Instant::now();
    let mut last_ange_refresh = Instant::now();
    let mut last_log_poll = Instant::now() - Duration::from_secs(10);
    let mut last_seen_win = false;
    let mut last_tray_status: Option<(bool, bool)> = None;
    let mut last_draw_ms: Option<u64> = None;
    let mut diag_seq: u64 = 0;
    // Pending Ctrl+C capture: (pressed_at, clipboard_seq_before, cursor_x, cursor_y)
    let mut pending_ctrl_c: Option<(Instant, u32, i32, i32)> = None;
    // Monotonic Craft Lab solve request ID (prevents stale snapshot hijack & 500 Hz spin)
    let mut next_craft_req_id: u64 = 0;
    let mut active_craft_depth: u8 = 3;
    // Pending Craft HUD card draw: (req_id, raw_item_text, cursor_x, cursor_y, ctrl_c_started)
    let mut pending_craft_hud: Option<(u64, String, i32, i32, Instant)> = None;
    let mut hud_pob2_upgrade_enabled = false;
    let mut last_item_sim: Option<poe2_core::pob2_bridge::ItemSimOutcome> = None;
    let mut craft_price_cache: Option<(PathBuf, std::time::SystemTime, CraftPriceBook)> = None;
    let mut market_comps_cache: Option<(PathBuf, std::time::SystemTime, MarketCompBook)> = None;
    let mut gbdt_bank_cache: Option<(PathBuf, std::time::SystemTime, GbdtBank)> = None;
    let mut poe2db_cache: Option<(PathBuf, std::time::SystemTime, Poe2Db)> = None;
    let mut unveil_surface_cache: std::collections::HashMap<
        PathBuf,
        (std::time::SystemTime, poe2_merchant::live_surface::LiveSurfaceValuator),
    > = std::collections::HashMap::new();
    let mut reprice_tab_name: Option<String> = None;
    let mut reprice_empty_banner = false;
    let mut reprice_panel_rect: Option<poe2_core::models::PixelBox> = None;
    let mut craft_stash_tab_idx: Option<usize> = None;
    let mut craft_stash_panel_rect: Option<poe2_core::models::PixelBox> = None;
    let craft_stash_scan_in_flight = Arc::new(AtomicBool::new(false));
    let merchant_refresh_in_flight = Arc::new(AtomicBool::new(false));
    let ange_login_in_flight = Arc::new(AtomicBool::new(false));
    let ange_refresh_in_flight = Arc::new(AtomicBool::new(false));
    let ange_manually_signed_out = Arc::new(AtomicBool::new(false));
    let ange_last_auto_refresh: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
    let trades_scan_in_flight = Arc::new(AtomicBool::new(false));
    let surface_warm_in_flight = Arc::new(AtomicBool::new(false));
    // Single-flight gate serializing ALL Trade2 syncs (Reprice, Live Tabs, Craft Stash, Surface Warm)
    // so concurrent clicks or background warms can NEVER race against GGG's IP search/fetch buckets.
    let trade2_sync_in_flight = Arc::new(AtomicBool::new(false));
    let settings_path = state_dir.join("settings.json");

    let spawn_ange_refresh = |target_league: String,
                              ex_per_div: f64,
                              chaos_per_div: f64,
                              force: bool| {
        let initial_sid = poe2_win::credential::read_poe_session();
        let manual_out = ange_manually_signed_out.load(Ordering::Acquire);
        let has_saved_profile = !manual_out && poe2_win::poe_login::has_saved_login_profile();
        let can_auto_refresh_now = has_saved_profile
            && (force
                || ange_last_auto_refresh
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(600)));

        if initial_sid.is_none() && !can_auto_refresh_now {
            if let Ok(mut snap) = web_snap.lock() {
                snap.ange_connected = false;
                snap.ange_refreshing = false;
                snap.ange_status = Some("Not signed in — click Sign in to PoE".into());
                snap.ange_seq = snap.ange_seq.wrapping_add(1);
            }
            return;
        }
        if ange_refresh_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        if let Ok(mut snap) = web_snap.lock() {
            snap.ange_connected = initial_sid.is_some();
            snap.ange_refreshing = true;
            if initial_sid.is_none() {
                snap.ange_status = Some("Auto-refreshing PoE session...".into());
            } else if force {
                snap.ange_status = Some("Refreshing Ange sales...".into());
            }
        }
        let flag_bg = Arc::clone(&ange_refresh_in_flight);
        let snap_bg = Arc::clone(&web_snap);
        let last_auto_bg = Arc::clone(&ange_last_auto_refresh);
        let cache_path = poe2_merchant::ange_sales_path_under(&state_dir, &target_league);
        let spawn_res = std::thread::Builder::new()
            .name("poe2-ange-sales".into())
            .spawn(move || {
                let _guard = AtomicFlagGuard {
                    flag: flag_bg,
                    value_on_drop: false,
                };
                let try_profile_refresh = |lg: &str| -> Result<String, anyhow::Error> {
                    if let Ok(mut ts) = last_auto_bg.lock() {
                        *ts = Some(Instant::now());
                    }
                    let verify_lg = lg.to_string();
                    poe2_win::poe_login::try_auto_refresh_poe_session(
                        poe2_win::poe_login::AUTO_REFRESH_LOGIN_TIMEOUT,
                        move |s| poe2_merchant::verify_ange_session(&verify_lg, s),
                    )
                };

                let sid_opt = match initial_sid {
                    Some(s) => Some(s),
                    None => match try_profile_refresh(&target_league) {
                        Ok(new_sid) => {
                            tracing::info!("Auto-refreshed PoE session from saved login_profile");
                            Some(new_sid)
                        }
                        Err(e) => {
                            tracing::warn!(error = %format!("{e:#}"), "Auto-refresh PoE session failed");
                            None
                        }
                    },
                };

                let Some(sid) = sid_opt else {
                    if let Ok(mut snap) = snap_bg.lock() {
                        snap.ange_connected = false;
                        snap.ange_refreshing = false;
                        snap.ange_status = Some("Not signed in — click Sign in to PoE".into());
                        snap.ange_seq = snap.ange_seq.wrapping_add(1);
                    }
                    return;
                };

                let mut res = poe2_merchant::fetch_ange_sales_with_options(
                    &target_league,
                    &sid,
                    ex_per_div,
                    chaos_per_div,
                    &cache_path,
                    force,
                );
                if matches!(res, Err(poe2_merchant::AngeError::AuthExpired(_)))
                    && can_auto_refresh_now
                    && let Ok(new_sid) = try_profile_refresh(&target_league)
                {
                    tracing::info!("Auto-recovered expired PoE session from saved login_profile");
                    res = poe2_merchant::fetch_ange_sales_with_options(
                        &target_league,
                        &new_sid,
                        ex_per_div,
                        chaos_per_div,
                        &cache_path,
                        force,
                    );
                }

                if let Ok(mut snap) = snap_bg.lock() {
                    snap.ange_refreshing = false;
                    snap.ange_seq = snap.ange_seq.wrapping_add(1);
                    match res {
                        Ok(sales_snap) => {
                            let summary = sales_snap.summarize(chrono::Utc::now());
                            snap.ange_connected = true;
                            snap.ange_status = Some(format!(
                                "Loaded {} sales ({:.1}d total)",
                                summary.total_count, summary.total_div
                            ));
                            tracing::info!(
                                count = summary.total_count,
                                total_div = summary.total_div,
                                "Ange sales refresh completed"
                            );
                        }
                        Err(poe2_merchant::AngeError::AuthExpired(code)) => {
                            snap.ange_connected = false;
                            snap.ange_status = Some(format!(
                                "Session expired (HTTP {code}) — click Sign in to PoE"
                            ));
                            tracing::warn!(code, "Ange session expired");
                        }
                        Err(e) => {
                            snap.ange_status = Some(format!("Ange refresh failed: {e:#}"));
                            tracing::warn!(error = %format!("{e:#}"), "Ange sales refresh failed");
                        }
                    }
                }
            });
        if let Err(e) = spawn_res {
            tracing::warn!(error = %format!("{e:#}"), "failed to spawn Ange sales refresh thread");
            ange_refresh_in_flight.store(false, Ordering::Release);
            if let Ok(mut snap) = web_snap.lock() {
                snap.ange_refreshing = false;
                snap.ange_status = Some(format!("Ange thread error: {e:#}"));
            }
        }
    };

    // Automatic startup Ange sales sync when a session is stored in Windows Credential Manager
    // OR an isolated saved `login_profile` exists (respects the 5-minute disk cache TTL).
    if poe2_win::credential::read_poe_session().is_some()
        || poe2_win::poe_login::has_saved_login_profile()
    {
        spawn_ange_refresh(
            league.clone(),
            engine.price_book.ex_per_div,
            engine.price_book.chaos_per_div,
            false,
        );
    }

    tracing::info!(
        %league,
        scan_key = keys.scan_key().as_str(),
        "PoE2 Crafting Bench worker running (manual scan on hotkey, zero background screen captures)"
    );

    let mut last_snap_sync = Instant::now() - Duration::from_secs(5);

    loop {
        if shutdown_flag.load(Ordering::Acquire) {
            tracing::info!("shutting down PoE2 Crafting Bench worker via shutdown flag");
            let _ = build_req_tx.send(build_worker::BuildReq::Shutdown);
            let _ = craft_req_tx.send(craft_lab_worker::CraftLabReq::Shutdown);
            if let Some(h) = &mut hud {
                h.clear();
            }
            drop(hud);
            return Ok(());
        }

        pump_messages();

        // Receive asynchronously discovered poe.ninja league list
        if let Ok(leagues) = leagues_rx.try_recv() {
            available_leagues = leagues;
            if let Some(next_league) =
                resolve_live_league(&league, &available_leagues, auto_detect_league)
            {
                let archived = !available_leagues.iter().any(|l| l == &league);
                tracing::info!(
                    from = %league,
                    to = %next_league,
                    archived,
                    "switched active PoE2 league to live poe.ninja league"
                );
                league = next_league;
                engine.switch_league(league.clone());
                let cached = ninja.load_cached_book(&league);
                if !cached.by_name.is_empty() {
                    engine.apply_price_book(cached);
                }
                let _ = craft_req_tx.send(craft_lab_worker::CraftLabReq::SetLeague(league.clone()));
                let _ = craft_req_tx.send(craft_lab_worker::CraftLabReq::SetPriceBook(Box::new(
                    engine.price_book.clone(),
                )));
                let _ = engine.settings.save_atomic(&settings_path);
                try_spawn_price_fetch(false, league.clone(), &mut pending_price_fetch);
                last_price_refresh = Instant::now();
            }
            if !available_leagues.iter().any(|l| l == &league) {
                available_leagues.push(league.clone());
            }
            last_snap_sync = Instant::now() - Duration::from_secs(5);
        }

        // Apply fresh price book with automatic repricing of saved stash + inventory
        while let Ok(book) = price_rx.try_recv() {
            if engine.apply_price_book(book) {
                let _ = craft_req_tx.send(craft_lab_worker::CraftLabReq::SetPriceBook(Box::new(
                    engine.price_book.clone(),
                )));
                tracing::info!(
                    league = %engine.price_book.league,
                    items = engine.price_book.by_name.len(),
                    stash_total_div = engine.state.stash_total_div,
                    "applied price book and repriced saved stash"
                );
                last_snap_sync = Instant::now() - Duration::from_secs(5);
            }
        }

        // Launch queued price fetch (e.g. after league switch) once previous fetch completes
        if !price_fetch_in_flight.load(Ordering::Acquire)
            && let Some((force, target_lg)) = pending_price_fetch.take()
            && target_lg == league
        {
            try_spawn_price_fetch(force, target_lg, &mut pending_price_fetch);
        }

        // Handle commands from Companion UI / System Tray
        let mut trigger_scan = false;
        let mut trigger_unveil = false;
        let mut trigger_diag = false;
        while let Ok(cmd) = web_rx.try_recv() {
            match cmd {
                WebCmd::TakeScreenshot => trigger_diag = true,
                WebCmd::ToggleHud => {
                    enabled = !enabled;
                    tracing::info!(enabled, "overlay toggled");
                    if !enabled {
                        if let Some(h) = &mut hud {
                            h.clear();
                        }
                        hud_visible = false;
                        engine.clear_active_stash();
                    }
                }
                WebCmd::RefreshPrices => {
                    try_spawn_price_fetch(true, league.clone(), &mut pending_price_fetch);
                    last_price_refresh = Instant::now();
                }
                WebCmd::OpenDiagFolder => {
                    let diag_dir = state_dir.join("diag");
                    let _ = std::fs::create_dir_all(&diag_dir);
                    let _ = std::process::Command::new("explorer.exe")
                        .arg(&diag_dir)
                        .spawn();
                }
                WebCmd::OpenDataFolder => {
                    let _ = std::process::Command::new("explorer.exe")
                        .arg(&state_dir)
                        .spawn();
                }
                WebCmd::UpdateTheme(payload) => {
                    engine.settings.theme = payload.theme;
                    engine.settings.floor_value = payload.floor_div.max(0.0);
                    engine.settings.floor_unit = "div".into();
                    let _ = engine.settings.save_atomic(&settings_path);
                    if let Some(h) = &mut hud {
                        h.clear();
                    }
                    hud_visible = false;
                    engine.clear_active_stash();
                    tracing::info!(
                        tiers = engine.settings.theme.effective_tiers().len(),
                        mid = engine.settings.theme.mid_threshold_div,
                        high = engine.settings.theme.high_threshold_div,
                        floor = engine.settings.floor_value,
                        "updated live HUD theme & thresholds"
                    );
                }
                WebCmd::UpdateSettings(payload) => {
                    auto_detect_league = false;
                    let parsed_scan_key = ScanKey::parse(&payload.scan_key);
                    engine.settings.scan_key = parsed_scan_key.as_str().to_string();
                    keys.set_scan_key(parsed_scan_key);
                    engine.settings.language = payload.language;
                    engine.settings.auto_stash = payload.auto_stash;
                    engine.settings.auto_map_runs = payload.auto_map_runs;
                    engine.settings.enable_rare_check = payload.enable_rare_check;
                    engine.settings.enable_ctrl_c_sim = payload.enable_ctrl_c_sim;
                    engine.settings.tooltip_cutout = payload.tooltip_cutout;
                    engine.settings.trade_in_person = payload.trade_in_person;
                    engine.settings.start_minimized = payload.start_minimized;
                    engine.settings.glance_interval_seconds =
                        (payload.glance_interval_ms as f64 / 1000.0).clamp(0.04, 0.5);
                    engine.settings.auto_interval_seconds =
                        (payload.auto_interval_ms as f64 / 1000.0).clamp(0.1, 2.0);
                    engine.settings.price_refresh_minutes =
                        payload.price_refresh_minutes.clamp(1, 60);
                    engine.settings.pob2_exe = payload.pob2_exe;
                    engine.settings.pob2_build_xml = payload.pob2_build_xml;
                    engine.settings.oauth_client_id = payload.oauth_client_id;
                    engine.settings.oauth_redirect_port = payload.oauth_redirect_port;
                    engine.settings.bag_skip_left_cols = payload.bag_skip_left_cols.min(6);
                    engine.settings.oauth_redirect_path = payload.oauth_redirect_path;
                    if let Some(hide) = payload.hide_muted_stash {
                        engine.settings.hide_muted_stash = hide;
                    }
                    if let Some(min_gain) = payload.craft_stash_min_gain_div
                        && min_gain.is_finite()
                        && min_gain >= 0.0
                    {
                        engine.settings.craft_stash_min_gain_div = min_gain;
                    }
                    if let Some(min_net) = payload.min_craft_net_div
                        && min_net.is_finite()
                        && min_net >= 0.0
                    {
                        let changed = (engine.settings.min_craft_net_div - min_net).abs() > 1e-9;
                        engine.settings.min_craft_net_div = min_net;
                        if changed {
                            let _ = craft_req_tx
                                .send(craft_lab_worker::CraftLabReq::SetMinCraftNet(min_net));
                        }
                    }
                    ocr.set_language(&engine.settings.language);
                    let _ = build_req_tx.send(build_worker::BuildReq::Configure {
                        pob2_exe: pob2_exe
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .or_else(|| engine.settings.pob2_exe.clone()),
                        build_xml: build_xml
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .or_else(|| engine.settings.pob2_build_xml.clone()),
                        oauth_client_id: engine.settings.oauth_client_id.clone(),
                        oauth_redirect_port: engine.settings.oauth_redirect_port,
                        oauth_redirect_path: engine.settings.oauth_redirect_path.clone(),
                    });

                    if payload.league != league {
                        tracing::info!(
                            from = %league,
                            to = %payload.league,
                            "switching active PoE2 league"
                        );
                        league = payload.league;
                        engine.switch_league(league.clone());
                        let cached = ninja.load_cached_book(&league);
                        if !cached.by_name.is_empty() {
                            engine.apply_price_book(cached);
                        }
                        let _ = craft_req_tx
                            .send(craft_lab_worker::CraftLabReq::SetLeague(league.clone()));
                        let _ = craft_req_tx.send(craft_lab_worker::CraftLabReq::SetPriceBook(
                            Box::new(engine.price_book.clone()),
                        ));
                        if !available_leagues.iter().any(|l| l == &league) {
                            available_leagues.push(league.clone());
                        }
                        let _ = engine.settings.save_atomic(&settings_path);
                        try_spawn_price_fetch(false, league.clone(), &mut pending_price_fetch);
                        last_price_refresh = Instant::now();
                    } else {
                        engine.settings.league = Some(league.clone());
                        let _ = engine.settings.save_atomic(&settings_path);
                        engine.clear_active_stash();
                    }
                    tracing::info!(
                        %league,
                        scan_key = %engine.settings.scan_key,
                        lang = %engine.settings.language,
                        auto_stash = engine.settings.auto_stash,
                        auto_map_runs = engine.settings.auto_map_runs,
                        rare_check = engine.settings.enable_rare_check,
                        refresh_min = engine.settings.price_refresh_minutes,
                        "updated live settings"
                    );
                }
                WebCmd::LoadBuildFile(path) => {
                    engine.settings.pob2_build_xml = Some(path.display().to_string());
                    let _ = engine.settings.save_atomic(&settings_path);
                    let _ = build_req_tx.send(build_worker::BuildReq::LoadFile(path));
                }
                WebCmd::LoadBuildCode { code, name } => {
                    let _ = build_req_tx.send(build_worker::BuildReq::LoadCode { code, name });
                }
                WebCmd::RefreshLocalBuilds => {
                    let _ = build_req_tx.send(build_worker::BuildReq::RefreshLocalBuilds);
                }
                WebCmd::EquipLastSimItem => {
                    if let Some(ref sim) = last_item_sim {
                        let _ = build_req_tx.send(build_worker::BuildReq::EquipItem {
                            slot: sim.card.slot.clone(),
                            item_text: sim.raw_item_text.clone(),
                            cursor: None,
                        });
                    }
                }
                WebCmd::OpenWeightedTrade { slot, max_price } => {
                    let _ = build_req_tx.send(build_worker::BuildReq::WeightedTrade {
                        slot,
                        league: league.clone(),
                        max_price,
                    });
                }
                WebCmd::OAuthConnect => {
                    let _ = build_req_tx.send(build_worker::BuildReq::OAuthConnect);
                }
                WebCmd::OAuthDisconnect => {
                    let _ = build_req_tx.send(build_worker::BuildReq::OAuthDisconnect);
                }
                WebCmd::OAuthRefreshCharacters => {
                    let _ = build_req_tx.send(build_worker::BuildReq::OAuthRefreshCharacters);
                }
                WebCmd::OAuthImportCharacter(name) => {
                    let _ = build_req_tx.send(build_worker::BuildReq::OAuthImportCharacter(name));
                }
                WebCmd::SolveCraftClipboard { depth } => {
                    active_craft_depth = depth.clamp(2, 3);
                    next_craft_req_id = next_craft_req_id.wrapping_add(1).max(1);
                    let text = read_clipboard_text().unwrap_or_default();
                    let _ = craft_req_tx.send(craft_lab_worker::CraftLabReq::SolveText {
                        req_id: next_craft_req_id,
                        item_text: text,
                        depth: active_craft_depth,
                        include_mdp: true,
                        auto_triggered: false,
                    });
                }
                WebCmd::SolveCraftText { text, depth } => {
                    active_craft_depth = depth.clamp(2, 3);
                    next_craft_req_id = next_craft_req_id.wrapping_add(1).max(1);
                    let _ = craft_req_tx.send(craft_lab_worker::CraftLabReq::SolveText {
                        req_id: next_craft_req_id,
                        item_text: text,
                        depth: active_craft_depth,
                        include_mdp: true,
                        auto_triggered: false,
                    });
                }
                WebCmd::FetchCraftLiveComps { no_cache } => {
                    let _ = craft_req_tx.send(craft_lab_worker::CraftLabReq::FetchLiveComps {
                        no_cache,
                    });
                }
                WebCmd::WarmCraftSurface { slot_key } => {
                    if !poe2_merchant::live_surface::is_live_surface_supported(&slot_key) {
                        tracing::info!(slot = %slot_key, "live surface not configured for slot");
                        continue;
                    }
                    let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
                        &state_dir, &league,
                    ));
                    let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path);
                    if rem_cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
                        tracing::info!(
                            slot = %slot_key,
                            cooldown_secs = rem_cd,
                            "skipping live Trade2 surface warm while cooldown is active"
                        );
                        continue;
                    }
                    if trade2_sync_in_flight
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_err()
                    {
                        tracing::info!(
                            slot = %slot_key,
                            "skipping live Trade2 surface warm while another Trade2 sync is in flight"
                        );
                        continue;
                    }
                    if surface_warm_in_flight
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        if let Ok(mut s) = web_snap.lock() {
                            s.surface_warming_slot = Some(slot_key.clone());
                        }
                        let flag_bg = Arc::clone(&surface_warm_in_flight);
                        let trade2_gate_bg = Arc::clone(&trade2_sync_in_flight);
                        let snap_bg = Arc::clone(&web_snap);
                        let craft_tx_bg = craft_req_tx.clone();
                        let state_dir_bg = state_dir.clone();
                        let league_bg = league.clone();
                        let cpd = if engine.price_book.chaos_per_div > 0.0 {
                            engine.price_book.chaos_per_div
                        } else {
                            22.5
                        };
                        let epd = if engine.price_book.ex_per_div > 0.0 {
                            engine.price_book.ex_per_div
                        } else {
                            280.0
                        };
                        let spawn_res = std::thread::Builder::new()
                            .name("poe2-warm-surface".into())
                            .spawn(move || {
                                struct WarmSlotGuard {
                                    flag: Arc<AtomicBool>,
                                    trade2_gate: Arc<AtomicBool>,
                                    snap: Arc<Mutex<CompanionSnapshot>>,
                                }
                                impl Drop for WarmSlotGuard {
                                    fn drop(&mut self) {
                                        if let Ok(mut s) = self.snap.lock() {
                                            s.surface_warming_slot = None;
                                        }
                                        self.flag.store(false, Ordering::Release);
                                        self.trade2_gate.store(false, Ordering::Release);
                                    }
                                }
                                let _guard = WarmSlotGuard {
                                    flag: flag_bg,
                                    trade2_gate: trade2_gate_bg,
                                    snap: Arc::clone(&snap_bg),
                                };
                                let league_dir = league_state_dir(&state_dir_bg, &league_bg);
                                match poe2_merchant::live_surface::warm_slot_surface(
                                    &slot_key,
                                    &league_bg,
                                    &league_dir,
                                    cpd,
                                    epd,
                                    true,
                                ) {
                                    Ok(surf) => {
                                        tracing::info!(
                                            slot = %surf.slot_key,
                                            listings = surf.listings.len(),
                                            "warmed live Trade2 slot surface"
                                        );
                                        let _ = craft_tx_bg.send(
                                            craft_lab_worker::CraftLabReq::ReloadSurface(
                                                surf.slot_key.clone(),
                                            ),
                                        );
                                        let resolve_target = snap_bg.lock().ok().and_then(|s| {
                                            let cl = s.craft_lab.as_ref()?;
                                            let rep = cl.report.as_ref()?;
                                            let raw = cl.last_raw_text.as_ref()?;
                                            if rep.slot_key.eq_ignore_ascii_case(&surf.slot_key) {
                                                Some((raw.clone(), rep.depth.clamp(2, 3)))
                                            } else {
                                                None
                                            }
                                        });
                                        if let Some((raw, depth)) = resolve_target {
                                            let _ = craft_tx_bg.send(
                                                craft_lab_worker::CraftLabReq::SolveText {
                                                    req_id: 0,
                                                    item_text: raw,
                                                    depth,
                                                    include_mdp: true,
                                                    auto_triggered: false,
                                                },
                                            );
                                        }
                                    }
                                    Err(e) => {
                                        tracing::warn!(
                                            error = %e,
                                            slot = %slot_key,
                                            "failed to warm live Trade2 slot surface"
                                        );
                                    }
                                }
                            });
                        if let Err(e) = spawn_res {
                            tracing::warn!(error = %e, "failed to spawn surface warm thread");
                            if let Ok(mut s) = web_snap.lock() {
                                s.surface_warming_slot = None;
                            }
                            surface_warm_in_flight.store(false, Ordering::Release);
                            trade2_sync_in_flight.store(false, Ordering::Release);
                        }
                    } else {
                        trade2_sync_in_flight.store(false, Ordering::Release);
                    }
                }
                WebCmd::MarkRepriceDone { id } => {
                    if let Err(e) = toggle_reprice_done_atomic(&state_dir, &league, &id) {
                        tracing::warn!(error = %e, id = %id, "failed to save reprice_sheet.json done_ids");
                    }
                }
                WebCmd::RefreshMerchantSheet { force } => {
                    let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
                        &state_dir, &league,
                    ));
                    let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path);
                    if rem_cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
                        if let Ok(mut snap) = web_snap.lock() {
                            snap.trade2_cooldown_secs = rem_cd;
                            snap.merchant_status = Some(format!(
                                "Trade2 cooling down ({}) — showing cached sheet",
                                poe2_merchant::format_cooldown_duration(rem_cd)
                            ));
                        }
                        continue;
                    }
                    if trade2_sync_in_flight
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_err()
                    {
                        if !merchant_refresh_in_flight.load(Ordering::Acquire)
                            && let Ok(mut snap) = web_snap.lock()
                        {
                            snap.merchant_status =
                                Some("Waiting — another Trade2 sync is in progress".into());
                        }
                        continue;
                    }
                    if merchant_refresh_in_flight
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        if let Ok(mut snap) = web_snap.lock() {
                            snap.merchant_refreshing = true;
                            snap.merchant_status = Some(if force {
                                "Force rescanning...".into()
                            } else {
                                "Refreshing...".into()
                            });
                        }
                        let trade_bg = Arc::clone(&trade);
                        let snap_bg = Arc::clone(&web_snap);
                        let flag_bg = Arc::clone(&merchant_refresh_in_flight);
                        let trade2_gate_bg = Arc::clone(&trade2_sync_in_flight);
                        let rl_path_bg = rl_path.clone();
                        let opts = poe2_core::reprice::MerchantScanOptions {
                            league: league.clone(),
                            state_dir: state_dir.clone(),
                            data_dir: data_dir.clone(),
                            account_override: None,
                            from_cache_only: false,
                            force_rescan: force,
                            min_craft_net_div: engine.settings.min_craft_net_div,
                        };
                        let spawn_res = std::thread::Builder::new()
                            .name("poe2-merchant-refresh".into())
                            .spawn(move || {
                                let _gate_guard = AtomicFlagGuard {
                                    flag: trade2_gate_bg,
                                    value_on_drop: false,
                                };
                                let _guard = AtomicFlagGuard {
                                    flag: flag_bg,
                                    value_on_drop: false,
                                };
                                let result = poe2_core::reprice::run_merchant_reprice_scan(
                                    &opts,
                                    Some(&trade_bg),
                                );
                                if let Ok(mut snap) = snap_bg.lock() {
                                    snap.merchant_refreshing = false;
                                    snap.merchant_seq = snap.merchant_seq.wrapping_add(1);
                                    snap.trade2_cooldown_secs =
                                        poe2_merchant::remaining_cooldown_secs(&rl_path_bg);
                                    match result {
                                        Ok(sheet) => {
                                            let cut = sheet
                                                .items
                                                .iter()
                                                .filter(|i| i.is_cut())
                                                .count();
                                            let raise = sheet
                                                .items
                                                .iter()
                                                .filter(|i| i.is_raise())
                                                .count();
                                            let craft = sheet
                                                .items
                                                .iter()
                                                .filter(|i| i.is_craft())
                                                .count();
                                            let msg = format!(
                                                "Refreshed {} items ({cut} CUT · {raise} RAISE · {craft} CRAFT)",
                                                sheet.items.len()
                                            );
                                            tracing::info!(
                                                items = sheet.items.len(),
                                                cut,
                                                raise,
                                                craft,
                                                "Merchant Reprice scan completed"
                                            );
                                            snap.merchant_status = Some(msg);
                                        }
                                        Err(e) => {
                                            tracing::warn!(
                                                error = %format!("{e:#}"),
                                                "Merchant Reprice scan failed"
                                            );
                                            snap.merchant_status = Some(
                                                format_trade2_sync_status_error(
                                                    "Refresh failed",
                                                    &e,
                                                    &rl_path_bg,
                                                ),
                                            );
                                        }
                                    }
                                }
                            });
                        if let Err(e) = spawn_res {
                            tracing::warn!(error = %format!("{e:#}"), "failed to spawn merchant refresh thread");
                            merchant_refresh_in_flight.store(false, Ordering::Release);
                            trade2_sync_in_flight.store(false, Ordering::Release);
                            if let Ok(mut snap) = web_snap.lock() {
                                snap.merchant_refreshing = false;
                                snap.merchant_status =
                                    Some(format!("Refresh thread error: {e:#}"));
                            }
                        }
                    } else {
                        trade2_sync_in_flight.store(false, Ordering::Release);
                    }
                }
                WebCmd::RefreshLiveMerchantTabs => {
                    let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
                        &state_dir, &league,
                    ));
                    let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path);
                    if rem_cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
                        if let Ok(mut snap) = web_snap.lock() {
                            snap.trade2_cooldown_secs = rem_cd;
                            snap.merchant_status = Some(format!(
                                "Trade2 cooling down ({}) — showing cached sheet",
                                poe2_merchant::format_cooldown_duration(rem_cd)
                            ));
                        }
                        continue;
                    }
                    if trade2_sync_in_flight
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_err()
                    {
                        if !merchant_refresh_in_flight.load(Ordering::Acquire)
                            && let Ok(mut snap) = web_snap.lock()
                        {
                            snap.merchant_status =
                                Some("Waiting — another Trade2 sync is in progress".into());
                        }
                        continue;
                    }
                    if merchant_refresh_in_flight
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        let acct_hint = if let Ok(mut snap) = web_snap.lock() {
                            snap.merchant_refreshing = true;
                            snap.merchant_status = Some("Syncing live Trade2 tabs...".into());
                            snap.oauth_username.clone()
                        } else {
                            None
                        };
                        let snap_bg = Arc::clone(&web_snap);
                        let flag_bg = Arc::clone(&merchant_refresh_in_flight);
                        let trade2_gate_bg = Arc::clone(&trade2_sync_in_flight);
                        let rl_path_bg = rl_path.clone();
                        let sdir_bg = state_dir.clone();
                        let lg_bg = league.clone();
                        let spawn_res = std::thread::Builder::new()
                            .name("poe2-merchant-tabs-refresh".into())
                            .spawn(move || {
                                let _gate_guard = AtomicFlagGuard {
                                    flag: trade2_gate_bg,
                                    value_on_drop: false,
                                };
                                let _guard = AtomicFlagGuard {
                                    flag: flag_bg,
                                    value_on_drop: false,
                                };
                                // Prefer craft_stash_config.json / reprice_sheet.json first; only
                                // pass OAuth username if neither is configured yet.
                                let override_acct = if poe2_merchant::resolve_merchant_account(
                                    &sdir_bg, &lg_bg, None,
                                )
                                .is_some()
                                {
                                    None
                                } else {
                                    acct_hint
                                };
                                let result = poe2_merchant::refresh_merchant_tabs_from_trade2(
                                    &sdir_bg,
                                    &lg_bg,
                                    override_acct.as_deref(),
                                );
                                if let Ok(mut snap) = snap_bg.lock() {
                                    snap.merchant_refreshing = false;
                                    snap.merchant_seq = snap.merchant_seq.wrapping_add(1);
                                    snap.trade2_cooldown_secs =
                                        poe2_merchant::remaining_cooldown_secs(&rl_path_bg);
                                    match result {
                                        Ok(res) => {
                                            let msg = format!(
                                                "Live tabs synced: {} items across {} tabs",
                                                res.fetched,
                                                res.tab_names.len()
                                            );
                                            tracing::info!(
                                                fetched = res.fetched,
                                                tabs = res.tab_names.len(),
                                                "Live Trade2 merchant tabs refreshed"
                                            );
                                            snap.merchant_status = Some(msg);
                                        }
                                        Err(e) => {
                                            tracing::warn!(
                                                error = %format!("{e:#}"),
                                                "Live Trade2 merchant tab refresh failed"
                                            );
                                            snap.merchant_status = Some(
                                                format_trade2_sync_status_error(
                                                    "Tab sync failed",
                                                    &e,
                                                    &rl_path_bg,
                                                ),
                                            );
                                        }
                                    }
                                }
                            });
                        if let Err(e) = spawn_res {
                            tracing::warn!(error = %format!("{e:#}"), "failed to spawn merchant live tab refresh thread");
                            merchant_refresh_in_flight.store(false, Ordering::Release);
                            trade2_sync_in_flight.store(false, Ordering::Release);
                            if let Ok(mut snap) = web_snap.lock() {
                                snap.merchant_refreshing = false;
                                snap.merchant_status =
                                    Some(format!("Tab sync thread error: {e:#}"));
                            }
                        }
                    } else {
                        trade2_sync_in_flight.store(false, Ordering::Release);
                    }
                }
                WebCmd::AngeLogin => {
                    ange_manually_signed_out.store(false, Ordering::Release);
                    if ange_login_in_flight
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        if let Ok(mut snap) = web_snap.lock() {
                            snap.ange_logging_in = true;
                            snap.ange_status = Some("Waiting for sign-in...".into());
                        }
                        let flag_bg = Arc::clone(&ange_login_in_flight);
                        let snap_bg = Arc::clone(&web_snap);
                        let league_bg = league.clone();
                        let state_dir_bg = state_dir.clone();
                        let epd = engine.price_book.ex_per_div;
                        let cpd = engine.price_book.chaos_per_div;
                        let spawn_res = std::thread::Builder::new()
                            .name("poe2-ange-login".into())
                            .spawn(move || {
                                let _guard = AtomicFlagGuard {
                                    flag: flag_bg,
                                    value_on_drop: false,
                                };
                                let verify_lg = league_bg.clone();
                                let login_res = poe2_win::poe_login::run_poe_login(move |sid| {
                                    poe2_merchant::verify_ange_session(&verify_lg, sid)
                                });
                                match login_res {
                                    Ok(sid) => {
                                        tracing::info!(
                                            league = %league_bg,
                                            "isolated PoE sign-in succeeded; fetching Ange sales"
                                        );
                                        if let Ok(mut snap) = snap_bg.lock() {
                                            snap.ange_logging_in = false;
                                            snap.ange_connected = true;
                                            snap.ange_refreshing = true;
                                            snap.ange_status =
                                                Some("Signed in — loading Ange sales...".into());
                                            snap.ange_seq = snap.ange_seq.wrapping_add(1);
                                        }
                                        let cache_path = poe2_merchant::ange_sales_path_under(
                                            &state_dir_bg,
                                            &league_bg,
                                        );
                                        let sales_res =
                                            poe2_merchant::fetch_ange_sales_with_options(
                                                &league_bg,
                                                &sid,
                                                epd,
                                                cpd,
                                                &cache_path,
                                                true,
                                            );
                                        if let Ok(mut snap) = snap_bg.lock() {
                                            snap.ange_refreshing = false;
                                            snap.ange_seq = snap.ange_seq.wrapping_add(1);
                                            match sales_res {
                                                Ok(sales_snap) => {
                                                    let summary =
                                                        sales_snap.summarize(chrono::Utc::now());
                                                    snap.ange_status = Some(format!(
                                                        "Signed in · {} sales ({:.1}d)",
                                                        summary.total_count, summary.total_div
                                                    ));
                                                }
                                                Err(e) => {
                                                    snap.ange_status = Some(format!(
                                                        "Signed in, sales fetch failed: {e:#}"
                                                    ));
                                                }
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        tracing::info!(error = %format!("{e:#}"), "isolated PoE sign-in ended");
                                        if let Ok(mut snap) = snap_bg.lock() {
                                            snap.ange_logging_in = false;
                                            snap.ange_status = Some(format!("{e:#}"));
                                            snap.ange_seq = snap.ange_seq.wrapping_add(1);
                                        }
                                    }
                                }
                            });
                        if let Err(e) = spawn_res {
                            tracing::warn!(error = %format!("{e:#}"), "failed to spawn Ange login thread");
                            ange_login_in_flight.store(false, Ordering::Release);
                            if let Ok(mut snap) = web_snap.lock() {
                                snap.ange_logging_in = false;
                                snap.ange_status = Some(format!("Login thread error: {e:#}"));
                            }
                        }
                    }
                }
                WebCmd::AngeLogout => {
                    ange_manually_signed_out.store(true, Ordering::Release);
                    if let Err(e) = poe2_win::credential::clear_poe_session() {
                        tracing::warn!(error = %e, "failed to clear Windows Credential entry");
                    }
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.ange_connected = false;
                        snap.ange_logging_in = false;
                        snap.ange_refreshing = false;
                        snap.ange_status = Some("Signed out".into());
                        snap.ange_seq = snap.ange_seq.wrapping_add(1);
                    }
                }
                WebCmd::RefreshAngeSales { force } => {
                    spawn_ange_refresh(
                        league.clone(),
                        engine.price_book.ex_per_div,
                        engine.price_book.chaos_per_div,
                        force,
                    );
                }
                WebCmd::ScanCraftStash { force } => {
                    let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
                        &state_dir, &league,
                    ));
                    let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path);
                    if rem_cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
                        if let Ok(mut snap) = web_snap.lock() {
                            snap.trade2_cooldown_secs = rem_cd;
                            snap.craft_stash_status = Some(format!(
                                "Trade2 cooling down ({}) — showing cached sheet",
                                poe2_merchant::format_cooldown_duration(rem_cd)
                            ));
                        }
                        continue;
                    }
                    if trade2_sync_in_flight
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_err()
                    {
                        if !craft_stash_scan_in_flight.load(Ordering::Acquire)
                            && let Ok(mut snap) = web_snap.lock()
                        {
                            snap.craft_stash_status =
                                Some("Waiting — another Trade2 sync is in progress".into());
                        }
                        continue;
                    }
                    if craft_stash_scan_in_flight
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        if let Ok(mut snap) = web_snap.lock() {
                            snap.craft_stash_scanning = true;
                            snap.craft_stash_status = Some(if force {
                                "Force rescanning Craft Stash...".into()
                            } else {
                                "Refreshing Craft Stash...".into()
                            });
                        }
                        let trade_bg = Arc::clone(&trade);
                        let snap_bg = Arc::clone(&web_snap);
                        let flag_bg = Arc::clone(&craft_stash_scan_in_flight);
                        let trade2_gate_bg = Arc::clone(&trade2_sync_in_flight);
                        let rl_path_bg = rl_path.clone();
                        let opts = poe2_core::craft_stash::CraftStashScanOptions {
                            league: league.clone(),
                            state_dir: state_dir.clone(),
                            data_dir: data_dir.clone(),
                            account_override: None,
                            currency_override: None,
                            prices_override: None,
                            from_cache_only: false,
                            force_rescan: force,
                            min_craft_net_div: engine.settings.min_craft_net_div,
                        };
                        let spawn_res = std::thread::Builder::new()
                            .name("poe2-craft-stash-scan".into())
                            .spawn(move || {
                                let _gate_guard = AtomicFlagGuard {
                                    flag: trade2_gate_bg,
                                    value_on_drop: false,
                                };
                                let _guard = AtomicFlagGuard {
                                    flag: flag_bg,
                                    value_on_drop: false,
                                };
                                let result = poe2_core::craft_stash::run_craft_stash_scan(
                                    &opts,
                                    Some(&trade_bg),
                                );
                                if let Ok(mut snap) = snap_bg.lock() {
                                    snap.craft_stash_scanning = false;
                                    snap.craft_stash_seq = snap.craft_stash_seq.wrapping_add(1);
                                    snap.trade2_cooldown_secs =
                                        poe2_merchant::remaining_cooldown_secs(&rl_path_bg);
                                    match result {
                                        Ok(sheet) => {
                                            let c = sheet
                                                .items
                                                .iter()
                                                .filter(|i| {
                                                    i.verdict == poe2_merchant::CraftVerdict::Craft
                                                })
                                                .count();
                                            let s = sheet
                                                .items
                                                .iter()
                                                .filter(|i| {
                                                    i.verdict == poe2_merchant::CraftVerdict::Sell
                                                })
                                                .count();
                                            let j = sheet
                                                .items
                                                .iter()
                                                .filter(|i| {
                                                    i.verdict == poe2_merchant::CraftVerdict::Junk
                                                })
                                                .count();
                                            let msg = format!(
                                                "Scanned {} items ({c} CRAFT · {s} SELL · {j} JUNK)",
                                                sheet.items.len()
                                            );
                                            tracing::info!(
                                                items = sheet.items.len(),
                                                craft = c,
                                                sell = s,
                                                junk = j,
                                                "Wisdom Craft Stash scan completed"
                                            );
                                            snap.craft_stash_status = Some(msg);
                                        }
                                        Err(e) => {
                                            tracing::warn!(
                                                error = %format!("{e:#}"),
                                                "Wisdom Craft Stash scan failed"
                                            );
                                            snap.craft_stash_status = Some(
                                                format_trade2_sync_status_error(
                                                    "Scan failed",
                                                    &e,
                                                    &rl_path_bg,
                                                ),
                                            );
                                        }
                                    }
                                }
                            });
                        if let Err(e) = spawn_res {
                            tracing::warn!(error = %format!("{e:#}"), "failed to spawn craft stash scan thread");
                            craft_stash_scan_in_flight.store(false, Ordering::Release);
                            trade2_sync_in_flight.store(false, Ordering::Release);
                            if let Ok(mut snap) = web_snap.lock() {
                                snap.craft_stash_scanning = false;
                                snap.craft_stash_status =
                                    Some(format!("Scan thread error: {e:#}"));
                            }
                        }
                    } else {
                        trade2_sync_in_flight.store(false, Ordering::Release);
                    }
                }
                WebCmd::ToggleCraftStashDone { id } => {
                    if let Err(e) =
                        poe2_merchant::toggle_craft_stash_done_atomic(&state_dir, &league, &id)
                    {
                        tracing::warn!(error = %e, id = %id, "failed to save craft_stash_done.json");
                    }
                }
                WebCmd::MarkCraftStashBatchDone { ids } => {
                    if let Err(e) = poe2_merchant::mark_craft_stash_batch_done_atomic(
                        &state_dir, &league, &ids,
                    ) {
                        tracing::warn!(
                            error = %e,
                            count = ids.len(),
                            "failed to batch-save craft_stash_done.json"
                        );
                    }
                }
                WebCmd::ScanClientLogTrades => {
                    if trades_scan_in_flight
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        let client_log_path = engine
                            .client_log
                            .as_ref()
                            .map(|t| t.path().to_path_buf())
                            .or_else(poe2_core::trades::discover_client_log_path);
                        let Some(log_path) = client_log_path else {
                            trades_scan_in_flight.store(false, Ordering::Release);
                            if let Ok(mut snap) = web_snap.lock() {
                                snap.trades_scanning = false;
                                snap.trades_status = Some(
                                    "Client.txt not found — launch PoE2 or set POE2_CLIENT_TXT"
                                        .into(),
                                );
                                snap.trades_seq = snap.trades_seq.wrapping_add(1);
                            }
                            continue;
                        };
                        if let Ok(mut snap) = web_snap.lock() {
                            snap.trades_scanning = true;
                            snap.trades_status =
                                Some(format!("Scanning {}…", log_path.display()));
                        }
                        let snap_bg = Arc::clone(&web_snap);
                        let flag_bg = Arc::clone(&trades_scan_in_flight);
                        let league_bg = league.clone();
                        let state_dir_bg = state_dir.clone();
                        let book_bg = engine.price_book.clone();
                        let spawn_res = std::thread::Builder::new()
                            .name("poe2-trades-scan".into())
                            .spawn(move || {
                                let _guard = AtomicFlagGuard {
                                    flag: flag_bg,
                                    value_on_drop: false,
                                };
                                let result = poe2_core::trades::sync_trades_from_client_log(
                                    &log_path,
                                    &league_bg,
                                    &state_dir_bg,
                                    &book_bg,
                                );
                                if let Ok(mut snap) = snap_bg.lock() {
                                    snap.trades_scanning = false;
                                    snap.trades_seq = snap.trades_seq.wrapping_add(1);
                                    match result {
                                        Ok(rep) => {
                                            let msg = format!(
                                                "Scanned Client.txt: {} matched, +{} new ({} total)",
                                                rep.matched_trades,
                                                rep.newly_appended,
                                                rep.total_trades
                                            );
                                            tracing::info!(
                                                scanned_lines = rep.scanned_lines,
                                                matched = rep.matched_trades,
                                                merchant_imported = rep.merchant_imported,
                                                newly_appended = rep.newly_appended,
                                                total = rep.total_trades,
                                                "Client.txt trade sync completed"
                                            );
                                            snap.trades_status = Some(msg);
                                        }
                                        Err(e) => {
                                            tracing::warn!(
                                                error = %format!("{e:#}"),
                                                "Client.txt trade sync failed"
                                            );
                                            snap.trades_status =
                                                Some(format!("Scan failed: {e:#}"));
                                        }
                                    }
                                }
                            });
                        if let Err(e) = spawn_res {
                            tracing::warn!(error = %format!("{e:#}"), "failed to spawn trades scan thread");
                            trades_scan_in_flight.store(false, Ordering::Release);
                            if let Ok(mut snap) = web_snap.lock() {
                                snap.trades_scanning = false;
                                snap.trades_status =
                                    Some(format!("Scan thread error: {e:#}"));
                            }
                        }
                    }
                }
                WebCmd::SetHudPob2Mode(on) => {
                    hud_pob2_upgrade_enabled = on;
                    tracing::info!(
                        hud_pob2_upgrade_enabled = on,
                        "updated Ctrl+C HUD mode (default: Live Craft Solver)"
                    );
                }
                WebCmd::Quit => {
                    tracing::info!("shutting down PoE2 Crafting Bench worker");
                    let _ = build_req_tx.send(build_worker::BuildReq::Shutdown);
                    let _ = craft_req_tx.send(craft_lab_worker::CraftLabReq::Shutdown);
                    if let Some(h) = &mut hud {
                        h.clear();
                    }
                    drop(hud);
                    return Ok(());
                }
            }
            last_snap_sync = Instant::now() - Duration::from_secs(5);
        }

        // Poll cached PoE2 window handle (cheap Win32 check; rescans processes at most every 1.5s)
        let current_win = win_tracker.poll();
        let poe_attached = current_win.is_some();
        let poe_in_front = current_win.as_ref().is_some_and(|w| w.in_front);
        keys.sync_global_hotkeys(poe_in_front && enabled);

        if let Some(ref win) = current_win {
            if !last_seen_win {
                tracing::info!(
                    pid = win.pid,
                    x = win.client_box.x,
                    y = win.client_box.y,
                    w = win.client_box.width,
                    h = win.client_box.height,
                    in_front = win.in_front,
                    "attached to PoE2 window"
                );
                last_seen_win = true;
            }
            // Re-attach Client.txt tailer if PoE2 started or switched install paths (e.g. Steam vs Standalone)
            if let Some(p) = win.client_txt_path()
                && engine.client_log.as_ref().map(|t| t.path()) != Some(p.as_path())
            {
                let tailer = poe2_core::client_log::ClientLogTailer::new(p.clone());
                if let Some(ref area) = tailer.current_area {
                    engine.state.current_zone = Some(area.area_name.clone());
                    tracing::info!(
                        path = ?p,
                        zone = %area.area_name,
                        is_haven = area.is_haven,
                        "attached Client.txt tailer and seeded live zone"
                    );
                } else {
                    tracing::info!(path = ?p, "attached Client.txt tailer");
                }
                engine.client_log = Some(tailer);
            }
        } else if last_seen_win {
            last_seen_win = false;
            if let Some(h) = &mut hud {
                h.clear();
            }
            engine.last_scene = None;
        }

        // Focus-gated hotkeys & zero-capture movement/dismiss observers
        let mut clear_reason: Option<&'static str> = None;
        for act in keys.poll() {
            match act {
                HotkeyAction::ScanScreen if poe_in_front && enabled => trigger_scan = true,
                HotkeyAction::UnveilScan if poe_in_front && enabled => trigger_unveil = true,
                HotkeyAction::Diagnose if poe_in_front => trigger_diag = true,
                HotkeyAction::ToggleOverlay if poe_attached => {
                    enabled = !enabled;
                    tracing::info!(enabled, "overlay toggled via hotkey");
                    if !enabled {
                        clear_reason = Some("toggle_off");
                    }
                    last_snap_sync = Instant::now() - Duration::from_secs(5);
                }
                HotkeyAction::CheckRareClipboard if poe_in_front => {
                    if let Some(txt) = read_clipboard_text()
                        && is_poe2_clipboard_item(&txt)
                    {
                        if poe2_merchant::is_craftable_clipboard_item(&txt) {
                            next_craft_req_id = next_craft_req_id.wrapping_add(1).max(1);
                            let _ = craft_req_tx.send(craft_lab_worker::CraftLabReq::SolveText {
                                req_id: next_craft_req_id,
                                item_text: txt.clone(),
                                depth: active_craft_depth,
                                include_mdp: true,
                                auto_triggered: true,
                            });
                        }
                        if let Some(item) = parse_clipboard_item(&txt)
                            && engine.settings.enable_rare_check
                            && rare_check_in_flight
                                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                                .is_ok()
                        {
                            let trade_bg = Arc::clone(&trade);
                            let lg_bg = league.clone();
                            let book_bg = engine.price_book.clone();
                            let in_person = engine.settings.trade_in_person;
                            let eff_pob2_exe = pob2_exe.clone().or_else(|| {
                                engine
                                    .settings
                                    .pob2_exe
                                    .as_deref()
                                    .filter(|s| !s.is_empty())
                                    .map(PathBuf::from)
                            });
                            let eff_build_xml = build_xml.clone().or_else(|| {
                                engine
                                    .settings
                                    .pob2_build_xml
                                    .as_deref()
                                    .filter(|s| !s.is_empty())
                                    .map(PathBuf::from)
                            });
                            let flag_bg = Arc::clone(&rare_check_in_flight);
                            let spawn_res = std::thread::Builder::new()
                                .name("poe2-rare-check".into())
                                .spawn(move || {
                                    let _guard = AtomicFlagGuard {
                                        flag: flag_bg,
                                        value_on_drop: false,
                                    };
                                    tracing::info!(
                                        rarity = %item.rarity,
                                        base = %item.base_type,
                                        "checking rare item in background"
                                    );
                                    let q = build_rare_trade_query(&item, 10, in_person);
                                    match trade_bg.query_price(&lg_bg, &q, &book_bg) {
                                        Ok(Some(quote)) => tracing::info!(
                                            divine = quote.divine,
                                            listings = quote.total_listings,
                                            "trade2 rare estimate"
                                        ),
                                        Ok(None) => tracing::info!("trade2 returned no rare listings"),
                                        Err(e) => {
                                            tracing::warn!(error = %e, "trade2 rare price query failed")
                                        }
                                    }
                                    if let (Some(exe), Some(xml)) = (&eff_pob2_exe, &eff_build_xml) {
                                        match evaluate_pob2_upgrade(exe, xml, &txt) {
                                            Ok(delta) => tracing::info!(
                                                summary = %delta.summary,
                                                "pob2-core upgrade delta"
                                            ),
                                            Err(e) => tracing::warn!(
                                                error = %e,
                                                "pob2-core upgrade evaluation failed"
                                            ),
                                        }
                                    }
                                });
                            if let Err(e) = spawn_res {
                                tracing::warn!(error = %e, "failed to spawn rare check thread");
                                rare_check_in_flight.store(false, Ordering::Release);
                            }
                        }
                    }
                }
                HotkeyAction::CycleRepriceOverlay
                    if poe_in_front && enabled =>
                {
                    craft_stash_tab_idx = None;
                    craft_stash_panel_rect = None;
                    if let Some(ref win) = current_win
                        && win.visible_unobstructed
                        && let Some(sheet) =
                            poe2_core::reprice::load_reprice_sheet(&state_dir, &league)
                    {
                        let (pending_tabs, next_target) =
                            next_pending_reprice_tab(&sheet, reprice_tab_name.as_deref());
                        if pending_tabs.is_empty() {
                            if reprice_empty_banner {
                                clear_reason = Some("reprice_empty_off");
                            } else {
                                let view = poe2_core::models::GameView::new(
                                    win.client_box.width,
                                    win.client_box.height,
                                );
                                let banner_scene = poe2_core::models::HudScene {
                                    screen: win.client_box,
                                    scale: view.scale,
                                    crop_left: view.crop_left,
                                    labels: Vec::new(),
                                    summary_lines: vec!["F6 Reprice: Nothing left to reprice".to_string()],
                                    summary_anchor: Some(poe2_core::models::PixelBox::new(
                                        win.client_box.x + 28,
                                        win.client_box.y + 88,
                                        320,
                                        40,
                                    )),
                                    cutouts: Vec::new(),
                                    upgrade_card: None,
                                    unveil_card: None,
                                    theme: engine.settings.theme.clone(),
                                };
                                if hud.is_none()
                                    && hud_retry_after
                                        .is_none_or(|retry_at| Instant::now() >= retry_at)
                                    && let Ok(created) = CompositionHud::create(
                                        win.client_box,
                                        div_icon_path.as_deref(),
                                    )
                                {
                                    hud = Some(created);
                                    hud_retry_after = None;
                                }
                                if let Some(h) = &mut hud
                                    && h.draw(&banner_scene).is_ok()
                                {
                                    hud_visible = true;
                                    reprice_tab_name = None;
                                    reprice_empty_banner = true;
                                    reprice_panel_rect = None;
                                    if let Ok(mut snap) = web_snap.lock() {
                                        snap.hud_visible = true;
                                    }
                                    tracing::info!("drew F6 banner: Nothing left to reprice");
                                }
                            }
                        } else if let Some((idx, tab_name)) = next_target {
                            reprice_empty_banner = false;
                            let (scene, panel_rect) = poe2_core::reprice::build_reprice_scene(
                                &sheet,
                                &tab_name,
                                idx,
                                pending_tabs.len(),
                                win.client_box,
                                &engine.settings.theme,
                            );
                            if hud.is_none()
                                && hud_retry_after
                                    .is_none_or(|retry_at| Instant::now() >= retry_at)
                            {
                                match CompositionHud::create(
                                    win.client_box,
                                    div_icon_path.as_deref(),
                                ) {
                                    Ok(created) => {
                                        hud = Some(created);
                                        hud_retry_after = None;
                                    }
                                    Err(e) => {
                                        tracing::warn!(error = %e, "HUD create failed for reprice overlay");
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                    }
                                }
                            }
                            if let Some(h) = &mut hud {
                                if let Err(e) = h.draw(&scene) {
                                    tracing::warn!(error = %e, "HUD draw failed for reprice overlay");
                                    hud = None;
                                    hud_visible = false;
                                    reprice_tab_name = None;
                                    reprice_empty_banner = false;
                                    reprice_panel_rect = None;
                                    hud_retry_after =
                                        Some(Instant::now() + Duration::from_millis(500));
                                } else {
                                    hud_visible = true;
                                    reprice_tab_name = Some(tab_name.clone());
                                    reprice_panel_rect = Some(panel_rect);
                                    if let Ok(mut snap) = web_snap.lock() {
                                        snap.hud_visible = true;
                                    }
                                    tracing::info!(
                                        tab = %tab_name,
                                        pending_tabs = pending_tabs.len(),
                                        labels = scene.labels.len(),
                                        "drew Merchant Reprice HUD overlay (F6)"
                                    );
                                }
                            }
                        } else {
                            clear_reason = Some("reprice_cycle_off");
                        }
                    }
                }
                HotkeyAction::CycleCraftStashOverlay
                    if poe_in_front && enabled =>
                {
                    reprice_tab_name = None;
                    reprice_empty_banner = false;
                    reprice_panel_rect = None;
                    let Some(ref win) = current_win else {
                        tracing::warn!("F7 Craft Stash overlay skipped: PoE2 window unavailable");
                        continue;
                    };
                    if !win.visible_unobstructed {
                        tracing::info!(
                            "F7 Craft Stash overlay skipped: PoE2 window obstructed or minimized"
                        );
                        continue;
                    }
                    let Some(sheet) =
                        poe2_core::craft_stash::load_craft_stash_sheet(&state_dir, &league)
                    else {
                        tracing::warn!(
                            league = %league,
                            path = %poe2_merchant::craft_stash_sheet_path(&state_dir, &league).display(),
                            "F7 Craft Stash overlay skipped: craft_stash_sheet.json missing or unreadable"
                        );
                        continue;
                    };
                    let tabs = sheet.ordered_tabs();
                    if tabs.is_empty() {
                        tracing::info!(
                            league = %league,
                            "F7 Craft Stash overlay skipped: craft_stash_sheet.json has 0 tabs"
                        );
                        clear_reason = Some("craft_stash_empty");
                    } else {
                        let next_idx = match craft_stash_tab_idx {
                            None => Some(0),
                            Some(i) if i + 1 < tabs.len() => Some(i + 1),
                            Some(_) => None,
                        };
                        if let Some(idx) = next_idx {
                            let tab_name = &tabs[idx];
                            let (scene, panel_rect) =
                                poe2_core::craft_stash::build_craft_stash_overlay_frame_with_min_gain(
                                    &sheet,
                                    tab_name,
                                    idx,
                                    tabs.len(),
                                    win.client_box,
                                    &engine.settings.theme,
                                    engine
                                        .settings
                                        .craft_stash_min_gain_div
                                        .max(engine.settings.min_craft_net_div),
                                );
                            if hud.is_none()
                                && hud_retry_after
                                    .is_none_or(|retry_at| Instant::now() >= retry_at)
                            {
                                match CompositionHud::create(
                                    win.client_box,
                                    div_icon_path.as_deref(),
                                ) {
                                    Ok(created) => {
                                        hud = Some(created);
                                        hud_retry_after = None;
                                    }
                                    Err(e) => {
                                        tracing::warn!(error = %e, "HUD create failed for craft stash overlay");
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                    }
                                }
                            }
                            if let Some(h) = &mut hud {
                                if let Err(e) = h.draw(&scene) {
                                    tracing::warn!(error = %e, "HUD draw failed for craft stash overlay");
                                    hud = None;
                                    hud_visible = false;
                                    craft_stash_tab_idx = None;
                                    craft_stash_panel_rect = None;
                                    hud_retry_after =
                                        Some(Instant::now() + Duration::from_millis(500));
                                } else {
                                    hud_visible = true;
                                    craft_stash_tab_idx = Some(idx);
                                    craft_stash_panel_rect = Some(panel_rect);
                                    if let Ok(mut snap) = web_snap.lock() {
                                        snap.hud_visible = true;
                                    }
                                    tracing::info!(
                                        tab = %tab_name,
                                        labels = scene.labels.len(),
                                        "drew Craft Stash HUD overlay (F7)"
                                    );
                                }
                            }
                        } else {
                            tracing::info!("F7 Craft Stash overlay cycled off");
                            clear_reason = Some("craft_stash_cycle_off");
                        }
                    }
                }
                HotkeyAction::CopyItemObserved { x, y } if poe_in_front => {
                    // Snapshot OS clipboard sequence counter (0 lock contention); poll it every 2ms
                    // so we read the clipboard strictly ONCE the instant PoE2 finishes writing (~4–10ms).
                    pending_ctrl_c = Some((Instant::now(), clipboard_sequence_number(), x, y));
                }
                HotkeyAction::EquipClipboardItem { x, y }
                    if poe_in_front && enabled && engine.settings.enable_ctrl_c_sim =>
                {
                    // Strictly 1 clipboard read on manual Ctrl+V: only triggers when clipboard
                    // holds a valid PoE2 gear item (never interferes with pasting whispers/regexes).
                    if let Some(txt) = read_clipboard_text()
                        && let Some(item) = parse_clipboard_item(&txt)
                    {
                        let slots = poe2_core::pob2_bridge::candidate_slots_for_item_class(
                            &item.item_class,
                        );
                        if !slots.is_empty() {
                            let target_slot = last_item_sim
                                .as_ref()
                                .filter(|sim| sim.raw_item_text == txt)
                                .map(|sim| sim.card.slot.clone())
                                .unwrap_or_else(|| slots[0].to_string());
                            let _ = build_req_tx.send(build_worker::BuildReq::EquipItem {
                                slot: target_slot,
                                item_text: txt,
                                cursor: Some((x, y)),
                            });
                        }
                    }
                }
                HotkeyAction::EscapeObserved
                    if poe_in_front && (hud_visible || engine.has_active_scene()) =>
                {
                    clear_reason = Some("escape");
                }
                HotkeyAction::MovementObserved
                    if poe_in_front && (hud_visible || engine.has_active_scene()) =>
                {
                    clear_reason = Some("movement");
                }
                HotkeyAction::LeftClickObserved { x, y }
                    if poe_in_front
                        && (hud_visible || engine.has_active_scene())
                        && !engine.point_in_active_panels(x, y)
                        && !reprice_panel_rect.is_some_and(|r| r.holds(x, y))
                        && !craft_stash_panel_rect.is_some_and(|r| r.holds(x, y)) =>
                {
                    clear_reason = Some("click_outside");
                }
                _ => {}
            }
        }

        // Immediately clear HUD on Alt-Tab / window minimized / occluded (zero screen capture)
        if let Some(ref win) = current_win
            && !win.visible_unobstructed
            && (hud_visible || engine.has_active_scene())
        {
            clear_reason = Some("unobstructed");
        }

        // Independently tail Client.txt every 500ms (local log file — no screen capture)
        if last_log_poll.elapsed() >= Duration::from_millis(500) {
            last_log_poll = Instant::now();
            let prev_trades_logged = engine.trades_logged_count;
            if engine.poll_client_log(None) && (hud_visible || engine.has_active_scene()) {
                clear_reason = Some("zone_change");
            }
            if engine.trades_logged_count != prev_trades_logged
                && let Ok(mut snap) = web_snap.lock()
            {
                snap.trades_seq = snap.trades_seq.wrapping_add(1);
                snap.trades_status = Some("Logged new confirmed trade from Client.txt".into());
            }
        }

        if let Some(reason) = clear_reason {
            if let Some(h) = &mut hud {
                h.clear();
            }
            if hud_visible {
                hud_visible = false;
                tracing::info!(reason, "cleared HUD scene");
                if let Ok(mut snap) = web_snap.lock() {
                    snap.hud_visible = false;
                }
            }
            engine.clear_active_stash();
            reprice_tab_name = None;
            reprice_empty_banner = false;
            reprice_panel_rect = None;
            craft_stash_tab_idx = None;
            craft_stash_panel_rect = None;
        }

        // Fire single clipboard read as soon as PoE2 updates the OS clipboard sequence counter
        // (typically 4–10ms, falling back after 48ms; strictly 1 clipboard read per manual Ctrl+C).
        if let Some((started, seq_before, cx, cy)) = pending_ctrl_c {
            let seq_changed = {
                let cur_seq = clipboard_sequence_number();
                cur_seq != 0 && cur_seq != seq_before
            };
            let fallback_due = started.elapsed() >= Duration::from_millis(48);
            if seq_changed || fallback_due {
                pending_ctrl_c = None;
                if poe_in_front
                    && let Some(txt) = read_clipboard_text()
                    && is_poe2_clipboard_item(&txt)
                {
                    let trimmed_txt = txt.trim().to_string();
                    let is_craftable = poe2_merchant::is_craftable_clipboard_item(&trimmed_txt);
                    // 0) Pre-filter non-craftable clipboard items (currency, gems, maps, tablets, omens)
                    //    BEFORE queuing SolveText or pending_craft_hud (prevents 500 Hz spin & ghost cards!).
                    if is_craftable {
                        let is_veiled_item = poe2_craft_solver::has_unrevealed_veil(&trimmed_txt);
                        next_craft_req_id = next_craft_req_id.wrapping_add(1).max(1);
                        let req_id = next_craft_req_id;
                        let _ = craft_req_tx.send(craft_lab_worker::CraftLabReq::SolveText {
                            req_id,
                            item_text: trimmed_txt.clone(),
                            depth: active_craft_depth,
                            include_mdp: false,
                            auto_triggered: true,
                        });

                        // Auto-detect open Well of Souls / Reforging Bench modal on veiled or
                        // pending Forgemark/Bloodmark items (zero capture on non-veiled items and
                        // strictly zero capture in-map!). Falls back silently to normal Craft HUD
                        // card if the modal is not currently open on screen.
                        let mut auto_unveil_drawn = false;
                        if is_veiled_item
                            && enabled
                            && !engine.is_in_map()
                            && let Some(ref win) = current_win
                            && win.visible_unobstructed
                        {
                            let t0 = Instant::now();
                            if let Some(ucard) = capture_and_build_unveil_card(
                                win.client_box,
                                &trimmed_txt,
                                &mut capturer,
                                &ocr,
                                hud.as_ref(),
                                hud_visible,
                                &state_dir,
                                &data_dir,
                                &league,
                                &engine.price_book,
                                &mut gbdt_bank_cache,
                                &mut poe2db_cache,
                                &mut unveil_surface_cache,
                                t0,
                            ) {
                                let view = poe2_core::models::GameView::new(
                                    win.client_box.width,
                                    win.client_box.height,
                                );
                                let uscene = poe2_core::models::HudScene {
                                    screen: win.client_box,
                                    scale: view.scale,
                                    crop_left: view.crop_left,
                                    labels: Vec::new(),
                                    summary_lines: Vec::new(),
                                    summary_anchor: None,
                                    cutouts: Vec::new(),
                                    upgrade_card: None,
                                    unveil_card: Some(ucard.clone()),
                                    theme: engine.settings.theme.clone(),
                                };
                                if hud.is_none()
                                    && hud_retry_after
                                        .is_none_or(|retry_at| Instant::now() >= retry_at)
                                    && let Ok(created) = CompositionHud::create(
                                        win.client_box,
                                        div_icon_path.as_deref(),
                                    )
                                {
                                    hud = Some(created);
                                    hud_retry_after = None;
                                }
                                if let Some(h) = &mut hud
                                    && h.draw(&uscene).is_ok()
                                {
                                    hud_visible = true;
                                    auto_unveil_drawn = true;
                                    let _ = craft_req_tx.send(
                                        craft_lab_worker::CraftLabReq::SetUnveilCard(Some(
                                            ucard.clone(),
                                        )),
                                    );
                                    if let Ok(mut snap) = web_snap.lock() {
                                        snap.hud_visible = true;
                                        if let Some(ref mut cl) = snap.craft_lab {
                                            cl.last_unveil_card = Some(ucard);
                                        }
                                    }
                                    tracing::info!(
                                        ms = t0.elapsed().as_millis() as u64,
                                        "auto-drew Well of Souls / Reforging unveil advisor HUD on Ctrl+C"
                                    );
                                }
                            }
                        }

                        if !auto_unveil_drawn && !hud_pob2_upgrade_enabled && enabled {
                            // Default mode: Live Craft Solver Direct2D HUD card (pops when matching req_id returns)
                            pending_craft_hud = Some((req_id, trimmed_txt.clone(), cx, cy, started));
                        }
                    }

                    if hud_pob2_upgrade_enabled {
                    // Explicit opt-in PoB2 DPS/EHP HUD mode: instant unified price card + PoB2 comparison
                    if let Some(item) = parse_clipboard_item(&trimmed_txt) {
                        if enabled
                            && (engine.settings.enable_ctrl_c_sim || engine.settings.enable_rare_check)
                        {
                            let cpd = if engine.price_book.chaos_per_div > 0.0 {
                                engine.price_book.chaos_per_div
                            } else {
                                22.5
                            };
                            let craft_book = load_craft_prices_cached(
                                &state_dir,
                                &league,
                                &mut craft_price_cache,
                            );
                            let comp_book = load_market_comps_cached(
                                &state_dir,
                                &data_dir,
                                &league,
                                &mut market_comps_cache,
                            );
                            let gbdt_bank = load_gbdt_bank_cached(
                                &state_dir,
                                &data_dir,
                                &league,
                                &mut gbdt_bank_cache,
                            );
                            let poe2db = load_poe2db_cached(
                                &state_dir,
                                &data_dir,
                                &league,
                                &mut poe2db_cache,
                            );
                            if let Some(price_card) = build_instant_price_card(
                                &trimmed_txt,
                                &item,
                                craft_book,
                                comp_book,
                                gbdt_bank,
                                poe2db,
                                cpd,
                                cx,
                                cy,
                            ) && let Some(ref win) = current_win
                                && win.visible_unobstructed
                            {
                                let price_outcome = poe2_core::pob2_bridge::ItemSimOutcome {
                                    card: price_card.clone(),
                                    raw_item_text: trimmed_txt.clone(),
                                    item_class: item.item_class.clone(),
                                    rarity: item.rarity.clone(),
                                };
                                if let Ok(mut snap) = web_snap.lock() {
                                    snap.last_item_sim = Some(price_outcome);
                                }
                                let mut scene = engine.last_scene.clone().unwrap_or_else(|| {
                                    let view = poe2_core::models::GameView::new(
                                        win.client_box.width,
                                        win.client_box.height,
                                    );
                                    poe2_core::models::HudScene {
                                        screen: win.client_box,
                                        scale: view.scale,
                                        crop_left: view.crop_left,
                                        labels: Vec::new(),
                                        summary_lines: Vec::new(),
                                        summary_anchor: None,
                                        cutouts: Vec::new(),
                                        upgrade_card: None,
                                        unveil_card: None,
                                        theme: engine.settings.theme.clone(),
                                    }
                                });
                                scene.upgrade_card = Some(price_card.clone());
                                if hud.is_none()
                                    && hud_retry_after
                                        .is_none_or(|retry_at| Instant::now() >= retry_at)
                                {
                                    match CompositionHud::create(
                                        win.client_box,
                                        div_icon_path.as_deref(),
                                    ) {
                                        Ok(created) => {
                                            hud = Some(created);
                                            hud_retry_after = None;
                                        }
                                        Err(e) => {
                                            tracing::warn!(error = %e, "HUD create failed for price card");
                                            hud_retry_after =
                                                Some(Instant::now() + Duration::from_millis(500));
                                        }
                                    }
                                }
                                if let Some(h) = &mut hud {
                                    if let Err(e) = h.draw(&scene) {
                                        tracing::warn!(error = %e, "HUD draw failed for price card");
                                        hud = None;
                                        hud_visible = false;
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                    } else {
                                        hud_visible = true;
                                        if let Ok(mut snap) = web_snap.lock() {
                                            snap.hud_visible = true;
                                        }
                                        tracing::info!(
                                            slot = %price_card.slot,
                                            headline = ?price_card.price_headline,
                                            "drew instant Ctrl+C unified price card"
                                        );
                                    }
                                }
                            }
                        }
                        if enabled && engine.settings.enable_ctrl_c_sim {
                            let _ = build_req_tx.send(build_worker::BuildReq::CompareClipboard {
                                item_text: trimmed_txt,
                                cursor_x: cx,
                                cursor_y: cy,
                            });
                        }
                    }
                }
            }
            }
        }

        // Drain build/sim/OAuth events from the warm pob2 worker
        while let Ok(ev) = build_evt_rx.try_recv() {
            match ev {
                build_worker::BuildEvt::Pob2ExeDetected(exe) => {
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.pob2_exe_detected = exe;
                    }
                }
                build_worker::BuildEvt::LocalBuilds(builds) => {
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.local_builds = builds;
                    }
                }
                build_worker::BuildEvt::BuildLoaded(build_snap) => {
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.active_build = Some(*build_snap);
                    }
                }
                build_worker::BuildEvt::Status(msg) => {
                    tracing::info!(status = %msg, "build worker status");
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.build_status = Some(msg);
                    }
                }
                build_worker::BuildEvt::OAuthState {
                    connected,
                    username,
                    characters,
                    busy,
                } => {
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.oauth_connected = connected;
                        snap.oauth_username = username;
                        snap.oauth_characters = characters;
                        snap.oauth_busy = busy;
                    }
                }
                build_worker::BuildEvt::ItemSimReady(mut outcome) => {
                    // Attach unified rare price (explicit rules -> 20-slot GBDT -> kNN fallback) onto PoB2 upgrade card
                    if let Some(item) = parse_clipboard_item(&outcome.raw_item_text) {
                        let cpd = if engine.price_book.chaos_per_div > 0.0 {
                            engine.price_book.chaos_per_div
                        } else {
                            22.5
                        };
                        let craft_book = load_craft_prices_cached(
                            &state_dir,
                            &league,
                            &mut craft_price_cache,
                        );
                        let rules: &[CraftPriceRule] =
                            craft_book.map(|b| b.rules.as_slice()).unwrap_or(&[]);
                        let comps = load_market_comps_cached(
                            &state_dir,
                            &data_dir,
                            &league,
                            &mut market_comps_cache,
                        );
                        let bank = load_gbdt_bank_cached(
                            &state_dir,
                            &data_dir,
                            &league,
                            &mut gbdt_bank_cache,
                        );
                        let poe2db =
                            load_poe2db_cached(&state_dir, &data_dir, &league, &mut poe2db_cache);
                        if let Some(m) = evaluate_rare_price_unified(
                            &outcome.raw_item_text,
                            &item,
                            rules,
                            comps,
                            bank,
                            poe2db,
                            cpd,
                        ) {
                            outcome.card.price_headline = Some(m.headline);
                            outcome.card.price_detail = Some(m.detail);
                        }
                    }
                    last_item_sim = Some((*outcome).clone());
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.last_item_sim = Some((*outcome).clone());
                    }
                    if enabled
                        && poe_in_front
                        && let Some(ref win) = current_win
                        && win.visible_unobstructed
                    {
                        let mut scene = engine.last_scene.clone().unwrap_or_else(|| {
                            let view = poe2_core::models::GameView::new(
                                win.client_box.width,
                                win.client_box.height,
                            );
                            poe2_core::models::HudScene {
                                screen: win.client_box,
                                scale: view.scale,
                                crop_left: view.crop_left,
                                labels: Vec::new(),
                                summary_lines: Vec::new(),
                                summary_anchor: None,
                                cutouts: Vec::new(),
                                upgrade_card: None,
                                unveil_card: None,
                                theme: engine.settings.theme.clone(),
                            }
                        });
                        scene.upgrade_card = Some(outcome.card.clone());
                        if hud.is_none() {
                            let ready_to_create = hud_retry_after
                                .is_none_or(|retry_at| Instant::now() >= retry_at);
                            if ready_to_create {
                                match CompositionHud::create(
                                    win.client_box,
                                    div_icon_path.as_deref(),
                                ) {
                                    Ok(created) => {
                                        hud = Some(created);
                                        hud_retry_after = None;
                                    }
                                    Err(e) => {
                                        tracing::warn!(error = %e, "HUD create failed for upgrade card");
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                    }
                                }
                            }
                        }
                        if let Some(h) = &mut hud {
                            if let Err(e) = h.draw(&scene) {
                                tracing::warn!(error = %e, "HUD draw failed for upgrade card");
                                hud = None;
                                hud_visible = false;
                                hud_retry_after = Some(Instant::now() + Duration::from_millis(500));
                            } else {
                                hud_visible = true;
                                if let Ok(mut snap) = web_snap.lock() {
                                    snap.hud_visible = true;
                                }
                                tracing::info!(
                                    slot = %outcome.card.slot,
                                    verdict = ?outcome.card.verdict,
                                    dps_pct = outcome.card.dps_pct,
                                    ehp_pct = outcome.card.ehp_pct,
                                    ms = outcome.card.elapsed_ms,
                                    "drew Ctrl+C upgrade card"
                                );
                            }
                        }
                    }
                }
            }
        }

        // Expire stale pending_craft_hud only after 15s so even deep 2-open-affix Ring/Amulet
        // solves never silently drop their Ctrl+C Direct2D HUD popup.
        const PENDING_CRAFT_HUD_TIMEOUT_MS: u64 = 15_000;
        if let Some((_, _, _, _, started)) = pending_craft_hud
            && started.elapsed() >= Duration::from_millis(PENDING_CRAFT_HUD_TIMEOUT_MS)
        {
            pending_craft_hud = None;
        }

        // Drain Craft Lab solver snapshots & skip events into companion state + draw live Ctrl+C Craft Solver HUD card
        while let Ok(evt) = craft_evt_rx.try_recv() {
            let craft_snap = match evt {
                craft_lab_worker::CraftLabEvt::SolveSkipped { req_id } => {
                    if pending_craft_hud.as_ref().is_some_and(|p| p.0 == req_id) {
                        pending_craft_hud = None;
                    }
                    continue;
                }
                craft_lab_worker::CraftLabEvt::Snapshot(s) => s,
            };
            let matches_pending = !craft_snap.solving
                && pending_craft_hud
                    .as_ref()
                    .is_some_and(|p| p.0 == craft_snap.last_req_id);
            let craft_card_to_draw = if matches_pending
                && let Some((_req_id, raw_txt, cx, cy, ctrl_c_started)) = pending_craft_hud.take()
            {
                let cpd = if craft_snap.chaos_per_div > 0.0 {
                    craft_snap.chaos_per_div
                } else if engine.price_book.chaos_per_div > 0.0 {
                    engine.price_book.chaos_per_div
                } else {
                    22.5
                };
                if craft_snap.last_raw_text.as_deref() == Some(raw_txt.as_str())
                    && let Some(ref report) = craft_snap.report
                {
                    let mmeta = CraftHudMarketMeta {
                        valuation_source: craft_snap.valuation_source.clone(),
                        surface_age_secs: craft_snap.surface_age_secs,
                        live_comps_count: craft_snap.live_comps_count,
                        live_comps_min_d: craft_snap.live_comps_min_d,
                        live_comps_max_d: craft_snap.live_comps_max_d,
                    };
                    let card = build_craft_solver_hud_card_with_meta(report, Some(&mmeta), cpd, cx, cy);
                    let parsed = parse_clipboard_item(&raw_txt);
                    let outcome = poe2_core::pob2_bridge::ItemSimOutcome {
                        card: card.clone(),
                        raw_item_text: raw_txt,
                        item_class: parsed
                            .as_ref()
                            .map(|p| p.item_class.clone())
                            .unwrap_or_else(|| report.item_class.clone()),
                        rarity: parsed
                            .as_ref()
                            .map(|p| p.rarity.clone())
                            .unwrap_or_else(|| {
                                if report.rarity.is_empty() {
                                    "Rare".to_string()
                                } else {
                                    report.rarity.clone()
                                }
                            }),
                    };
                    Some((card, outcome, ctrl_c_started))
                } else if let Some(item) = parse_clipboard_item(&raw_txt) {
                    let craft_book =
                        load_craft_prices_cached(&state_dir, &league, &mut craft_price_cache);
                    let comp_book = load_market_comps_cached(
                        &state_dir,
                        &data_dir,
                        &league,
                        &mut market_comps_cache,
                    );
                    let gbdt_bank = load_gbdt_bank_cached(
                        &state_dir,
                        &data_dir,
                        &league,
                        &mut gbdt_bank_cache,
                    );
                    let poe2db =
                        load_poe2db_cached(&state_dir, &data_dir, &league, &mut poe2db_cache);
                    build_instant_price_card(
                        &raw_txt, &item, craft_book, comp_book, gbdt_bank, poe2db, cpd, cx, cy,
                    )
                    .map(|card| {
                        let outcome = poe2_core::pob2_bridge::ItemSimOutcome {
                            card: card.clone(),
                            raw_item_text: raw_txt,
                            item_class: item.item_class.clone(),
                            rarity: item.rarity.clone(),
                        };
                        (card, outcome, ctrl_c_started)
                    })
                } else {
                    None
                }
            } else {
                None
            };

            if let Ok(mut snap) = web_snap.lock() {
                snap.craft_lab = Some(*craft_snap);
                if let Some((_, ref outcome, _)) = craft_card_to_draw {
                    snap.last_item_sim = Some(outcome.clone());
                }
            }

            if let Some((craft_card, _, ctrl_c_started)) = craft_card_to_draw
                && enabled
                && let Some(ref win) = current_win
                && win.visible_unobstructed
            {
                let mut scene = engine.last_scene.clone().unwrap_or_else(|| {
                    let view = poe2_core::models::GameView::new(
                        win.client_box.width,
                        win.client_box.height,
                    );
                    poe2_core::models::HudScene {
                        screen: win.client_box,
                        scale: view.scale,
                        crop_left: view.crop_left,
                        labels: Vec::new(),
                        summary_lines: Vec::new(),
                        summary_anchor: None,
                        cutouts: Vec::new(),
                        upgrade_card: None,
                        unveil_card: None,
                        theme: engine.settings.theme.clone(),
                    }
                });
                scene.upgrade_card = Some(craft_card.clone());
                if hud.is_none()
                    && hud_retry_after.is_none_or(|retry_at| Instant::now() >= retry_at)
                {
                    match CompositionHud::create(win.client_box, div_icon_path.as_deref()) {
                        Ok(created) => {
                            hud = Some(created);
                            hud_retry_after = None;
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "HUD create failed for craft solver card");
                            hud_retry_after =
                                Some(Instant::now() + Duration::from_millis(500));
                        }
                    }
                }
                if let Some(h) = &mut hud {
                    if let Err(e) = h.draw(&scene) {
                        tracing::warn!(error = %e, "HUD draw failed for craft solver card");
                        hud = None;
                        hud_visible = false;
                        hud_retry_after = Some(Instant::now() + Duration::from_millis(500));
                    } else {
                        hud_visible = true;
                        let e2e_ms = ctrl_c_started.elapsed().as_millis() as u64;
                        last_draw_ms = Some(e2e_ms);
                        if let Ok(mut snap) = web_snap.lock() {
                            snap.hud_visible = true;
                        }
                        tracing::info!(
                            slot = %craft_card.slot,
                            headline = ?craft_card.price_headline,
                            solve_ms = craft_card.elapsed_ms,
                            e2e_ms,
                            "drew live Ctrl+C Craft Solver HUD card"
                        );
                    }
                }
            }
        }

        // Sync System Tray tooltip & toggle menu label whenever status changes
        if last_tray_status != Some((enabled, last_seen_win)) {
            last_tray_status = Some((enabled, last_seen_win));
            if let Some(ref tray) = tray_handle {
                tray.update_status(enabled, last_seen_win);
            }
        }

        // Single-capture diagnostic snapshot (Alt+Shift+F or explicit "Capture Now" click)
        if trigger_diag
            && let Some(ref win) = current_win
        {
            let diag_dir = state_dir.join("diag");
            let _ = std::fs::create_dir_all(&diag_dir);
            let png_path = diag_dir.join("latest.png");
            let json_path = diag_dir.join("latest.json");

            if hud_visible
                && let Some(ref h) = hud
            {
                h.set_capture_visible(false);
                std::thread::sleep(Duration::from_millis(25));
            }
            let diag_res = capturer.capture(win.client_box).map(|frame| {
                let _ = poe2_cv::imwrite_bgr_png(&png_path, frame);
                engine.diagnose_frame(frame, &ocr)
            });
            if hud_visible
                && let Some(ref h) = hud
            {
                h.set_capture_visible(true);
            }

            match diag_res {
                Ok(report) => {
                    let payload = serde_json::json!({
                        "window": {
                            "pid": win.pid,
                            "x": win.client_box.x,
                            "y": win.client_box.y,
                            "width": win.client_box.width,
                            "height": win.client_box.height,
                            "in_front": win.in_front,
                            "client_txt": win.client_txt_path(),
                        },
                        "report": report,
                    });
                    if let Ok(s) = serde_json::to_string_pretty(&payload) {
                        let _ = std::fs::write(&json_path, s);
                    }
                    diag_seq += 1;
                    last_snap_sync = Instant::now() - Duration::from_secs(5);
                    tracing::info!(
                        png = ?png_path,
                        stash = ?report.stash_detected.as_ref().map(|w| &w.kind),
                        "saved single-capture diagnostic snapshot"
                    );
                }
                Err(e) => tracing::warn!(error = %e, "diagnose capture failed"),
            }
        }

        // Non-blocking periodic poe.ninja refresh honoring user setting (1..=60 minutes)
        let refresh_mins = u64::from(engine.settings.price_refresh_minutes.clamp(1, 60));
        if last_price_refresh.elapsed() >= Duration::from_secs(refresh_mins * 60) {
            try_spawn_price_fetch(false, league.clone(), &mut pending_price_fetch);
            last_price_refresh = Instant::now();
        }

        // Gentle 5-minute cached background Ange sales refresh while PoE2 is running & signed in
        if poe_attached
            && last_ange_refresh.elapsed() >= Duration::from_secs(300)
            && !ange_refresh_in_flight.load(Ordering::Acquire)
        {
            last_ange_refresh = Instant::now();
            if poe2_win::credential::read_poe_session().is_some()
                || (!ange_manually_signed_out.load(Ordering::Acquire)
                    && poe2_win::poe_login::has_saved_login_profile())
            {
                spawn_ange_refresh(
                    league.clone(),
                    engine.price_book.ex_per_div,
                    engine.price_book.chaos_per_div,
                    false,
                );
            }
        }

        // Manual Well of Souls / Reforging Bench Unveil rescan (`F8`): captures ONLY the fast
        // center modal crop (<= 960x960) and re-ranks choices after clicking Echoes Reroll (`⟳`).
        if trigger_unveil
            && enabled
            && let Some(ref win) = current_win
            && win.visible_unobstructed
        {
            let t0 = Instant::now();
            let item_text_opt = web_snap
                .lock()
                .ok()
                .and_then(|s| s.craft_lab.as_ref().and_then(|cl| cl.last_raw_text.clone()))
                .or_else(|| read_clipboard_text().filter(|t| is_poe2_clipboard_item(t)));
            if let Some(item_text) = item_text_opt
                && let Some(ucard) = capture_and_build_unveil_card(
                    win.client_box,
                    &item_text,
                    &mut capturer,
                    &ocr,
                    hud.as_ref(),
                    hud_visible,
                    &state_dir,
                    &data_dir,
                    &league,
                    &engine.price_book,
                    &mut gbdt_bank_cache,
                    &mut poe2db_cache,
                    &mut unveil_surface_cache,
                    t0,
                )
            {
                let view = poe2_core::models::GameView::new(
                    win.client_box.width,
                    win.client_box.height,
                );
                let uscene = poe2_core::models::HudScene {
                    screen: win.client_box,
                    scale: view.scale,
                    crop_left: view.crop_left,
                    labels: Vec::new(),
                    summary_lines: Vec::new(),
                    summary_anchor: None,
                    cutouts: Vec::new(),
                    upgrade_card: None,
                    unveil_card: Some(ucard.clone()),
                    theme: engine.settings.theme.clone(),
                };
                if hud.is_none()
                    && hud_retry_after
                        .is_none_or(|retry_at| Instant::now() >= retry_at)
                    && let Ok(created) = CompositionHud::create(
                        win.client_box,
                        div_icon_path.as_deref(),
                    )
                {
                    hud = Some(created);
                    hud_retry_after = None;
                }
                if let Some(h) = &mut hud
                    && h.draw(&uscene).is_ok()
                {
                    hud_visible = true;
                    let _ = craft_req_tx.send(
                        craft_lab_worker::CraftLabReq::SetUnveilCard(Some(
                            ucard.clone(),
                        )),
                    );
                    if let Ok(mut snap) = web_snap.lock() {
                        snap.hud_visible = true;
                        if let Some(ref mut cl) = snap.craft_lab {
                            cl.last_unveil_card = Some(ucard);
                        }
                    }
                    tracing::info!(
                        ms = t0.elapsed().as_millis() as u64,
                        "drew Well of Souls / Reforging unveil advisor HUD via F8"
                    );
                }
            }
        }

        // Strictly manual screen scan: runs ONLY once per physical rising-edge press of the
        // configured scan hotkey (default `~`), in full compliance with GGG Developer Policy.
        if trigger_scan
            && enabled
            && let Some(ref win) = current_win
            && win.visible_unobstructed
        {
            let t0 = Instant::now();
            if hud_visible
                && let Some(ref h) = hud
            {
                h.set_capture_visible(false);
                std::thread::sleep(Duration::from_millis(25));
            }
            let captured = capturer.capture(win.client_box);
            if hud_visible
                && let Some(ref h) = hud
            {
                h.set_capture_visible(true);
            }
            match captured {
                Ok(frame) => {
                    if trigger_scan {
                    let scan_outcome = engine.process_manual_scan(frame, win.client_box, &ocr);
                    // Persist rolling per-tab PNG + per-slot JSON under diag/stash_scans/ on a
                    // background thread (zero HUD latency, overwrites per tab -> max 13 files)
                    // so missed slots or new league layouts can always be audited from exact pixels.
                    if let Some(diag) = engine.last_manual_stash_diag.clone() {
                        let scan_dir = state_dir.join("diag").join("stash_scans");
                        let slug: String = diag
                            .kind
                            .chars()
                            .map(|c| {
                                if c.is_ascii_alphanumeric() {
                                    c.to_ascii_lowercase()
                                } else {
                                    '_'
                                }
                            })
                            .collect();
                        let frame_clone = frame.clone();
                        let _ = std::thread::Builder::new()
                            .name("poe2-stash-diag-save".into())
                            .spawn(move || {
                                if std::fs::create_dir_all(&scan_dir).is_ok() {
                                    let _ = poe2_cv::imwrite_bgr_png(
                                        scan_dir.join(format!("{slug}.png")),
                                        &frame_clone,
                                    );
                                    if let Ok(js) = serde_json::to_string_pretty(&diag) {
                                        let _ = std::fs::write(
                                            scan_dir.join(format!("{slug}.json")),
                                            js,
                                        );
                                    }
                                }
                            });
                    }
                    match scan_outcome {
                    FrameOutcome::Draw(scene) => {
                        if hud.is_none() {
                            let ready_to_create = hud_retry_after
                                .is_none_or(|retry_at| Instant::now() >= retry_at);
                            if ready_to_create {
                                match CompositionHud::create(
                                    win.client_box,
                                    div_icon_path.as_deref(),
                                ) {
                                    Ok(created) => {
                                        hud = Some(created);
                                        hud_retry_after = None;
                                    }
                                    Err(e) => {
                                        tracing::warn!(
                                            error = %e,
                                            "HUD create failed; retrying after 500ms backoff"
                                        );
                                        engine.last_scene = None;
                                        hud_retry_after =
                                            Some(Instant::now() + Duration::from_millis(500));
                                    }
                                }
                            } else {
                                engine.last_scene = None;
                            }
                        }
                        if let Some(h) = &mut hud {
                            match h.draw(&scene) {
                                Ok(()) => {
                                    let elapsed = t0.elapsed().as_millis() as u64;
                                    last_draw_ms = Some(elapsed);
                                    hud_visible = true;
                                    if let Ok(mut snap) = web_snap.lock() {
                                        snap.hud_visible = true;
                                    }
                                    last_snap_sync = Instant::now() - Duration::from_secs(5);
                                    tracing::info!(
                                        ms = elapsed,
                                        labels = scene.labels.len(),
                                        cutouts = scene.cutouts.len(),
                                        summary = ?scene.summary_lines,
                                        "drew HUD scene (manual scan)"
                                    );
                                }
                                Err(e) => {
                                    tracing::warn!(
                                        error = %e,
                                        "HUD draw error; resetting D3D11 overlay with 500ms backoff"
                                    );
                                    hud = None;
                                    hud_visible = false;
                                    engine.clear_active_stash();
                                    hud_retry_after =
                                        Some(Instant::now() + Duration::from_millis(500));
                                }
                            }
                        }
                    }
                    FrameOutcome::Clear => {
                        if let Some(h) = &mut hud {
                            h.clear();
                        }
                        if hud_visible {
                            hud_visible = false;
                            tracing::info!(reason = "manual_scan_empty", "cleared HUD scene");
                            if let Ok(mut snap) = web_snap.lock() {
                                snap.hud_visible = false;
                            }
                        }
                        engine.clear_active_stash();
                        last_snap_sync = Instant::now() - Duration::from_secs(5);
                    }
                    FrameOutcome::Unchanged => {
                        last_snap_sync = Instant::now() - Duration::from_secs(5);
                    }
                    }
                    }
                }
                Err(e) => tracing::warn!(error = %e, "screen capture failed"),
            }
        }

        // Sync companion snapshot ~every 500ms
        if last_snap_sync.elapsed() >= Duration::from_millis(500) {
            last_snap_sync = Instant::now();
            let is_refreshing =
                price_fetch_in_flight.load(Ordering::Acquire) || pending_price_fetch.is_some();
            let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
                &state_dir, &league,
            ));
            let cd_secs = poe2_merchant::remaining_cooldown_secs(&rl_path);
            if let Ok(mut snap) = web_snap.lock() {
                snap.league = league.clone();
                snap.ex_per_div = engine.price_book.ex_per_div;
                snap.chaos_per_div = engine.price_book.chaos_per_div;
                snap.price_items = engine.price_book.by_name.len();
                snap.prices_updated_at = engine.price_book.fetched_at;
                snap.prices_refreshing = is_refreshing;
                snap.available_leagues = available_leagues.clone();
                snap.hud_enabled = enabled;
                snap.hud_visible = hud_visible;
                snap.hud_pob2_upgrade_enabled = hud_pob2_upgrade_enabled;
                snap.poe_attached = last_seen_win;
                snap.current_zone = engine.state.current_zone.clone();
                snap.last_draw_ms = last_draw_ms;
                snap.floor_div = engine.settings.floor_value;
                snap.theme = engine.settings.theme.clone();
                snap.settings = engine.settings.clone();
                snap.diag_seq = diag_seq;
                snap.session_div_per_hr = engine.run_tracker.session_div_per_hr();
                snap.state = engine.state.clone();
                snap.history = engine.stash_history.clone();
                snap.trade2_cooldown_secs = cd_secs;
                if cd_secs == 0 {
                    if snap
                        .merchant_status
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains("cooling down"))
                    {
                        snap.merchant_status = None;
                    }
                    if snap
                        .craft_stash_status
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains("cooling down"))
                    {
                        snap.craft_stash_status = None;
                    }
                }
                snap.recent_runs = engine
                    .run_tracker
                    .session_runs
                    .iter()
                    .rev()
                    .take(50)
                    .cloned()
                    .collect();
            }
        }

        let pending_fast = pending_ctrl_c.is_some()
            || pending_craft_hud
                .as_ref()
                .is_some_and(|(_, _, _, _, s)| s.elapsed() < Duration::from_millis(250));
        let sleep_ms = if pending_fast {
            2
        } else if poe_in_front || pending_craft_hud.is_some() {
            8
        } else {
            50
        };
        std::thread::sleep(Duration::from_millis(sleep_ms));
    }
}

/// Format a Trade2 sync error calmly when GGG rate-limit cooldown / 429 is active so the
/// cached Craft Stash / Merchant sheet stays visible with a clear countdown notice instead of
/// a raw red error banner.
#[cfg(any(windows, test))]
fn format_trade2_sync_status_error(
    op_label: &str,
    err: &anyhow::Error,
    rl_path: &Path,
) -> String {
    let full = format!("{err:#}");
    let low = full.to_ascii_lowercase();
    let rem_cd = poe2_merchant::remaining_cooldown_secs(rl_path);
    let is_rate_limited = rem_cd > 0
        || low.contains("429")
        || low.contains("rate limited")
        || low.contains("rate-limit")
        || low.contains("cooldown")
        || low.contains("retry after")
        || low.contains("budget full");
    if is_rate_limited {
        let secs = if rem_cd > 0 { rem_cd } else { 60 };
        return format!(
            "Trade2 cooling down ({}) — showing cached sheet",
            poe2_merchant::format_cooldown_duration(secs)
        );
    }
    format!("{op_label}: {full}")
}

/// Select the next Merchant tab with pending `CUT`/`RAISE` price changes by tab name
/// (skipping finished/HOLD-only tabs so F6 never wastes presses or skips tabs after edits).
#[cfg(any(windows, test))]
fn next_pending_reprice_tab(
    sheet: &poe2_core::reprice::RepriceSheet,
    current_tab: Option<&str>,
) -> (Vec<String>, Option<(usize, String)>) {
    let all_tabs = poe2_core::reprice::ordered_tabs(sheet);
    let pending_tabs: Vec<String> = all_tabs
        .iter()
        .filter(|t| {
            let s = sheet.tab_summary(t);
            s.pending_cut + s.pending_raise > 0
        })
        .cloned()
        .collect();
    if pending_tabs.is_empty() {
        return (pending_tabs, None);
    }
    let next = match current_tab {
        None => Some((0, pending_tabs[0].clone())),
        Some(cur) => {
            if let Some(pos) = pending_tabs.iter().position(|t| t == cur) {
                if pos + 1 < pending_tabs.len() {
                    Some((pos + 1, pending_tabs[pos + 1].clone()))
                } else {
                    None
                }
            } else {
                // Current tab just became finished while open: jump straight to the next pending tab!
                Some((0, pending_tabs[0].clone()))
            }
        }
    };
    (pending_tabs, next)
}

fn load_craft_prices_cached<'a>(
    state_dir: &Path,
    league: &str,
    cache: &'a mut Option<(PathBuf, std::time::SystemTime, CraftPriceBook)>,
) -> Option<&'a CraftPriceBook> {
    let path = league_state_dir(state_dir, league).join("craft_prices.json");
    let mtime = std::fs::metadata(&path).ok()?.modified().ok()?;
    let needs_reload = match cache {
        Some((p, t, _)) => p != &path || *t != mtime,
        None => true,
    };
    if needs_reload {
        let book = CraftPriceBook::load_from_path(&path)?;
        tracing::info!(
            rules = book.rules.len(),
            path = %path.display(),
            "loaded local craft_prices.json"
        );
        *cache = Some((path, mtime, book));
    }
    cache.as_ref().map(|(_, _, b)| b)
}

fn load_market_comps_cached<'a>(
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    cache: &'a mut Option<(PathBuf, std::time::SystemTime, MarketCompBook)>,
) -> Option<&'a MarketCompBook> {
    let mut candidates = vec![
        league_state_dir(state_dir, league).join("market_comps.json"),
        state_dir.join("market_comps.json"),
        data_dir.join("market_comps.json"),
    ];
    if let Ok(env_p) = std::env::var("POE2_MARKET_COMPS")
        && !env_p.trim().is_empty()
    {
        candidates.insert(0, PathBuf::from(env_p.trim()));
    }
    let path = candidates.into_iter().find(|p| p.is_file())?;
    let mtime = std::fs::metadata(&path).ok()?.modified().ok()?;
    let needs_reload = match cache {
        Some((p, t, _)) => p != &path || *t != mtime,
        None => true,
    };
    if needs_reload {
        let book = MarketCompBook::load_from_path(&path)?;
        tracing::info!(
            listings = book.listings.len(),
            book_league = %book.league,
            path = %path.display(),
            "loaded local PoE2 1.0 market_comps.json"
        );
        *cache = Some((path, mtime, book));
    }
    cache
        .as_ref()
        .map(|(_, _, b)| b)
        .filter(|b| b.league.is_empty() || b.league.eq_ignore_ascii_case(league))
}

fn is_poe2_clipboard_item(raw: &str) -> bool {
    let trimmed = raw.trim_start_matches('\u{FEFF}').trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.contains("Item Class:") || parse_clipboard_item(trimmed).is_some()
}

fn fmt_hud_craft_val(val_d: f64, cpd: f64) -> String {
    if !val_d.is_finite() {
        return "—".to_string();
    }
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    if val_d.abs() < 0.85 {
        let c = val_d * eff_cpd;
        if c.abs() < 10.0 {
            format!("{c:.1}c")
        } else {
            format!("{c:.0}c")
        }
    } else if val_d.abs() >= 100.0 {
        format!("{val_d:.1}d")
    } else {
        format!("{val_d:.2}d")
    }
}

fn fmt_hud_craft_delta(delta_d: f64, cpd: f64) -> String {
    if !delta_d.is_finite() {
        return "—".to_string();
    }
    if delta_d.abs() < 1e-4 {
        return "+0c".to_string();
    }
    let sign = if delta_d >= 0.0 { "+" } else { "-" };
    format!("{sign}{}", fmt_hud_craft_val(delta_d.abs(), cpd))
}

fn fmt_hud_compact_odds_val(val_d: f64, cpd: f64) -> String {
    if !val_d.is_finite() {
        return "—".to_string();
    }
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    let abs_d = val_d.abs();
    if abs_d < 0.85 {
        format!("{:.0}c", (val_d * eff_cpd).round())
    } else if abs_d >= 10.0 {
        format!("{:.0}d", val_d.round())
    } else {
        format!("{val_d:.1}d")
    }
}

/// Build a compact HIT / MISS odds line (e.g. `"52% HIT -> 50d · 48% MISS -> 16d"`) and exact
/// GPUI-parity `is_high_variance` flag (`hit_prob < 35%` or steep downside tail where miss drops
/// below 55% of current item value with `miss_prob >= 20%`) from `build_outcome_branches`.
fn build_hit_miss_line_and_variance(
    mv: &poe2_craft_solver::RankedMove,
    current_value_d: f64,
    cpd: f64,
) -> (Option<String>, bool) {
    if mv.kind.eq_ignore_ascii_case("stop") || mv.action == "STOP" {
        return (None, false);
    }
    let branches = poe2_merchant::build_outcome_branches(mv, current_value_d);
    if branches.len() < 2 {
        return (None, false);
    }
    let hit_prob: f64 = branches.iter().filter(|b| b.is_hit).map(|b| b.prob).sum();
    let miss_prob: f64 = branches.iter().filter(|b| !b.is_hit).map(|b| b.prob).sum();
    if hit_prob > 0.005 && miss_prob > 0.005 {
        let hit_ev: f64 = branches
            .iter()
            .filter(|b| b.is_hit)
            .map(|b| b.prob * b.ev_d)
            .sum::<f64>()
            / hit_prob;
        let miss_ev: f64 = branches
            .iter()
            .filter(|b| !b.is_hit)
            .map(|b| b.prob * b.ev_d)
            .sum::<f64>()
            / miss_prob;
        let hit_pct = (hit_prob * 100.0).round().clamp(1.0, 99.0) as i32;
        let miss_pct = 100 - hit_pct;
        let steep_downside = miss_prob >= 0.20
            && current_value_d >= 0.50
            && miss_ev < current_value_d * 0.55;
        let is_high_variance = hit_prob < 0.35 || steep_downside;
        return (
            Some(format!(
                "{hit_pct}% HIT -> {} · {miss_pct}% MISS -> {}",
                fmt_hud_compact_odds_val(hit_ev, cpd),
                fmt_hud_compact_odds_val(miss_ev, cpd)
            )),
            is_high_variance,
        );
    }
    // All branches beat as-is: split on move EV to still surface upside vs floor odds
    let high_prob: f64 = branches
        .iter()
        .filter(|b| b.ev_d >= mv.ev_d - 0.05)
        .map(|b| b.prob)
        .sum();
    let low_prob: f64 = branches
        .iter()
        .filter(|b| b.ev_d < mv.ev_d - 0.05)
        .map(|b| b.prob)
        .sum();
    if high_prob > 0.005 && low_prob > 0.005 {
        let high_ev: f64 = branches
            .iter()
            .filter(|b| b.ev_d >= mv.ev_d - 0.05)
            .map(|b| b.prob * b.ev_d)
            .sum::<f64>()
            / high_prob;
        let low_ev: f64 = branches
            .iter()
            .filter(|b| b.ev_d < mv.ev_d - 0.05)
            .map(|b| b.prob * b.ev_d)
            .sum::<f64>()
            / low_prob;
        let hi_pct = (high_prob * 100.0).round().clamp(1.0, 99.0) as i32;
        let lo_pct = 100 - hi_pct;
        return (
            Some(format!(
                "{hi_pct}% HIT -> {} · {lo_pct}% FLOOR -> {}",
                fmt_hud_compact_odds_val(high_ev, cpd),
                fmt_hud_compact_odds_val(low_ev, cpd)
            )),
            high_prob < 0.35,
        );
    }
    (None, false)
}

#[derive(Debug, Clone, Default)]
struct CraftHudMarketMeta {
    valuation_source: String,
    surface_age_secs: Option<u64>,
    live_comps_count: usize,
    live_comps_min_d: Option<f64>,
    live_comps_max_d: Option<f64>,
}

#[cfg(test)]
fn build_craft_solver_hud_card(
    report: &SolveReport,
    cpd: f64,
    anchor_x: i32,
    anchor_y: i32,
) -> poe2_core::models::HudUpgradeCard {
    build_craft_solver_hud_card_with_meta(report, None, cpd, anchor_x, anchor_y)
}

fn build_craft_solver_hud_card_with_meta(
    report: &SolveReport,
    market_meta: Option<&CraftHudMarketMeta>,
    cpd: f64,
    anchor_x: i32,
    anchor_y: i32,
) -> poe2_core::models::HudUpgradeCard {
    let top = report.ranked_lines.first();
    let is_stop = top.is_none_or(|m| m.kind.eq_ignore_ascii_case("stop") || m.action == "STOP");
    let lock_reason = report
        .lock_reason
        .clone()
        .or_else(|| report.corrupted.then(|| "CORRUPTED".to_string()));
    let rarity = if report.rarity.is_empty() {
        "Rare".to_string()
    } else {
        report.rarity.clone()
    };
    let val_str = fmt_hud_craft_val(report.current_value_d, cpd);
    let q30_str = fmt_hud_craft_val(report.current_floor_q30_d, cpd);

    let slot_hdr = if let Some(ref reason) = lock_reason {
        format!("{} · {reason} · LOCKED", report.slot_key)
    } else if is_stop && report.vendor_for_gold {
        format!("{} · VENDOR", report.slot_key)
    } else if is_stop {
        format!("{} · SELL AS-IS", report.slot_key)
    } else {
        format!("{} · CRAFT #1", report.slot_key)
    };

    let item_title = if report.item_name.is_empty() {
        report.base_type.clone()
    } else {
        report.item_name.clone()
    };

    let subtitle_rhs = if let Some(m) = top
        && !is_stop
    {
        let mut parts: Vec<String> = Vec::new();
        if !m.target_mod_text.is_empty() {
            let short_mod: String = m.target_mod_text.chars().take(36).collect();
            parts.push(format!("Click: {short_mod}"));
        }
        if !m.next_step_short.is_empty() {
            parts.push(format!("Next: {}", m.next_step_short));
        }
        if parts.is_empty() {
            format!("{} · i{} · {}", report.base_type, report.ilvl, report.slots)
        } else {
            parts.join(" · ")
        }
    } else {
        format!("{} · i{} · {}", report.base_type, report.ilvl, report.slots)
    };

    let (headline, detail) = if let Some(m) = top
        && !is_stop
    {
        let h = format!(
            "FLIP: #1 {} · EV {} ({} net)",
            m.short_name,
            fmt_hud_craft_val(m.ev_d, cpd),
            fmt_hud_craft_delta(m.gain_d, cpd)
        );
        let d = format!(
            "EV {} · Net {} · Cost {} · Sell {} · q30 {}",
            fmt_hud_craft_val(m.ev_d, cpd),
            fmt_hud_craft_delta(m.gain_d, cpd),
            fmt_hud_craft_val(m.cost_d, cpd),
            val_str,
            q30_str
        );
        (h, d)
    } else if report.vendor_for_gold {
        let h = format!("VENDOR FOR GOLD (< 2c) · {val_str}");
        let d = format!(
            "Sell {val_str} · Floor q30 {q30_str} · {} · i{}",
            report.slots, report.ilvl
        );
        (h, d)
    } else {
        let h = if let Some(ref skip) = report.min_net_skipped {
            format!("LIST: SELL AS-IS · {val_str} ({})", skip.hud_note)
        } else {
            format!("LIST: SELL AS-IS · {val_str} (q30 {q30_str})")
        };
        let d = format!(
            "Sell {val_str} · Floor q30 {q30_str} · Median {} · {}",
            fmt_hud_craft_val(report.current_median_q50_d, cpd),
            report.slots
        );
        (h, d)
    };

    let mut extra_lines: Vec<String> = Vec::new();
    if let Some(m2) = report.ranked_lines.get(1)
        && top.is_none_or(|m1| m2.short_name != m1.short_name)
    {
        extra_lines.push(format!(
            "#2 {} · EV {} ({} net, cost {})",
            m2.short_name,
            fmt_hud_craft_val(m2.ev_d, cpd),
            fmt_hud_craft_delta(m2.gain_d, cpd),
            fmt_hud_craft_val(m2.cost_d, cpd)
        ));
    }
    if let Some(w) = report.warnings.first() {
        let short_w: String = w.chars().take(72).collect();
        extra_lines.push(short_w);
    }

    // P0-1: AS-IS / LIST pill MUST ALWAYS reflect `report.current_value_d` (NEVER post-craft `top.ev_d`!)
    let list_price = poe2_merchant::format_listable_price(report.current_value_d, cpd);
    let list_is_div = list_price.ends_with('d');

    // P0-3: Multi-omen icon stack (all stacked omens + Forgemarks/Lords/Fluxes/stripped 2x)
    let (omen_icon_names, currency_icon_name) = if let Some(m) = top {
        poe2_core::icons::resolve_move_icon_stack(&m.action, &m.short_name, &m.kind)
    } else {
        (Vec::new(), Some("Divine Orb".to_string()))
    };
    let omen_icon_name = omen_icon_names.first().cloned();
    let move_name = top
        .map(|m| m.short_name.replace("2x ", "2× "))
        .unwrap_or_else(|| "Sell As-Is".to_string());
    let min_net_note = report.min_net_skipped.as_ref().map(|s| s.note.clone());
    let move_subline = if let Some(ref skip) = report.min_net_skipped {
        Some(skip.hud_note.clone())
    } else {
        top.and_then(|m| {
            if matches!(
                m.kind.as_str(),
                "ESSENCE_DESEC_CYCLE_P" | "ESSENCE_DESEC_CYCLE_S"
            ) {
                let slots_1b = poe2_craft_solver::format_target_slot_1based(&m.target_slot_id);
                let cyc_note = m
                    .action
                    .rfind("(~")
                    .and_then(|pos| m.action[pos + 1..].strip_suffix(')'))
                    .unwrap_or("Free Omen of Light Loop");
                if !slots_1b.is_empty() {
                    return Some(format!("{slots_1b} · {cyc_note}"));
                }
                return Some(cyc_note.to_string());
            }
            if matches!(m.kind.as_str(), "HIDE_2X_P" | "HIDE_2X_S") {
                let slots_1b = poe2_craft_solver::format_target_slot_1based(&m.target_slot_id);
                if !slots_1b.is_empty() {
                    return Some(format!("{slots_1b} · Reveal After Both"));
                }
                return Some("Stack 2 Veils · Reveal After Both".to_string());
            }
            if m.kind == "UNVEIL_FM" {
                let slots_1b = poe2_craft_solver::format_target_slot_1based(&m.target_slot_id);
                if !slots_1b.is_empty() {
                    return Some(format!("{slots_1b} · Locks Fractured"));
                }
            }
            if matches!(m.kind.as_str(), "CATALYSE_P" | "CATALYSE_S")
                && let Some(cat_full) =
                    poe2_craft_solver::parser::extract_catalyst_name_from_action(&m.action)
            {
                return Some(format!("Apply 20× {cat_full} -> Omen + Exalt"));
            }
            None
        })
    };

    // P1-1: Compute exact Abyssal Echoes YES/NO callout when both UNVEIL_ECHO and UNVEIL_NO_ECHO exist
    let (echo_callout, echo_recommended) = if report.min_net_skipped.is_some() {
        (None, None)
    } else {
        let m_echo = report.ranked_lines.iter().find(|m| m.kind == "UNVEIL_ECHO");
        let m_no = report.ranked_lines.iter().find(|m| m.kind == "UNVEIL_NO_ECHO");
        if let (Some(me), Some(mn)) = (m_echo, m_no) {
            let delta = me.ev_d - mn.ev_d;
            if delta > 1e-4 {
                (
                    Some(format!(
                        "ECHO BEFORE WELL: YES ({})",
                        fmt_hud_craft_delta(delta, cpd)
                    )),
                    Some(true),
                )
            } else {
                (
                    Some(format!("ECHO: NO ({})", fmt_hud_craft_delta(delta, cpd))),
                    Some(false),
                )
            }
        } else {
            (None, None)
        }
    };
    let net_d = top.map(|m| m.gain_d).unwrap_or(0.0);
    let ev_d = top.map(|m| m.ev_d).unwrap_or(report.current_value_d);
    let cost_d = top.map(|m| m.cost_d).unwrap_or(0.0);
    let net_str = fmt_hud_craft_delta(net_d, cpd);
    let ev_str = fmt_hud_craft_val(ev_d, cpd);
    let cost_str = fmt_hud_craft_val(cost_d, cpd);

    let min_buy_profit = report
        .min_net_skipped
        .as_ref()
        .map(|s| s.min_net_div.max(2.0))
        .unwrap_or(2.0);
    let (listed_ask_div, snipe_badge, snipe_tier) = if let Some(ask_d) = report.listed_ask_div {
        let profit = ev_d - ask_d;
        let ask_lbl = report
            .listed_ask_label
            .clone()
            .unwrap_or_else(|| fmt_hud_craft_val(ask_d, cpd));
        let (badge, tier) = if profit >= min_buy_profit {
            (format!("BUY +{profit:.1}d (Ask {ask_lbl})"), 1i8)
        } else if profit >= 0.0 {
            (format!("EVEN +{profit:.1}d (Ask {ask_lbl})"), 0i8)
        } else {
            (format!("PASS {profit:+.1}d (Ask {ask_lbl})"), -1i8)
        };
        (Some(ask_d), Some(badge), Some(tier))
    } else {
        (None, None, None)
    };

    let p_filled = report
        .visual_slots
        .prefixes
        .iter()
        .filter(|s| !s.empty)
        .count() as u8;
    let p_max = report.visual_slots.prefixes.len().clamp(1, 3) as u8;
    let s_filled = report
        .visual_slots
        .suffixes
        .iter()
        .filter(|s| !s.empty)
        .count() as u8;
    let s_max = report.visual_slots.suffixes.len().clamp(1, 3) as u8;

    let (target_is_prefix, target_is_fill) = if let Some(m) = top {
        let is_fill = m.target_mode == "add" || m.target_mode == "fill";
        let side = if m.target_slot_id.starts_with('P') || m.target_slot_id.starts_with('p') {
            Some(true)
        } else if m.target_slot_id.starts_with('S') || m.target_slot_id.starts_with('s') {
            Some(false)
        } else {
            None
        };
        (side, is_fill)
    } else {
        (None, false)
    };

    let comp_confidence = match report.comp_confidence {
        poe2_craft_solver::CompConfidence::High => "HIGH",
        poe2_craft_solver::CompConfidence::Medium => "MED",
        poe2_craft_solver::CompConfidence::Low => "LOW",
    }
    .to_string();

    let mut runner_ups: Vec<&poe2_craft_solver::RankedMove> = Vec::with_capacity(2);
    for mv in report.ranked_lines.iter().skip(1) {
        if top.is_some_and(|m1| mv.short_name == m1.short_name) {
            continue;
        }
        if runner_ups.iter().any(|prev| prev.short_name == mv.short_name) {
            continue;
        }
        runner_ups.push(mv);
        if runner_ups.len() >= 2 {
            break;
        }
    }
    let fmt_runner = |m: &poe2_craft_solver::RankedMove| -> (String, Option<String>, String, bool) {
        let (r_omen, r_curr) =
            poe2_core::icons::resolve_move_icon_names(&m.action, &m.short_name, &m.kind);
        let r_icon = r_curr.or(r_omen);
        let r_is_stop = m.kind.eq_ignore_ascii_case("stop") || m.action == "STOP";
        let r_val = if r_is_stop {
            poe2_merchant::format_listable_price(m.ev_d, cpd)
        } else {
            fmt_hud_craft_delta(m.gain_d, cpd)
        };
        let r_div = r_val.ends_with('d');
        (m.short_name.clone(), r_icon, r_val, r_div)
    };
    let (runner_up_name, runner_up_icon_name, runner_up_net, runner_up_is_div) =
        if let Some(m2) = runner_ups.first() {
            let (nm, ic, net, is_d) = fmt_runner(m2);
            (Some(nm), ic, Some(net), is_d)
        } else {
            (None, None, None, false)
        };
    let (runner_up2_name, runner_up2_icon_name, runner_up2_net) =
        if let Some(m3) = runner_ups.get(1) {
            let (nm, ic, net, _) = fmt_runner(m3);
            (Some(nm), ic, Some(net))
        } else {
            (None, None, None)
        };

    let (hit_miss_line, is_high_variance) = if !is_stop {
        top.map(|m| build_hit_miss_line_and_variance(m, report.current_value_d, cpd))
            .unwrap_or((None, false))
    } else {
        (None, false)
    };
    let cliff_tip = if report.current_value_d >= 3.0 || ev_d >= 5.0 {
        poe2_core::models::detect_es_cliff_tip(
            report.projected_es_greater,
            report.projected_es_perfect,
            report.quality,
            report.corrupted,
        )
    } else {
        None
    };
    let is_jackpot = poe2_core::models::is_jackpot_craft(report.current_value_d, ev_d);

    let target_mod_text = if let Some(m) = top
        && !is_stop
        && !m.target_mod_text.is_empty()
    {
        m.target_mod_text.chars().take(42).collect()
    } else {
        String::new()
    };

    let build_mod_row = |slot_tag: String,
                         is_prefix: bool,
                         slot: &poe2_craft_solver::VisualModSlot|
     -> poe2_core::models::HudCraftModRow {
        let is_rand_side = !is_stop
            && top.is_some_and(|m| {
                (is_prefix && m.target_slot_id.eq_ignore_ascii_case("RAND_P"))
                    || (!is_prefix && m.target_slot_id.eq_ignore_ascii_case("RAND_S"))
            });
        let is_random_candidate = is_rand_side && !slot.empty && !slot.fractured;
        let is_target = !is_stop
            && !is_rand_side
            && top.is_some_and(|m| {
                if !m.target_slot_id.is_empty() {
                    return poe2_craft_solver::slot_id_matches_target(&m.target_slot_id, &slot.id);
                }
                if m.target_mode == "unveil" {
                    return slot.veiled;
                }
                if !slot.empty && !m.target_mod_text.is_empty() {
                    return slot.text.eq_ignore_ascii_case(&m.target_mod_text);
                }
                false
            });
        let is_unveil = is_target && top.is_some_and(|m| m.target_mode == "unveil");
        let is_fill = is_target && !is_unveil && slot.empty;
        let text = if slot.empty {
            if is_prefix {
                "Open Prefix".to_string()
            } else {
                "Open Suffix".to_string()
            }
        } else {
            abbreviate_hud_mod_text(&slot.text)
        };
        poe2_core::models::HudCraftModRow {
            slot_tag,
            is_prefix,
            text,
            tier: if slot.empty { String::new() } else { slot.tier.clone() },
            empty: slot.empty,
            fractured: slot.fractured,
            desecrated: slot.desecrated,
            crafted: slot.crafted,
            is_target,
            is_fill,
            is_unveil,
            is_random_candidate,
        }
    };

    // P1-3: Normal bases render compact single-column pedestal (0 mod rows); Magic renders 1P / 1S only.
    let mut mod_rows: Vec<poe2_core::models::HudCraftModRow> = Vec::with_capacity(6);
    if !rarity.eq_ignore_ascii_case("normal") {
        let cap = if rarity.eq_ignore_ascii_case("magic") {
            1
        } else {
            3
        };
        for (idx, slot) in report.visual_slots.prefixes.iter().take(cap).enumerate() {
            mod_rows.push(build_mod_row(format!("P{}", idx + 1), true, slot));
        }
        for (idx, slot) in report.visual_slots.suffixes.iter().take(cap).enumerate() {
            mod_rows.push(build_mod_row(format!("S{}", idx + 1), false, slot));
        }
    }

    let warning_short = if let Some(ref reason) = lock_reason {
        Some(format!("{reason} · LOCKED"))
    } else if report.warnings.iter().any(|w| w.contains("DO NOT Omen of Whittling")) {
        Some("DO NOT Whittle (Horror i1)".to_string())
    } else {
        report
            .warnings
            .iter()
            .find(|w| w.contains("DO NOT"))
            .map(|w| w.chars().take(34).collect())
    };

    // P0-4: Honest market confidence & live surface staleness metadata
    let (valuation_source, surface_age_secs, live_comps_count, live_comps_min_d, live_comps_max_d) =
        if let Some(mm) = market_meta {
            let src = if mm.valuation_source.is_empty() {
                if report.engine.contains("Live Trade2 Surface") {
                    "LiveSurface".to_string()
                } else {
                    "GbdtFallback".to_string()
                }
            } else {
                mm.valuation_source.clone()
            };
            (
                src,
                mm.surface_age_secs,
                mm.live_comps_count,
                mm.live_comps_min_d,
                mm.live_comps_max_d,
            )
        } else if report.engine.contains("Live Trade2 Surface") {
            ("LiveSurface".to_string(), None, report.local_k_comps as usize, None, None)
        } else {
            ("GbdtFallback".to_string(), None, 0, None, None)
        };

    let unveil_picks: Vec<String> = top
        .map(|m| {
            m.unveil_picks
                .iter()
                .map(|p| format!("{} ({})", p.label, fmt_hud_craft_val(p.ev_d, cpd)))
                .collect()
        })
        .unwrap_or_default();
    let unveil_pick_hint = top.and_then(|m| m.unveil_pick_hint.clone());

    let craft_hud = poe2_core::models::HudCraftCard {
        item_name: item_title.clone(),
        base_type: report.base_type.clone(),
        slot_key: report.slot_key.clone(),
        p_filled,
        p_max,
        s_filled,
        s_max,
        target_is_prefix,
        target_is_fill,
        target_mod_text,
        comp_confidence,
        local_k_comps: report.local_k_comps,
        omen_icon_name,
        omen_icon_names,
        currency_icon_name,
        move_name,
        move_subline,
        net_is_div: net_str.ends_with('d'),
        net_positive: net_d >= 0.0,
        net_str,
        ev_is_div: ev_str.ends_with('d'),
        ev_str,
        cost_is_div: cost_str.ends_with('d'),
        cost_str,
        list_price,
        list_is_div,
        is_stop,
        vendor_for_gold: report.vendor_for_gold,
        runner_up_name,
        runner_up_icon_name,
        runner_up_net,
        runner_up_is_div,
        runner_up2_name,
        runner_up2_icon_name,
        runner_up2_net,
        mod_rows,
        warning_short,
        hit_miss_line,
        is_high_variance,
        cliff_tip,
        is_jackpot,
        valuation_source,
        surface_age_secs,
        live_comps_count,
        live_comps_min_d,
        live_comps_max_d,
        lock_reason,
        rarity,
        echo_callout,
        echo_recommended,
        unveil_picks,
        unveil_pick_hint,
        listed_ask_div,
        snipe_badge,
        snipe_tier,
        min_net_note,
    };

    poe2_core::models::HudUpgradeCard {
        anchor_x,
        anchor_y,
        verdict: poe2_core::models::UpgradeVerdict::PriceCheck,
        slot: slot_hdr,
        item_title,
        build_name: subtitle_rhs,
        dps_pct: 0.0,
        ehp_pct: 0.0,
        life_delta: 0.0,
        es_delta: 0.0,
        spirit_delta: 0.0,
        red_flags: extra_lines,
        elapsed_ms: report.elapsed_ms.round().max(0.0) as u64,
        price_headline: Some(headline),
        price_detail: Some(detail),
        craft_hud: Some(craft_hud),
    }
}

/// Abbreviate verbose PoE2 modifier lines cleanly so the 28-char Direct2D HUD affix column
/// never clips distinct mods ambiguously (e.g. Minion Crit Chance vs Minion Crit Damage Bonus).
pub(crate) fn abbreviate_hud_mod_text(raw: &str) -> String {
    let trimmed = raw.trim();
    let low = trimmed.to_ascii_lowercase();
    if low.starts_with("minions ") {
        let num = trimmed
            .split(|c: char| !c.is_ascii_digit() && c != '.' && c != '+')
            .find(|tok| tok.chars().any(|c| c.is_ascii_digit()))
            .unwrap_or("")
            .trim_start_matches('+');
        if !num.is_empty() {
            if low.contains("critical hit chance") || low.contains("critical strike chance") {
                return format!("Minions +{num}% Crit Chance");
            }
            if low.contains("critical damage bonus") || low.contains("critical strike multiplier") {
                return format!("Minions +{num}% Crit Dmg");
            }
            if low.contains("attack and cast speed") {
                return format!("Minions +{num}% Atk/Cast Spd");
            }
            if low.contains("maximum life") && low.contains("energy shield") {
                return format!("Minions +{num}% Life as ES");
            }
            if low.contains("maximum life") {
                return format!("Minions +{num}% Max Life");
            }
            if low.contains("all elemental resistances") {
                return format!("Minions +{num}% All Ele Res");
            }
            if low.contains("increased damage") && low.contains("recently") {
                return format!("Minions +{num}% Dmg (Hit)");
            }
            if low.contains("increased damage") {
                return format!("Minions +{num}% Damage");
            }
        }
    }
    let mut s = trimmed.to_string();
    for (from, to) in [
        ("increased Rarity of Items found", "Rarity"),
        ("increased Movement Speed", "Move Speed"),
        ("increased effect of Socketed Augment Items", "Augment Eff"),
        ("increased effect of Socketed Augments", "Augment Eff"),
        ("increased Reservation Efficiency of Skills", "Res Efficiency"),
        ("to Maximum Quality", "Max Quality"),
        ("to Level of all Minion Skills", "Minion Skills"),
        ("to Level of all Spell Skills", "Spell Skills"),
        ("to Level of all Melee Skills", "Melee Skills"),
        ("to Level of all Projectile Skills", "Proj Skills"),
        ("to Level of all Attack Skills", "Attack Skills"),
        ("to maximum Energy Shield", "Max ES"),
        ("increased Energy Shield", "Inc ES"),
        ("to maximum Life", "Max Life"),
        ("to maximum Mana", "Max Mana"),
        ("to Fire Resistance", "Fire Res"),
        ("to Cold Resistance", "Cold Res"),
        ("to Lightning Resistance", "Light Res"),
        ("to Chaos Resistance", "Chaos Res"),
        ("to all Elemental Resistances", "All Ele Res"),
        ("to Evasion Rating", "Evasion"),
        ("increased Cast Speed", "Cast Speed"),
        ("increased Attack Speed", "Attack Speed"),
    ] {
        if s.contains(from) {
            s = s.replace(from, to);
        }
    }
    s.chars().take(28).collect()
}

/// Compute the fast center modal crop rectangle where PoE2 renders the Well of Souls / Reforging
/// Bench reveal modal (`<= 960x960`, strictly under the 980x980 vision budget).
fn center_unveil_crop_box(client: poe2_core::models::PixelBox) -> poe2_core::models::PixelBox {
    let min_w = 480.min(client.width).max(1);
    let min_h = 480.min(client.height).max(1);
    let max_w = 960.min(client.width).max(min_w);
    let max_h = 960.min(client.height).max(min_h);
    let crop_w = ((client.width as f64 * 0.48).round() as i32).clamp(min_w, max_w);
    let crop_h = ((client.height as f64 * 0.75).round() as i32).clamp(min_h, max_h);
    let x = client.x + (client.width - crop_w) / 2;
    let y = client.y + (((client.height - crop_h) as f64) * 0.48).round() as i32;
    poe2_core::models::PixelBox {
        x,
        y,
        width: crop_w,
        height: crop_h,
    }
}

/// Capture ONLY the fast center modal crop (`<= 960x960`), run positioned WinRT OCR, and build a
/// top-to-bottom ordered [`HudUnveilCard`]. Invoked strictly on manual `Ctrl+C` (veiled items) or `F8`.
#[allow(clippy::too_many_arguments)]
fn capture_and_build_unveil_card(
    client_box: poe2_core::models::PixelBox,
    item_text: &str,
    capturer: &mut poe2_win::capture::win::GdiCapturer,
    ocr: &WinRtOcr,
    hud: Option<&poe2_win::overlay::win::CompositionHud>,
    hud_visible: bool,
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    price_book: &poe2_core::market::PriceBook,
    gbdt_bank_cache: &mut Option<(PathBuf, std::time::SystemTime, GbdtBank)>,
    poe2db_cache: &mut Option<(PathBuf, std::time::SystemTime, Poe2Db)>,
    unveil_surface_cache: &mut std::collections::HashMap<
        PathBuf,
        (
            std::time::SystemTime,
            poe2_merchant::live_surface::LiveSurfaceValuator,
        ),
    >,
    t0: Instant,
) -> Option<poe2_core::models::HudUnveilCard> {
    let crop_box = center_unveil_crop_box(client_box);
    if hud_visible
        && let Some(h) = hud
    {
        h.set_capture_visible(false);
        std::thread::sleep(Duration::from_millis(20));
    }
    let captured = capturer.capture(crop_box);
    if hud_visible
        && let Some(h) = hud
    {
        h.set_capture_visible(true);
    }
    let frame = match captured {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!(error = %e, "unveil center-crop capture failed");
            return None;
        }
    };
    scan_frame_and_build_unveil_card(
        frame,
        item_text,
        ocr,
        state_dir,
        data_dir,
        league,
        price_book,
        gbdt_bank_cache,
        poe2db_cache,
        unveil_surface_cache,
        t0,
    )
}

/// Run positioned WinRT OCR on a captured center modal frame, extract the 2–3 unveil/forgemark
/// choices, evaluate them through the active valuator (LiveSurface / GBDT) + `poe2db` tier lookup +
/// exact best-of-3 Echoes reroll EV, and build a top-to-bottom ordered [`HudUnveilCard`].
#[allow(clippy::too_many_arguments)]
fn scan_frame_and_build_unveil_card(
    frame: &poe2_cv::ImageBgr,
    item_text: &str,
    ocr: &WinRtOcr,
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    price_book: &poe2_core::market::PriceBook,
    gbdt_bank_cache: &mut Option<(PathBuf, std::time::SystemTime, GbdtBank)>,
    poe2db_cache: &mut Option<(PathBuf, std::time::SystemTime, Poe2Db)>,
    unveil_surface_cache: &mut std::collections::HashMap<
        PathBuf,
        (
            std::time::SystemTime,
            poe2_merchant::live_surface::LiveSurfaceValuator,
        ),
    >,
    t0: Instant,
) -> Option<poe2_core::models::HudUnveilCard> {
    let raw_lines = ocr.recognize_positioned_lines(frame).ok()?;
    let positioned: Vec<poe2_craft_solver::OcrTextLine> = raw_lines
        .iter()
        .map(|l| poe2_craft_solver::OcrTextLine {
            text: l.text.clone(),
            x: l.x,
            y: l.y,
            w: l.w,
            h: l.h,
        })
        .collect();
    let plain: Vec<String> = raw_lines.into_iter().map(|l| l.text).collect();

    let choices = poe2_craft_solver::parse_well_of_souls_ocr_positioned(
        &positioned,
        frame.width as f32,
        frame.height as f32,
    )
    .or_else(|| poe2_craft_solver::parse_well_of_souls_ocr(&plain))?;

    let detected_modal = poe2_craft_solver::detect_reveal_modal_kind(&plain);
    let gbdt = load_gbdt_bank_cached(state_dir, data_dir, league, gbdt_bank_cache);
    let poe2db = load_poe2db_cached(state_dir, data_dir, league, poe2db_cache);
    let empty_db = Poe2Db::empty();
    let db_ref = poe2db.unwrap_or(&empty_db);
    let sprices = craft_lab_worker::solver_prices_from_book(price_book);
    let cpd = sprices.cpd.max(1.0);
    let league_dir = league_state_dir(state_dir, league);

    let surface_val: Option<&dyn poe2_craft_solver::LeafValuator> =
        poe2_craft_solver::parse_poe2_item(item_text, db_ref)
            .ok()
            .and_then(|parsed| {
                let (_, meta) = poe2_craft_solver::state_from_parsed(&parsed);
                let sp = poe2_merchant::live_surface_path(&league_dir, &parsed.slot_key);
                let val = craft_lab_worker::load_live_surface_valuator_cached(
                    &sp,
                    unveil_surface_cache,
                )?;
                if val.covers_item(&meta) {
                    Some(val as &dyn poe2_craft_solver::LeafValuator)
                } else {
                    None
                }
            });

    let mut urep = poe2_craft_solver::rank_unveil_choices_with_valuator(
        item_text,
        &choices,
        gbdt,
        surface_val,
        db_ref,
        &sprices,
    )
    .ok()?;

    // Keep HUD rows in exact top-to-bottom on-screen box order (#1, #2, #3 matching in-game boxes!)
    urep.choices.sort_by_key(|c| c.index);

    let modal_title = match detected_modal {
        poe2_craft_solver::RevealModalKind::ReforgingBench => "REFORGING BENCH",
        poe2_craft_solver::RevealModalKind::WellOfSouls => "WELL OF SOULS",
        poe2_craft_solver::RevealModalKind::Unknown => {
            if urep.is_forgemark_reveal {
                "REFORGING BENCH"
            } else {
                "WELL OF SOULS"
            }
        }
    }
    .to_string();

    let hud_choices: Vec<poe2_core::models::HudUnveilChoice> = urep
        .choices
        .into_iter()
        .map(|c| {
            let delta_label = if c.delta_vs_second_div >= 0.0 {
                format!("+{}", fmt_hud_craft_val(c.delta_vs_second_div, cpd))
            } else {
                format!("-{}", fmt_hud_craft_val(c.delta_vs_second_div.abs(), cpd))
            };
            poe2_core::models::HudUnveilChoice {
                box_index: c.index + 1,
                rank: c.rank,
                is_best: c.is_best,
                tier_label: c.tier_label,
                mod_side: c.mod_side,
                mod_text: c.mod_text,
                list_price: poe2_craft_solver::format_unveil_value_div(c.sell_div, cpd),
                sell_div: c.sell_div,
                mdp_ev_div: c.mdp_ev_div,
                delta_label,
                ev_div: c.ev_div,
            }
        })
        .collect();

    Some(poe2_core::models::HudUnveilCard {
        modal_title,
        item_name: urep.item_name,
        base_type: urep.base_type,
        slot_key: urep.slot_key,
        ilvl: urep.ilvl,
        reroll_ev_div: urep.reroll_ev_div,
        recommend_reroll: urep.recommend_reroll,
        verdict_banner: urep.verdict_banner,
        choices: hud_choices,
        elapsed_ms: t0.elapsed().as_millis() as u64,
    })
}

fn load_gbdt_bank_cached<'a>(
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    cache: &'a mut Option<(PathBuf, std::time::SystemTime, GbdtBank)>,
) -> Option<&'a GbdtBank> {
    let candidates = [
        league_state_dir(state_dir, league).join("eval_trees_1_0.bin"),
        state_dir.join("eval_trees_1_0.bin"),
        data_dir.join("eval_trees_1_0.bin"),
    ];
    let path = candidates.into_iter().find(|p| p.is_file())?;
    let mtime = std::fs::metadata(&path).ok()?.modified().ok()?;
    let needs_reload = match cache {
        Some((p, t, _)) => p != &path || *t != mtime,
        None => true,
    };
    if needs_reload {
        let bank = GbdtBank::load_from_file(&path).ok()?;
        tracing::info!(
            slots = bank.loaded_slot_count(),
            path = %path.display(),
            "loaded local PoE2 1.0 eval_trees_1_0.bin GBDT bank"
        );
        *cache = Some((path, mtime, bank));
    }
    cache.as_ref().map(|(_, _, b)| b)
}

fn load_poe2db_cached<'a>(
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    cache: &'a mut Option<(PathBuf, std::time::SystemTime, Poe2Db)>,
) -> Option<&'a Poe2Db> {
    let candidates = [
        league_state_dir(state_dir, league).join("poe2db_1_0.json"),
        state_dir.join("poe2db_1_0.json"),
        data_dir.join("poe2db_1_0.json"),
    ];
    let path = candidates.into_iter().find(|p| p.is_file())?;
    let mtime = std::fs::metadata(&path).ok()?.modified().ok()?;
    let needs_reload = match cache {
        Some((p, t, _)) => p != &path || *t != mtime,
        None => true,
    };
    if needs_reload {
        let db = Poe2Db::load_from_file(&path).ok()?;
        tracing::info!(
            slots = db.slot_count(),
            path = %path.display(),
            "loaded local PoE2 1.0 poe2db_1_0.json"
        );
        *cache = Some((path, mtime, db));
    }
    cache.as_ref().map(|(_, _, db)| db)
}

#[allow(clippy::too_many_arguments)]
fn build_instant_price_card(
    raw_text: &str,
    item: &poe2_core::rare::ClipboardItem,
    book: Option<&CraftPriceBook>,
    comps: Option<&MarketCompBook>,
    bank: Option<&GbdtBank>,
    poe2db: Option<&Poe2Db>,
    chaos_per_div: f64,
    anchor_x: i32,
    anchor_y: i32,
) -> Option<poe2_core::models::HudUpgradeCard> {
    let t0 = Instant::now();
    let title = if item.name.is_empty() {
        item.base_type.clone()
    } else {
        item.name.clone()
    };
    let rules: &[CraftPriceRule] = book.map(|b| b.rules.as_slice()).unwrap_or(&[]);
    let matched = evaluate_rare_price_unified(
        raw_text,
        item,
        rules,
        comps,
        bank,
        poe2db,
        chaos_per_div,
    );
    if let Some(m) = matched {
        return Some(poe2_core::models::HudUpgradeCard {
            anchor_x,
            anchor_y,
            verdict: poe2_core::models::UpgradeVerdict::PriceCheck,
            slot: m.features.slot,
            item_title: title,
            build_name: item.base_type.clone(),
            dps_pct: 0.0,
            ehp_pct: 0.0,
            life_delta: 0.0,
            es_delta: 0.0,
            spirit_delta: 0.0,
            red_flags: Vec::new(),
            elapsed_ms: t0.elapsed().as_millis() as u64,
            price_headline: Some(m.headline),
            price_detail: Some(m.detail),
            craft_hud: None,
        });
    }
    // For craftable gear slots with no rule or comp hit, still show parsed ES20 / Res / mod count if craft_prices.json exists
    let book = book?;
    let f = parse_item_features(item);
    let tracked = matches!(
        f.slot.as_str(),
        "Ring" | "Amulet" | "Belt" | "Boots" | "Focus" | "Body Armour" | "Helmet" | "Gloves"
    );
    if !tracked || book.rules.is_empty() {
        return None;
    }
    let summary = f.summary_line();
    Some(poe2_core::models::HudUpgradeCard {
        anchor_x,
        anchor_y,
        verdict: poe2_core::models::UpgradeVerdict::PriceCheck,
        slot: f.slot,
        item_title: title,
        build_name: item.base_type.clone(),
        dps_pct: 0.0,
        ehp_pct: 0.0,
        life_delta: 0.0,
        es_delta: 0.0,
        spirit_delta: 0.0,
        red_flags: Vec::new(),
        elapsed_ms: t0.elapsed().as_millis() as u64,
        price_headline: Some("BELOW GUIDE FLOOR (No rule match)".to_string()),
        price_detail: if summary.is_empty() { None } else { Some(summary) },
        craft_hud: None,
    })
}

/// Toggle `id` inside the per-league `reprice_sheet.json` `done_ids` array (and sync sidecar
/// `reprice_done.json` if present) atomically via `poe2_merchant`.
fn toggle_reprice_done_atomic(state_dir: &Path, league: &str, id: &str) -> Result<bool> {
    let sheet_path = poe2_merchant::reprice_sheet_path(state_dir, league);
    let added = poe2_merchant::toggle_sheet_done_atomic(&sheet_path, id)?;
    let done_path = poe2_merchant::reprice_done_path(state_dir, league);
    if done_path.is_file()
        && let Ok(mut done_state) = poe2_merchant::DoneState::load(&done_path)
    {
        let changed = if added {
            done_state.insert(id.to_string())
        } else {
            done_state.remove(id)
        };
        if changed {
            let _ = done_state.save_atomic(&done_path);
        }
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_reprice_done_persists_and_preserves_extra_fields() {
        let dir = std::env::temp_dir().join(format!(
            "poe2-ledger-test-reprice-done-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let lg_dir = league_state_dir(&dir, "Test League");
        std::fs::create_dir_all(&lg_dir).unwrap();
        let path = poe2_core::reprice::reprice_sheet_path(&dir, "Test League");
        std::fs::write(
            &path,
            r#"{"at_utc":"2026-12-18T00:00:00Z","extra_meta":42,"items":[],"done_ids":[]}"#,
        )
        .unwrap();

        assert!(toggle_reprice_done_atomic(&dir, "Test League", "item-abc").unwrap());
        let loaded = poe2_core::reprice::load_reprice_sheet(&dir, "Test League").unwrap();
        assert_eq!(loaded.done_ids, vec!["item-abc".to_string()]);
        let raw_after = std::fs::read_to_string(&path).unwrap();
        assert!(raw_after.contains("\"extra_meta\": 42"));

        assert!(!toggle_reprice_done_atomic(&dir, "Test League", "item-abc").unwrap());
        let loaded2 = poe2_core::reprice::load_reprice_sheet(&dir, "Test League").unwrap();
        assert!(loaded2.done_ids.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_data_dir_checks_catalog_json() {
        let dir = std::env::temp_dir().join(format!("poe2-hud-test-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(validate_data_dir(&dir).is_err());

        let cat = dir.join("catalog");
        std::fs::create_dir_all(&cat).unwrap();
        std::fs::write(cat.join("catalog.json"), "{}").unwrap();
        assert!(validate_data_dir(&dir).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotate_log_file_preserves_previous_run() {
        let dir = std::env::temp_dir().join(format!("poe2-ledger-test-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let log_path = dir.join("poe2-crafting-bench.log");
        let prev_path = dir.join("poe2-crafting-bench.prev.log");
        std::fs::write(&log_path, "run-1").unwrap();
        rotate_log_file(&dir);
        assert!(!log_path.exists());
        assert_eq!(std::fs::read_to_string(&prev_path).unwrap(), "run-1");

        std::fs::write(&log_path, "run-2").unwrap();
        rotate_log_file(&dir);
        assert_eq!(std::fs::read_to_string(&prev_path).unwrap(), "run-2");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_cached_leagues_parses_cached_body_and_picks_default() {
        let dir =
            std::env::temp_dir().join(format!("poe2-hud-test-leagues-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let cached = serde_json::json!({
            "fetched_at": "2026-01-01T00:00:00Z",
            "etag": null,
            "body": "[{\"name\":\"Standard\"},{\"name\":\"Hardcore\"},{\"name\":\"Dawn of the Hunt\"},{\"name\":\"HC Dawn of the Hunt\"}]"
        });
        std::fs::write(dir.join("leagues.json"), cached.to_string()).unwrap();

        let leagues = read_cached_leagues(&dir);
        assert_eq!(
            leagues,
            vec![
                "Standard",
                "Hardcore",
                "Dawn of the Hunt",
                "HC Dawn of the Hunt"
            ]
        );
        assert_eq!(
            pick_default_league(&leagues).as_deref(),
            Some("Dawn of the Hunt")
        );
        assert_eq!(
            pick_default_league(&["Standard".into(), "Hardcore".into()]).as_deref(),
            Some("Standard")
        );
        assert_eq!(
            pick_default_league(&[
                "Early Access".into(),
                "HC Early Access".into(),
                "Conquerors of Wraeclast".into(),
                "Standard".into(),
            ])
            .as_deref(),
            Some("Conquerors of Wraeclast")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_live_league_migrates_archived_league_and_preserves_active() {
        let live: Vec<String> = vec![
            "Conquerors of Wraeclast",
            "HC Conquerors of Wraeclast",
            "Standard",
            "Hardcore",
            "Early Access",
            "HC Early Access",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        // Archived 0.5.5 league auto-migrates to 1.0 challenge league
        assert_eq!(
            resolve_live_league("Forbidden Rites", &live, false).as_deref(),
            Some("Conquerors of Wraeclast")
        );
        // Archived HC league auto-migrates to live HC challenge league
        assert_eq!(
            resolve_live_league("HC Forbidden Rites", &live, false).as_deref(),
            Some("HC Conquerors of Wraeclast")
        );
        // Explicitly chosen active leagues are preserved
        assert_eq!(resolve_live_league("Standard", &live, false), None);
        assert_eq!(
            resolve_live_league("Conquerors of Wraeclast", &live, false),
            None
        );
        assert_eq!(resolve_live_league("Early Access", &live, false), None);
        // Auto-detect switches from Standard to current challenge league
        assert_eq!(
            resolve_live_league("Standard", &live, true).as_deref(),
            Some("Conquerors of Wraeclast")
        );
    }

    #[test]
    fn atomic_flag_guard_sets_target_value_on_drop() {
        let flag = Arc::new(AtomicBool::new(true));
        {
            let _g = AtomicFlagGuard {
                flag: Arc::clone(&flag),
                value_on_drop: false,
            };
            assert!(flag.load(Ordering::Acquire));
        }
        assert!(!flag.load(Ordering::Acquire));
    }

    #[test]
    fn build_craft_solver_hud_card_populates_odds_cliff_jackpot_and_runner_ups() {
        let m1 = poe2_craft_solver::RankedMove {
            action: "Omen of Dextral Annulment + Orb of Annulment".to_string(),
            short_name: "Dextral Annul".to_string(),
            kind: "ANNUL_S".to_string(),
            badge: "HIGH EV".to_string(),
            ev_d: 44.0,
            floor_ev_d: Some(38.0),
            cost_d: 1.5,
            gain_d: 14.5,
            exp_total_spend_d: Some(1.5),
            std_d: Some(12.0),
            target_slot_id: "S2".to_string(),
            target_mod_text: "Low Life Regen".to_string(),
            target_mode: "strip".to_string(),
            next_step_short: "Exalt Suffix".to_string(),
            outcomes: vec![
                poe2_craft_solver::ActionOutcome {
                    label: "Strips dead suffix".to_string(),
                    prob: 0.52,
                    es_proj: 396,
                    ev_from_here_d: 50.0,
                    next_best: "Exalt Suffix".to_string(),
                    next_steps: vec!["Exalt Suffix".to_string()],
                    removed_mod: None,
                    added_mod: None,
                },
                poe2_craft_solver::ActionOutcome {
                    label: "Strips T1 Res".to_string(),
                    prob: 0.48,
                    es_proj: 396,
                    ev_from_here_d: 16.0,
                    next_best: "STOP".to_string(),
                    next_steps: vec!["Sell As-Is".to_string()],
                    removed_mod: None,
                    added_mod: None,
                },
            ],
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        };
        let m2 = poe2_craft_solver::RankedMove {
            action: "Preserved Rib + Omen of Dextral Necromancy".to_string(),
            short_name: "Dextral Rib".to_string(),
            kind: "DESEC_S".to_string(),
            badge: "SAFE".to_string(),
            ev_d: 33.0,
            floor_ev_d: None,
            cost_d: 0.4,
            gain_d: 4.6,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: String::new(),
            target_mod_text: String::new(),
            target_mode: String::new(),
            next_step_short: String::new(),
            outcomes: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        };
        let m3 = poe2_craft_solver::RankedMove {
            action: "STOP".to_string(),
            short_name: "Sell As-Is".to_string(),
            kind: "STOP".to_string(),
            badge: "STOP".to_string(),
            ev_d: 28.0,
            floor_ev_d: None,
            cost_d: 0.0,
            gain_d: 0.0,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: String::new(),
            target_mod_text: String::new(),
            target_mode: String::new(),
            next_step_short: String::new(),
            outcomes: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        };
        let rep = SolveReport {
            engine: "Live Trade2 Surface".to_string(),
            item: "Dread Stride (Sekhema Sandals)".to_string(),
            item_name: "Dread Stride".to_string(),
            base_type: "Sekhema Sandals".to_string(),
            item_class: "Boots".to_string(),
            rarity: "Rare".to_string(),
            slot_key: "Boots (INT)".to_string(),
            slot_id: 0,
            ilvl: 82,
            quality: 20,
            sockets: 2,
            corrupted: false,
            lock_reason: None,
            slots: "3P / 2S".to_string(),
            visual_slots: Default::default(),
            chaos_per_div: 22.0,
            vendor_for_gold: false,
            projected_es_greater: 396,
            projected_es_perfect: 401,
            total_dps: 0.0,
            phys_dps: 0.0,
            ele_dps: 0.0,
            current_value_d: 28.0,
            current_floor_q30_d: 24.0,
            current_median_q50_d: 28.0,
            comp_confidence: poe2_craft_solver::CompConfidence::High,
            local_k_comps: 22,
            knn_median_div: Some(28.0),
            unk_poe2db_weights: 0,
            depth: 3,
            states_evaluated: 120,
            elapsed_ms: 8.5,
            warnings: Vec::new(),
            eval_attribution: Vec::new(),
            ranked_lines: vec![m1, m2, m3],
            mdp: None,
            listed_ask_div: None,
            listed_ask_label: None,
            min_net_skipped: None,
        };
        let card = build_craft_solver_hud_card(&rep, 22.0, 500, 500);
        let ch = card.craft_hud.expect("craft_hud present");
        // P0-1: AS-IS list_price MUST reflect current_value_d (28d), NEVER post-craft top.ev_d (44d)!
        assert_eq!(
            ch.list_price, "28d",
            "AS-IS list_price must reflect current_value_d (28d), not post-craft EV (44d)"
        );
        assert!(ch.is_jackpot, "top ev 44d >= 40d must trigger jackpot");
        assert_eq!(
            ch.hit_miss_line.as_deref(),
            Some("52% HIT -> 50d · 48% MISS -> 16d")
        );
        assert_eq!(
            ch.cliff_tip.as_deref(),
            Some("Q22% -> 403 ES (400+ cliff!)")
        );
        assert_eq!(ch.runner_up_name.as_deref(), Some("Dextral Rib"));
        assert_eq!(ch.runner_up2_name.as_deref(), Some("Sell As-Is"));
        assert!(ch.runner_up2_icon_name.is_some());
        assert_eq!(ch.runner_up2_net.as_deref(), Some("28d"));
    }

    #[test]
    fn build_craft_solver_hud_card_wave2c_2x_forgemark_echo_lock_and_stages() {
        let mk_slot = |id: &str, side: &str, num: u8, text: &str, empty: bool, veiled: bool, frac: bool| {
            poe2_craft_solver::VisualModSlot {
                id: id.into(),
                side: side.into(),
                slot_num: num,
                empty,
                text: text.into(),
                full_text: text.into(),
                tier: if empty { String::new() } else { "T3".into() },
                ilvl: 75,
                val: 0,
                status: if empty { "open" } else { "dead" }.into(),
                keep: false,
                fractured: frac,
                crafted: false,
                desecrated: veiled,
                veiled,
            }
        };
        let base_report = || SolveReport {
            engine: "Live Trade2 Surface".into(),
            item: "Test Item".into(),
            item_name: "Test Item".into(),
            base_type: "Sekhema Sandals".into(),
            item_class: "Boots".into(),
            rarity: "Rare".into(),
            slot_key: "Boots (INT)".into(),
            slot_id: 0,
            ilvl: 82,
            quality: 20,
            sockets: 2,
            corrupted: false,
            lock_reason: None,
            slots: "3P / 2S".into(),
            visual_slots: poe2_craft_solver::VisualSlots {
                prefixes: vec![
                    mk_slot("P0", "P", 1, "35% MS", false, false, false),
                    mk_slot("P1", "P", 2, "+12 Mana", false, false, false),
                    mk_slot("P2", "P", 3, "+8 Life", false, false, false),
                ],
                suffixes: vec![
                    mk_slot("S0", "S", 1, "+42% Fire Res", false, false, true),
                    mk_slot("S1", "S", 2, "+10 Stun", false, false, false),
                    mk_slot("S2", "S", 3, "Open Slot", true, false, false),
                ],
                max_p: 3,
                max_s: 3,
            },
            chaos_per_div: 22.0,
            vendor_for_gold: false,
            projected_es_greater: 300,
            projected_es_perfect: 310,
            total_dps: 0.0,
            phys_dps: 0.0,
            ele_dps: 0.0,
            current_value_d: 10.0,
            current_floor_q30_d: 8.0,
            current_median_q50_d: 10.0,
            comp_confidence: poe2_craft_solver::CompConfidence::High,
            local_k_comps: 10,
            knn_median_div: Some(10.0),
            unk_poe2db_weights: 0,
            depth: 3,
            states_evaluated: 50,
            elapsed_ms: 4.0,
            warnings: Vec::new(),
            eval_attribution: Vec::new(),
            ranked_lines: Vec::new(),
            mdp: None,
            listed_ask_div: None,
            listed_ask_label: None,
            min_net_skipped: None,
        };

        // 1. Stacked 2x Forgemark highlights BOTH P2 & P3 rows + 1-indexed subline + strips "2x " for icon
        let mut rep_fm = base_report();
        rep_fm.ranked_lines.push(poe2_craft_solver::RankedMove {
            action: "2x Sanguine Iron (stack 2 veils -> Reveal)".into(),
            short_name: "2x Sanguine Iron".into(),
            kind: "HIDE_2X_P".into(),
            badge: "2x VEIL".into(),
            cost_d: 2.0,
            ev_d: 25.0,
            floor_ev_d: None,
            gain_d: 15.0,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: "P1+P2".into(),
            target_mod_text: "+12 Mana + +8 Life".into(),
            target_mode: "remove".into(),
            next_step_short: "Reveal".into(),
            outcomes: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        });
        let ch_fm = build_craft_solver_hud_card(&rep_fm, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        assert_eq!(ch_fm.list_price, "10d");
        assert_eq!(ch_fm.move_name, "2× Sanguine Iron");
        assert_eq!(ch_fm.currency_icon_name.as_deref(), Some("Sanguine Iron"));
        assert_eq!(
            ch_fm.move_subline.as_deref(),
            Some("P2 + P3 · Reveal After Both")
        );
        let targeted: Vec<&str> = ch_fm
            .mod_rows
            .iter()
            .filter(|r| r.is_target)
            .map(|r| r.slot_tag.as_str())
            .collect();
        assert_eq!(targeted, vec!["P2", "P3"], "BOTH P2 and P3 must highlight on HIDE_2X_P");

        // 2. Unveil with Echo YES/NO callout + emerald is_unveil row
        let mut rep_unveil = base_report();
        rep_unveil.visual_slots.suffixes[1] = mk_slot("S1", "S", 2, "Desecrated Suffix", false, true, false);
        rep_unveil.ranked_lines = vec![
            poe2_craft_solver::RankedMove {
                action: "Unveil + Omen of Abyssal Echoes".into(),
                short_name: "Unveil + Abyssal Echoes".into(),
                kind: "UNVEIL_ECHO".into(),
                badge: "CHOOSE 1/3".into(),
                cost_d: 1.0,
                ev_d: 22.4,
                floor_ev_d: None,
                gain_d: 12.4,
                exp_total_spend_d: None,
                std_d: None,
                target_slot_id: "S1".into(),
                target_mod_text: "Desecrated mod (pick 1 of 3)".into(),
                target_mode: "unveil".into(),
                next_step_short: String::new(),
                outcomes: Vec::new(),
                unveil_picks: vec![
                    poe2_craft_solver::UnveilPickTarget {
                        label: "Chaos Res".into(),
                        ev_d: 28.0,
                        prob: 0.35,
                    },
                    poe2_craft_solver::UnveilPickTarget {
                        label: "Ele Res".into(),
                        ev_d: 24.0,
                        prob: 0.45,
                    },
                ],
                unveil_pick_hint: Some("PICK: Chaos Res (~28d) > Ele Res (~24d) · Reroll if miss".into()),
            },
            poe2_craft_solver::RankedMove {
                action: "Unveil (No Echo)".into(),
                short_name: "Unveil (No Echo)".into(),
                kind: "UNVEIL_NO_ECHO".into(),
                badge: "CHOOSE 1/3".into(),
                cost_d: 0.0,
                ev_d: 20.0,
                floor_ev_d: None,
                gain_d: 10.0,
                exp_total_spend_d: None,
                std_d: None,
                target_slot_id: "S1".into(),
                target_mod_text: "Desecrated mod (pick 1 of 3)".into(),
                target_mode: "unveil".into(),
                next_step_short: String::new(),
                outcomes: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            },
        ];
        let ch_u = build_craft_solver_hud_card(&rep_unveil, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        assert_eq!(ch_u.echo_recommended, Some(true));
        assert_eq!(
            ch_u.echo_callout.as_deref(),
            Some("ECHO BEFORE WELL: YES (+2.40d)")
        );
        assert_eq!(
            ch_u.unveil_pick_hint.as_deref(),
            Some("PICK: Chaos Res (~28d) > Ele Res (~24d) · Reroll if miss")
        );
        assert_eq!(ch_u.unveil_picks.len(), 2);
        let s2_row = ch_u.mod_rows.iter().find(|r| r.slot_tag == "S2").unwrap();
        assert!(s2_row.is_target && s2_row.is_unveil && !s2_row.is_fill);

        // 3. Sanctified lock_reason sets explicit SANCTIFIED · LOCKED pedestal cue
        let mut rep_lock = base_report();
        rep_lock.corrupted = true;
        rep_lock.lock_reason = Some("SANCTIFIED".into());
        let ch_lock = build_craft_solver_hud_card(&rep_lock, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        assert_eq!(ch_lock.lock_reason.as_deref(), Some("SANCTIFIED"));
        assert_eq!(ch_lock.warning_short.as_deref(), Some("SANCTIFIED · LOCKED"));

        // 4. Normal base renders 0 mod_rows; Magic renders 1P/1S; RAND_S highlights only unfractured suffix
        let mut rep_norm = base_report();
        rep_norm.rarity = "Normal".into();
        let ch_norm = build_craft_solver_hud_card(&rep_norm, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        assert!(ch_norm.mod_rows.is_empty(), "Normal base must use compact single-column pedestal");

        let mut rep_rand = base_report();
        rep_rand.ranked_lines.push(poe2_craft_solver::RankedMove {
            action: "Omen of Dextral Annulment + Orb of Annulment".into(),
            short_name: "Dextral Annul".into(),
            kind: "ANNUL_S".into(),
            badge: "STRIP".into(),
            cost_d: 0.5,
            ev_d: 14.0,
            floor_ev_d: None,
            gain_d: 4.0,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: "RAND_S".into(),
            target_mod_text: "1 random Suffix".into(),
            target_mode: "random".into(),
            next_step_short: String::new(),
            outcomes: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        });
        let ch_rand = build_craft_solver_hud_card(&rep_rand, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        let rand_cands: Vec<&str> = ch_rand
            .mod_rows
            .iter()
            .filter(|r| r.is_random_candidate)
            .map(|r| r.slot_tag.as_str())
            .collect();
        // S1 is fractured, S2 is unfractured, S3 is empty -> only S2 is a random candidate!
        assert_eq!(rand_cands, vec!["S2"]);

        // 5. Hideout merchant Note: ~b/o snipe profit badge (BUY green / PASS red)
        let mut rep_buy = base_report();
        rep_buy.listed_ask_div = Some(5.0);
        rep_buy.listed_ask_label = Some("5d".into());
        rep_buy.ranked_lines.push(poe2_craft_solver::RankedMove {
            action: "Essence of Horror".into(),
            short_name: "Horror".into(),
            kind: "HORROR".into(),
            badge: "CRAFT".into(),
            cost_d: 0.4,
            ev_d: 24.8,
            floor_ev_d: None,
            gain_d: 14.8,
            exp_total_spend_d: None,
            std_d: None,
            target_slot_id: "S3".into(),
            target_mod_text: "Open Suffix".into(),
            target_mode: "add".into(),
            next_step_short: String::new(),
            outcomes: Vec::new(),
            unveil_picks: Vec::new(),
            unveil_pick_hint: None,
        });
        let ch_buy = build_craft_solver_hud_card(&rep_buy, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        assert_eq!(ch_buy.snipe_badge.as_deref(), Some("BUY +19.8d (Ask 5d)"));
        assert_eq!(ch_buy.snipe_tier, Some(1));

        let mut rep_pass = base_report();
        rep_pass.current_value_d = 5.5;
        rep_pass.listed_ask_div = Some(9.0);
        rep_pass.listed_ask_label = Some("9d".into());
        let ch_pass = build_craft_solver_hud_card(&rep_pass, 22.0, 100, 100)
            .craft_hud
            .unwrap();
        assert_eq!(ch_pass.snipe_badge.as_deref(), Some("PASS -3.5d (Ask 9d)"));
        assert_eq!(ch_pass.snipe_tier, Some(-1));

        // 6. Min craft net profit threshold: +0.15d craft demoted at 1.0d min, +5.0d craft stays #1
        let mk_min_rep = |gain_d: f64| {
            let mut r = base_report();
            r.current_value_d = 2.0;
            r.current_floor_q30_d = 1.6;
            r.current_median_q50_d = 2.0;
            r.ranked_lines = vec![
                poe2_craft_solver::RankedMove {
                    action: "2x Incurable Hide".into(),
                    short_name: "2x Incurable Hide".into(),
                    kind: "HIDE_2X_P".into(),
                    badge: "2x VEIL".into(),
                    cost_d: 0.70,
                    ev_d: 2.0 + gain_d,
                    floor_ev_d: None,
                    gain_d,
                    exp_total_spend_d: None,
                    std_d: None,
                    target_slot_id: "P1+P2".into(),
                    target_mod_text: "+12 Mana + +8 Life".into(),
                    target_mode: "remove".into(),
                    next_step_short: "Reveal".into(),
                    outcomes: Vec::new(),
                    unveil_picks: Vec::new(),
                    unveil_pick_hint: None,
                },
                poe2_craft_solver::RankedMove {
                    action: "STOP".into(),
                    short_name: "Sell As-Is".into(),
                    kind: "STOP".into(),
                    badge: "DONE".into(),
                    cost_d: 0.0,
                    ev_d: 2.0,
                    floor_ev_d: None,
                    gain_d: 0.0,
                    exp_total_spend_d: None,
                    std_d: None,
                    target_slot_id: String::new(),
                    target_mod_text: String::new(),
                    target_mode: "none".into(),
                    next_step_short: String::new(),
                    outcomes: Vec::new(),
                    unveil_picks: Vec::new(),
                    unveil_pick_hint: None,
                },
            ];
            r
        };

        // 0.0d min -> +0.15d stays #1
        let mut r0 = mk_min_rep(0.15);
        r0.apply_min_craft_net_threshold(0.0);
        let ch0 = build_craft_solver_hud_card(&r0, 22.0, 100, 100).craft_hud.unwrap();
        assert!(!ch0.is_stop);
        assert_eq!(ch0.move_name, "2× Incurable Hide");
        assert!(ch0.min_net_note.is_none());

        // 1.0d min -> +0.15d demoted to #2, Sell As-Is promoted to #1 with crisp amber note
        let mut r1 = mk_min_rep(0.15);
        r1.listed_ask_div = Some(1.9);
        r1.listed_ask_label = Some("1.9d".into());
        assert!(r1.apply_min_craft_net_threshold(1.0));
        let ch1 = build_craft_solver_hud_card(&r1, 22.0, 100, 100).craft_hud.unwrap();
        assert!(ch1.is_stop);
        assert_eq!(ch1.move_name, "Sell As-Is");
        assert_eq!(ch1.runner_up_name.as_deref(), Some("2x Incurable Hide"));
        assert_eq!(
            ch1.move_subline.as_deref(),
            Some("Best craft +0.15d < 1.0d min")
        );
        assert_eq!(
            ch1.min_net_note.as_deref(),
            Some("Best craft +0.15d < 1.0d min (2x Incurable Hide)")
        );
        assert_ne!(ch1.snipe_tier, Some(1), "below min net must NOT emit green BUY badge");

        // 1.0d min -> +5.0d stays #1 untouched
        let mut r5 = mk_min_rep(5.0);
        assert!(!r5.apply_min_craft_net_threshold(1.0));
        let ch5 = build_craft_solver_hud_card(&r5, 22.0, 100, 100).craft_hud.unwrap();
        assert!(!ch5.is_stop);
        assert_eq!(ch5.move_name, "2× Incurable Hide");
        assert!(ch5.min_net_note.is_none());
    }

    #[test]
    fn f6_next_pending_reprice_tab_skips_hold_tabs_and_tracks_by_name() {
        use poe2_core::reprice::{RepriceItem, RepriceSheet};
        let mk = |id: &str, tab: &str, action: &str| RepriceItem {
            id: id.into(),
            name: id.into(),
            base: "Base".into(),
            tab: tab.into(),
            x: 0,
            y: 0,
            w: 1,
            h: 1,
            current_price: "10d".into(),
            new_price: "8d".into(),
            action: action.into(),
            age_hours: 1.0,
            reason: String::new(),
        };
        let mut sheet = RepriceSheet {
            items: vec![
                mk("a", "Rings", "HOLD"),
                mk("b", "Boots", "CUT"),
                mk("c", "Gloves", "RAISE"),
            ],
            ..Default::default()
        };
        let (pending, first) = next_pending_reprice_tab(&sheet, None);
        assert_eq!(pending, vec!["Boots", "Gloves"]);
        assert_eq!(first, Some((0, "Boots".into())));

        // Even if Boots is marked done while open, F6 still advances to Gloves instead of skipping it!
        sheet.done_ids.push("b".into());
        let (pending2, second) = next_pending_reprice_tab(&sheet, Some("Boots"));
        assert_eq!(pending2, vec!["Gloves"]);
        assert_eq!(second, Some((0, "Gloves".into())));

        // Once Gloves is also finished, pending is empty -> banner triggers
        sheet.done_ids.push("c".into());
        let (pending3, third) = next_pending_reprice_tab(&sheet, Some("Gloves"));
        assert!(pending3.is_empty());
        assert_eq!(third, None);
    }

    #[test]
    fn ggg_policy_manual_capture_only_invariant() {
        // Structural safeguard: ensure no background polling / watchdog screen captures are
        // reintroduced into the worker loop (GGG policy: once per manual key press).
        let src = include_str!("main.rs");
        let code_before_tests = src.split("mod tests {").next().unwrap_or(src);
        assert!(
            !code_before_tests.contains("watchdog_capturer"),
            "background watchdog screen capture violates GGG policy"
        );
        let capture_sites = code_before_tests.matches(".capture(").count();
        assert_eq!(
            capture_sites, 3,
            "expected strictly 3 manual capture sites (ScanScreen, Diagnose, and manual Ctrl+C/F8 Unveil), found {capture_sites}"
        );
    }

    #[test]
    fn trade2_sync_status_formats_429_as_calm_cached_cooldown_notice() {
        let dir = std::env::temp_dir().join(format!("poe2_ledger_cd_ui_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let rl_path = dir.join("trade2_rate_limit.json");

        poe2_merchant::record_pace(&rl_path, 605_000, Some(605));

        let err = anyhow::anyhow!(
            "Trade2 Wisdom-tab buyout scan failed: trade search rate limited (429), retry after 600s"
        );
        let msg = format_trade2_sync_status_error("Scan failed", &err, &rl_path);
        assert!(
            msg.starts_with("Trade2 cooling down (10m "),
            "expected calm cooldown notice with cached-sheet message, got: {msg}"
        );
        assert!(msg.contains("showing cached sheet"), "msg={msg}");
        assert!(!msg.to_ascii_lowercase().contains("failed"), "msg={msg}");

        let clean_path = dir.join("clean_rl.json");
        let cfg_err = anyhow::anyhow!("Craft Stash account is not configured");
        let cfg_msg = format_trade2_sync_status_error("Scan failed", &cfg_err, &clean_path);
        assert!(cfg_msg.starts_with("Scan failed:"), "cfg_msg={cfg_msg}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_craft_hud_timeout_covers_deep_ring_solves() {
        let src = include_str!("main.rs");
        assert!(
            src.contains("PENDING_CRAFT_HUD_TIMEOUT_MS: u64 = 15_000"),
            "Ctrl+C Craft HUD timeout must be >= 15000ms so deep Ring/Amulet solves never drop"
        );
    }

    #[test]
    fn hud_catalysing_exalt_surfaces_catalyst_name_and_minion_mods_abbreviate_uniquely() {
        // 1. short_action_name must surface exact Catalyst name for CATALYSE_P / CATALYSE_S
        let (short_flesh, _) = poe2_craft_solver::parser::short_action_name(
            "CATALYSE_P",
            "[NO Omen] Omen of Catalysing Exaltation + 20x Flesh Catalyst + Greater Exalted Orb (Prefix)",
        );
        assert_eq!(short_flesh, "Flesh Catalysing Exalt");
        let (short_chayula, _) = poe2_craft_solver::parser::short_action_name(
            "CATALYSE_S",
            "Dextral + Omen of Catalysing Exaltation + 20x Chayula's Catalyst + Perfect Exalted Orb (Suffix)",
        );
        assert_eq!(short_chayula, "Chayula's Catalysing Perf Exalt");

        // 2. HUD Craft Card builds move_name + move_subline with exact Catalyst instructions
        let mk_slot = |id: &str, side: &str, num: u8, text: &str, tier: &str, empty: bool| {
            poe2_craft_solver::VisualModSlot {
                id: id.into(),
                side: side.into(),
                slot_num: num,
                empty,
                text: text.into(),
                full_text: text.into(),
                tier: tier.into(),
                ilvl: 66,
                val: 0,
                status: if empty { "open" } else { "keep" }.into(),
                keep: !empty,
                fractured: false,
                crafted: false,
                desecrated: false,
                veiled: false,
            }
        };
        let rep = SolveReport {
            engine: "Live Trade2 Surface".into(),
            item: "Carrion Band (Ruby Ring i66)".into(),
            item_name: "Carrion Band".into(),
            base_type: "Ruby Ring".into(),
            item_class: "Rings".into(),
            rarity: "Rare".into(),
            slot_key: "Ring".into(),
            slot_id: 6,
            ilvl: 66,
            quality: 0,
            sockets: 0,
            corrupted: false,
            lock_reason: None,
            slots: "P=2/3 (open=1) | S=3/3 (open=0)".into(),
            visual_slots: poe2_craft_solver::VisualSlots {
                prefixes: vec![
                    mk_slot("P0", "P", 1, "+74 to Evasion Rating", "T6", false),
                    mk_slot("P1", "P", 2, "25% increased Cold Damage", "T3", false),
                    mk_slot("P2", "P", 3, "Open Prefix", "", true),
                ],
                suffixes: vec![
                    mk_slot(
                        "S0",
                        "S",
                        1,
                        "Minions have 34% increased Critical Hit Chance",
                        "T1",
                        false,
                    ),
                    mk_slot(
                        "S1",
                        "S",
                        2,
                        "Minions have 24% increased Critical Damage Bonus",
                        "T1",
                        false,
                    ),
                    mk_slot("S2", "S", 3, "+28% to Fire Resistance", "T4", false),
                ],
                max_p: 3,
                max_s: 3,
            },
            chaos_per_div: 28.0,
            vendor_for_gold: false,
            projected_es_greater: 0,
            projected_es_perfect: 0,
            total_dps: 0.0,
            phys_dps: 0.0,
            ele_dps: 0.0,
            current_value_d: 0.04,
            current_floor_q30_d: 0.03,
            current_median_q50_d: 0.04,
            comp_confidence: poe2_craft_solver::CompConfidence::High,
            local_k_comps: 10,
            knn_median_div: Some(0.04),
            unk_poe2db_weights: 0,
            depth: 3,
            states_evaluated: 100,
            elapsed_ms: 25.0,
            warnings: Vec::new(),
            eval_attribution: Vec::new(),
            ranked_lines: vec![poe2_craft_solver::RankedMove {
                kind: "CATALYSE_P".into(),
                action: "[NO Omen] Omen of Catalysing Exaltation + 20x Flesh Catalyst + Greater Exalted Orb (Prefix)".into(),
                short_name: short_flesh,
                badge: "NO SIDE OMEN".into(),
                cost_d: 0.60,
                ev_d: 2.10,
                floor_ev_d: None,
                gain_d: 2.06,
                exp_total_spend_d: None,
                std_d: None,
                target_slot_id: "P2".into(),
                target_mod_text: "Open Prefix Slot".into(),
                target_mode: "fill".into(),
                next_step_short: "Sell As-Is".into(),
                outcomes: Vec::new(),
                unveil_picks: Vec::new(),
                unveil_pick_hint: None,
            }],
            mdp: None,
            listed_ask_div: None,
            listed_ask_label: None,
            min_net_skipped: None,
        };

        let card = build_craft_solver_hud_card_with_meta(&rep, None, 28.0, 100, 100);
        let ch = card.craft_hud.expect("craft_hud present");
        assert!(
            ch.move_name.contains("Flesh"),
            "HUD move_name must include Catalyst name, got: {}",
            ch.move_name
        );
        assert_eq!(
            ch.move_subline.as_deref(),
            Some("Apply 20× Flesh Catalyst -> Omen + Exalt"),
            "HUD move_subline must tell user exact Catalyst to apply"
        );

        // 3. Minion mod abbreviations must NEVER clip ambiguously on the HUD
        let s1 = ch.mod_rows.iter().find(|r| r.slot_tag == "S1").expect("S1");
        let s2 = ch.mod_rows.iter().find(|r| r.slot_tag == "S2").expect("S2");
        assert_eq!(s1.text, "Minions +34% Crit Chance");
        assert_eq!(s2.text, "Minions +24% Crit Dmg");
        assert_ne!(s1.text, s2.text);
        assert!(s1.text.chars().count() <= 28 && s2.text.chars().count() <= 28);

        assert_eq!(
            abbreviate_hud_mod_text("Minions have 8% increased Attack and Cast Speed"),
            "Minions +8% Atk/Cast Spd"
        );
        assert_eq!(
            abbreviate_hud_mod_text("Minions have 18% increased maximum Life"),
            "Minions +18% Max Life"
        );
        assert_eq!(
            abbreviate_hud_mod_text("Minions deal 24% increased Damage"),
            "Minions +24% Damage"
        );
        assert_eq!(
            abbreviate_hud_mod_text("Minions deal 16% increased Damage if you've Hit Recently"),
            "Minions +16% Dmg (Hit)"
        );
        assert_eq!(
            abbreviate_hud_mod_text("Minions have +19% to all Elemental Resistances"),
            "Minions +19% All Ele Res"
        );
    }
}
