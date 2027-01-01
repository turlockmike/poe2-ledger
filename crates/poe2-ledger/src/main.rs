//! `PoE2 Crafting Bench`: GGG-policy-compliant, manual-trigger PoE2 HUD overlay + native GPUI desktop app.
//!
//! ## Module Map
//! - [`main.rs`]: CLI flags (`Args`), `--selftest`, logging, asset/state directory resolution,
//!   startup league detection/migration, and desktop/worker wiring.
//! - [`hud_worker`]: Dedicated passive DirectComposition HUD worker thread (window tracking,
//!   `Client.txt` tailing, focus-gated hotkeys, `Ctrl+C` Craft Solver popup, `~` manual scan, `F8` unveil).
//! - [`worker_commands`]: Companion UI / HTTP API / System Tray `WebCmd` dispatch and single-flight
//!   background sync jobs (`poe.ninja`, Ange sales, Merchant Repricer, Craft Stash, 10-slot Recipes).
//! - [`hud_cards`]: Pure Direct2D HUD card builders, V3 Well of Souls unveil OCR evaluator, and mtime-cached disk loaders.
//! - [`desktop`]: Single-instance Win32 guard, System Tray thread, and native GPUI (`gpui 0.2.2`) shell.
//! - [`web`]: Built-in loopback Companion HTTP API (`127.0.0.1:47821`) and `CompanionSnapshot` / `WebCmd`.
//! - [`craft_lab_worker`] / [`build_worker`]: Dedicated V3 Craft Advisor + Recipe Scanner and warm `pob2.exe` workers.
//! - `gpui_*.rs` / [`theme_presets`]: Native GPUI Companion UI tabs and themes.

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
mod gpui_bases;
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
mod gpui_tablets;
#[cfg(windows)]
mod gpui_trades;
mod hud_cards;
#[cfg(windows)]
mod hud_worker;
mod theme_presets;
mod web;
#[cfg(windows)]
mod worker_commands;

use anyhow::Result;
use clap::Parser;
use poe2_core::engine::OverlayEngine;
use poe2_core::state::{Settings, migrate_legacy_app_dir};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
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

fn resolve_data_dir_with(arg: Option<PathBuf>, exe_dir: Option<&Path>, cwd: &Path) -> PathBuf {
    if let Some(p) = arg {
        return p;
    }
    // When running from Cargo's `target/<profile>/` build tree inside the workspace, prefer
    // the live `<repo>/data` over any stale `target/<profile>/data` copy left behind by an
    // older manual staging run. Standalone/packaged releases have no `target/<profile>` +
    // `Cargo.toml` parent and continue to resolve `<exe_dir>/data` first.
    if let Some(dir) = exe_dir
        && dir
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n.eq_ignore_ascii_case("target"))
        && let Some(repo_root) = dir.parent().and_then(Path::parent)
        && repo_root.join("Cargo.toml").is_file()
    {
        let repo_data = repo_root.join("data");
        if has_catalog_asset(&repo_data) {
            return repo_data;
        }
    }
    if let Some(dir) = exe_dir {
        let beside = dir.join("data");
        if has_catalog_asset(&beside) {
            return beside;
        }
    }
    let cwd_data = cwd.join("data");
    if has_catalog_asset(&cwd_data) {
        return cwd_data;
    }
    if let Some(dir) = exe_dir
        && let Some(repo_root) = dir.parent().and_then(Path::parent)
    {
        let repo_data = repo_root.join("data");
        if has_catalog_asset(&repo_data) {
            return repo_data;
        }
    }
    cwd_data
}

fn resolve_data_dir(arg: Option<PathBuf>) -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    resolve_data_dir_with(arg, exe_dir.as_deref(), &cwd)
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
pub(crate) fn resolve_live_league(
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
pub(crate) struct AtomicFlagGuard {
    pub(crate) flag: Arc<AtomicBool>,
    pub(crate) value_on_drop: bool,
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

    // Single-instance guard BEFORE log rotation so re-launching to focus an existing desktop
    // window never rotates/truncates the live app's `poe2-crafting-bench.log`.
    #[cfg(windows)]
    let _desktop_instance_guard = if !args.selftest && !args.headless {
        match desktop::acquire_single_instance()? {
            Some(guard) => Some(guard),
            None => return Ok(()),
        }
    } else {
        None
    };

    init_logging(&state_dir, has_console || args.selftest || args.headless);
    if migrated_from_legacy {
        tracing::info!(
            target = %state_dir.display(),
            "migrated settings, leagues, and price cache from legacy %LOCALAPPDATA%\\poe2-hud"
        );
    }

    validate_data_dir(&data_dir)?;
    tracing::info!(
        data_dir = %data_dir.display(),
        "resolved asset data directory"
    );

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
    let filter_db_for_ui = Arc::clone(&engine.filter_db);
    let web_snap = Arc::new(Mutex::new(CompanionSnapshot {
        league: league.clone(),
        prices_refreshing: true,
        available_leagues: available_leagues.clone(),
        hud_enabled: true,
        hud_pob2_upgrade_enabled: false,
        floor_div: engine.settings.floor_value,
        theme: engine.settings.theme.clone(),
        settings: engine.settings.clone(),
        item_filters: engine.filter_config.clone(),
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
            if let Err(e) = hud_worker::run_hud_worker(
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
            filter_db_for_ui,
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn ggg_policy_manual_capture_only_invariant() {
        // Structural safeguard: ensure no background polling / watchdog screen captures are
        // reintroduced anywhere in the binary/worker/HUD runtime (GGG policy: once per manual key press).
        let sources = [
            include_str!("main.rs"),
            include_str!("hud_worker.rs"),
            include_str!("hud_worker/decide.rs"),
            include_str!("hud_worker/surface.rs"),
            include_str!("hud_worker/state.rs"),
            include_str!("hud_worker/sync.rs"),
            include_str!("hud_worker/hotkeys.rs"),
            include_str!("hud_worker/overlays.rs"),
            include_str!("hud_worker/item_copy.rs"),
            include_str!("hud_worker/worker_events.rs"),
            include_str!("hud_worker/scans.rs"),
            include_str!("worker_commands.rs"),
            include_str!("worker_commands/ange.rs"),
            include_str!("worker_commands/trade_jobs.rs"),
            include_str!("worker_commands/trades_scan.rs"),
            include_str!("hud_cards.rs"),
        ];
        let mut capture_sites = 0usize;
        for src in sources {
            let code_before_tests = src.split("mod tests {").next().unwrap_or(src);
            assert!(
                !code_before_tests.contains("watchdog_capturer"),
                "background watchdog screen capture violates GGG policy"
            );
            capture_sites += code_before_tests.matches(".capture(").count();
        }
        assert_eq!(
            capture_sites, 3,
            "expected strictly 3 manual capture sites (ScanScreen, Diagnose, and manual Ctrl+C/F8 Unveil), found {capture_sites}"
        );
    }

    #[test]
    fn ggg_policy_one_chat_command_per_key_press() {
        // The app may send keys from one place only (poe2-win/src/chat.rs), and only the hotkey
        // handler may call it. Checked over every source file, so a new one cannot slip in.
        fn visit(dir: &std::path::Path, found: &mut Vec<(String, &'static str)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    visit(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for needle in [
                        concat!("Send", "Input("),
                        concat!("keybd", "_event("),
                        concat!("mouse", "_event("),
                        concat!("(self.send_", "hideout)("),
                    ] {
                        for _ in text.matches(needle) {
                            let name = path.file_name().unwrap().to_string_lossy().into_owned();
                            found.push((name, needle));
                        }
                    }
                }
            }
        }
        let mut found = Vec::new();
        visit(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".."), &mut found);
        found.sort();
        assert_eq!(
            found,
            [
                ("chat.rs".to_string(), concat!("Send", "Input(")),
                ("hotkeys.rs".to_string(), concat!("(self.send_", "hideout)(")),
            ]
        );
        assert_eq!(poe2_win::chat::HIDEOUT_COMMAND, "/hideout");
    }

    #[test]
    fn pending_craft_hud_timeout_covers_deep_ring_solves() {
        let src = include_str!("hud_worker.rs");
        assert!(
            src.contains("PENDING_CRAFT_HUD_TIMEOUT_MS: u64 = 15_000"),
            "Ctrl+C Craft HUD timeout must be >= 15000ms so deep Ring/Amulet solves never drop"
        );
    }

    #[test]
    fn resolve_data_dir_prefers_workspace_over_stale_target_data() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2_ledger_resolve_data_dir_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);

        // Simulated Cargo workspace with both fresh `<repo>/data` and stale `target/release/data`
        let repo = tmp.join("workspace_repo");
        let exe_dir = repo.join("target").join("release");
        let stale_data = exe_dir.join("data");
        let fresh_data = repo.join("data");
        std::fs::create_dir_all(stale_data.join("catalog")).unwrap();
        std::fs::create_dir_all(fresh_data.join("catalog")).unwrap();
        std::fs::write(repo.join("Cargo.toml"), "[workspace]\n").unwrap();
        std::fs::write(stale_data.join("catalog").join("catalog.json"), "{}").unwrap();
        std::fs::write(fresh_data.join("catalog").join("catalog.json"), "{}").unwrap();

        let resolved = resolve_data_dir_with(None, Some(&exe_dir), &tmp);
        assert_eq!(
            resolved, fresh_data,
            "Cargo target/<profile> binary must prefer workspace data/ over stale target/<profile>/data/"
        );

        // Standalone packaged release (no Cargo.toml / target parent) must still use `<exe_dir>/data`
        let pkg = tmp.join("portable_release");
        let pkg_data = pkg.join("data");
        std::fs::create_dir_all(pkg_data.join("catalog")).unwrap();
        std::fs::write(pkg_data.join("catalog").join("catalog.json"), "{}").unwrap();

        let resolved_pkg = resolve_data_dir_with(None, Some(&pkg), &tmp);
        assert_eq!(
            resolved_pkg, pkg_data,
            "packaged release must resolve data/ beside the executable"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
