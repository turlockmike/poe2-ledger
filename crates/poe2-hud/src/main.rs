//! `poe2-hud`: 100% passive, zero-input click-through PoE2 HUD overlay.
//! - DirectComposition + Direct2D/DirectWrite click-through overlay (WDA_EXCLUDEFROMCAPTURE)
//! - Stash unit + stack prices & total net worth -> atomic `state.json`
//! - Ritual Favours, Expedition Remnants + Rune Chain, Island Rumours, Waystones & Tablets
//! - `Client.txt` map timer + inventory bag diffing + staged Waystone/Tablet mods -> `runs.jsonl`
//! - Opt-in `Alt+C` rare clipboard pricing + `pob2-core` upgrade DPS/EHP delta

mod web;

use anyhow::Result;
use clap::Parser;
use poe2_core::engine::{FrameOutcome, OverlayEngine};
use poe2_core::market::{NinjaClient, PriceBook, TradeClient};
use poe2_core::rare::{build_rare_trade_query, evaluate_pob2_upgrade, parse_clipboard_item};
use poe2_core::state::Settings;
use poe2_win::input::{HotkeyAction, read_clipboard_text};
use poe2_win::ocr::WinRtOcr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use web::{CompanionSnapshot, WebCmd, spawn_companion_server};

#[derive(Parser, Debug)]
#[command(name = "poe2-hud", version, about = "Passive Rust HUD overlay for Path of Exile 2")]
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
    /// Port for the built-in local companion web app (127.0.0.1).
    #[arg(long, default_value_t = 47821)]
    port: u16,
    /// Run offline self-test (verify assets + engine load) and exit.
    #[arg(long)]
    selftest: bool,
}

fn default_state_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("poe2-hud")
}

fn resolve_data_dir(arg: Option<PathBuf>) -> PathBuf {
    if let Some(p) = arg {
        return p;
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join("data");
        if beside.is_dir() {
            return beside;
        }
    }
    PathBuf::from("data")
}

fn main() -> Result<()> {
    tracing_subscriber::fmt().init();

    let args = Args::parse();
    let data_dir = resolve_data_dir(args.data_dir);
    let state_dir = args.state_dir.unwrap_or_else(default_state_dir);
    std::fs::create_dir_all(&state_dir)?;

    let mut settings = Settings::load_with_backup(&state_dir.join("settings.json"));
    if let Some(l) = args.league {
        settings.league = Some(l);
    }

    if args.selftest {
        let engine = OverlayEngine::load(&data_dir, &state_dir, settings, None)?;
        println!(
            "poe2-hud selftest OK: {} catalog items, {} stash tabs, {} runes, {} tablet kinds",
            engine.catalog.items.len(),
            engine.stash_reader.tab_kinds().len(),
            engine.rune_book.len(),
            engine.tablets.kinds.len()
        );
        return Ok(());
    }

    #[cfg(windows)]
    run_windows_loop(data_dir, state_dir, settings, args.pob2_exe, args.build_xml, args.port)?;

    #[cfg(not(windows))]
    anyhow::bail!("poe2-hud live overlay requires Windows");

    Ok(())
}

#[cfg(windows)]
fn run_windows_loop(
    data_dir: PathBuf,
    state_dir: PathBuf,
    mut settings: Settings,
    pob2_exe: Option<PathBuf>,
    build_xml: Option<PathBuf>,
    port: u16,
) -> Result<()> {
    use poe2_win::capture::win::{capture_region_gdi, find_poe2_window};
    use poe2_win::input::win::KeyEdgeTracker;
    use poe2_win::overlay::win::{CompositionHud, enable_per_monitor_dpi, pump_messages};

    enable_per_monitor_dpi();

    let ninja_cache = state_dir.join("ninja");
    let ninja = NinjaClient::new(&ninja_cache);
    let trade = TradeClient::new();
    let league = settings
        .league
        .clone()
        .or_else(|| ninja.default_league().ok())
        .unwrap_or_else(|| "Standard".to_string());
    settings.league = Some(league.clone());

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
    let mut engine = OverlayEngine::load(&data_dir, &state_dir, settings, client_txt.as_deref())?;

    // Fetch poe.ninja on a background thread so the HUD starts scanning immediately!
    let (price_tx, price_rx) = mpsc::channel::<PriceBook>();
    let init_price_tx = price_tx.clone();
    let bg_league = league.clone();
    let bg_cache = ninja_cache.clone();
    std::thread::spawn(move || {
        let client = NinjaClient::new(bg_cache);
        tracing::info!(league = %bg_league, "fetching poe.ninja prices in background...");
        match client.fetch_book(&bg_league, false) {
            Ok(book) => {
                tracing::info!(
                    items = book.by_name.len(),
                    ex_per_div = book.ex_per_div,
                    chaos_per_div = book.chaos_per_div,
                    "poe.ninja price book ready"
                );
                let _ = init_price_tx.send(book);
            }
            Err(e) => tracing::warn!(error = %e, "poe.ninja fetch failed"),
        }
    });

    let div_icon_path: Option<PathBuf> = engine
        .catalog
        .items
        .iter()
        .find(|i| i.name_en == "Divine Orb")
        .map(|i| data_dir.join("catalog").join(&i.image));

    let ocr = WinRtOcr::new(engine.settings.language.clone());
    let mut keys = KeyEdgeTracker::default();
    let mut hud: Option<CompositionHud> = None;
    let mut enabled = true;
    let mut last_price_refresh = Instant::now();
    let mut last_scan = Instant::now() - Duration::from_secs(10);
    let mut last_seen_win = false;
    let mut last_draw_ms: Option<u64> = None;
    let mut diag_seq: u64 = 0;
    let scan_interval = Duration::from_secs_f64(engine.settings.glance_interval_seconds.clamp(0.05, 0.25));

    // Build item_name -> PNG path map for the Companion Web App icons
    let item_icons: Arc<std::collections::HashMap<String, PathBuf>> = Arc::new(
        engine
            .catalog
            .items
            .iter()
            .map(|i| (i.name_en.clone(), data_dir.join("catalog").join(&i.image)))
            .collect(),
    );

    // Start built-in local companion app on 127.0.0.1:<port>
    let settings_path = state_dir.join("settings.json");
    let web_snap = Arc::new(Mutex::new(CompanionSnapshot {
        league: league.clone(),
        hud_enabled: enabled,
        floor_div: engine.settings.floor_value,
        theme: engine.settings.theme.clone(),
        state: engine.state.clone(),
        history: engine.stash_history.clone(),
        ..Default::default()
    }));
    let (web_tx, web_rx) = mpsc::channel::<WebCmd>();
    if let Ok(bound_port) = spawn_companion_server(
        port,
        state_dir.clone(),
        item_icons,
        Arc::clone(&web_snap),
        web_tx,
    ) {
        tracing::info!(
            url = format!("http://127.0.0.1:{bound_port}"),
            "companion web app ready"
        );
    }

    tracing::info!(
        %league,
        "poe2-hud running (Alt+F toggle, Alt+Shift+F diagnose dump, Alt+C rare check, Ctrl+C to exit)"
    );

    let mut last_snap_sync = Instant::now() - Duration::from_secs(5);

    loop {
        pump_messages();

        if let Ok(book) = price_rx.try_recv() {
            engine.price_book = book;
            engine.last_scene = None; // force redraw with fresh prices
            last_snap_sync = Instant::now() - Duration::from_secs(5);
        }

        // Handle commands from Companion Web App (buttons on 2nd monitor)
        let mut trigger_diag = false;
        while let Ok(cmd) = web_rx.try_recv() {
            match cmd {
                WebCmd::TakeScreenshot => trigger_diag = true,
                WebCmd::ToggleHud => {
                    enabled = !enabled;
                    tracing::info!(enabled, "overlay toggled from companion UI");
                    if !enabled
                        && let Some(h) = &mut hud
                    {
                        h.clear();
                    }
                    engine.last_scene = None;
                }
                WebCmd::RefreshPrices => {
                    let lg = league.clone();
                    let cache = ninja_cache.clone();
                    let tx = price_tx.clone();
                    std::thread::spawn(move || {
                        match NinjaClient::new(cache).fetch_book(&lg, true) {
                            Ok(book) => {
                                tracing::info!(
                                    items = book.by_name.len(),
                                    ex_per_div = book.ex_per_div,
                                    "refreshed poe.ninja prices in background"
                                );
                                let _ = tx.send(book);
                            }
                            Err(e) => tracing::warn!(error = %e, "poe.ninja manual refresh failed"),
                        }
                    });
                }
                WebCmd::OpenDiagFolder => {
                    let diag_dir = state_dir.join("diag");
                    let _ = std::fs::create_dir_all(&diag_dir);
                    let _ = std::process::Command::new("explorer.exe").arg(&diag_dir).spawn();
                }
                WebCmd::UpdateTheme(payload) => {
                    engine.settings.theme = payload.theme;
                    engine.settings.floor_value = payload.floor_div.max(0.0);
                    engine.settings.floor_unit = "div".into();
                    let _ = engine.settings.save_atomic(&settings_path);
                    engine.last_scene = None; // instant live HUD redraw!
                    tracing::info!(
                        mid = engine.settings.theme.mid_threshold_div,
                        high = engine.settings.theme.high_threshold_div,
                        floor = engine.settings.floor_value,
                        "updated live HUD theme & thresholds"
                    );
                }
            }
            last_snap_sync = Instant::now() - Duration::from_secs(5);
        }

        for act in keys.poll() {
            match act {
                HotkeyAction::Diagnose => trigger_diag = true,
                HotkeyAction::ToggleOverlay => {
                    enabled = !enabled;
                    tracing::info!(enabled, "overlay toggled");
                    if !enabled
                        && let Some(h) = &mut hud
                    {
                        h.clear();
                    }
                    engine.last_scene = None;
                }
                HotkeyAction::CheckRareClipboard => {
                    if let Some(txt) = read_clipboard_text()
                        && let Some(item) = parse_clipboard_item(&txt)
                    {
                        tracing::info!(rarity = %item.rarity, base = %item.base_type, "checking rare item");
                        let q = build_rare_trade_query(&item, 10, engine.settings.trade_in_person);
                        if let Ok(Some(quote)) = trade.query_price(&league, &q, &engine.price_book) {
                            tracing::info!(
                                divine = quote.divine,
                                listings = quote.total_listings,
                                "trade2 rare estimate"
                            );
                        }
                        if let (Some(exe), Some(xml)) = (&pob2_exe, &build_xml)
                            && let Ok(delta) = evaluate_pob2_upgrade(exe, xml, &txt)
                        {
                            tracing::info!(summary = %delta.summary, "pob2-core upgrade delta");
                        }
                    }
                }
                _ => {}
            }
        }

        if trigger_diag {
            let diag_dir = state_dir.join("diag");
            let _ = std::fs::create_dir_all(&diag_dir);
            if let Some(win) = find_poe2_window() {
                match capture_region_gdi(win.client_box) {
                    Ok(frame) => {
                        let png_path = diag_dir.join("latest.png");
                        let hud_png_path = diag_dir.join("latest_hud.png");
                        let json_path = diag_dir.join("latest.json");
                        let _ = poe2_cv::imwrite_bgr_png(&png_path, &frame);
                        if let Some(ref h) = hud {
                            h.set_capture_visible(true);
                            std::thread::sleep(Duration::from_millis(40));
                            if let Ok(hud_frame) = capture_region_gdi(win.client_box) {
                                let _ = poe2_cv::imwrite_bgr_png(&hud_png_path, &hud_frame);
                            }
                            h.set_capture_visible(false);
                        }
                        let report = engine.diagnose_frame(&frame, &ocr);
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
                            png = ?hud_png_path,
                            stash = ?report.stash_detected.as_ref().map(|w| &w.kind),
                            "saved diagnostic snapshot"
                        );
                    }
                    Err(e) => tracing::warn!(error = %e, "diagnose capture failed"),
                }
            }
        }

        // Refresh poe.ninja every 5 minutes
        if last_price_refresh.elapsed() >= Duration::from_secs(300) {
            if let Ok(book) = ninja.fetch_book(&league, false) {
                engine.price_book = book;
            }
            last_price_refresh = Instant::now();
        }

        if enabled && last_scan.elapsed() >= scan_interval {
            last_scan = Instant::now();
            if let Some(win) = find_poe2_window() {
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
                if engine.client_log.is_none()
                    && let Some(p) = win.client_txt_path()
                {
                    tracing::info!(path = ?p, "attached Client.txt tailer");
                    engine.client_log = Some(poe2_core::client_log::ClientLogTailer::new(p));
                }
                if win.visible_unobstructed {
                    let t0 = Instant::now();
                    match capture_region_gdi(win.client_box) {
                        Ok(frame) => match engine.process_frame(&frame, win.client_box, &ocr) {
                            FrameOutcome::Draw(scene) => {
                                let h = match &mut hud {
                                    Some(h) => h,
                                    None => hud.insert(CompositionHud::create(
                                        win.client_box,
                                        div_icon_path.as_deref(),
                                    )?),
                                };
                                if let Err(e) = h.draw(&scene) {
                                    tracing::warn!(error = %e, "HUD draw error");
                                }
                                let elapsed = t0.elapsed().as_millis() as u64;
                                last_draw_ms = Some(elapsed);
                                tracing::info!(
                                    ms = elapsed,
                                    labels = scene.labels.len(),
                                    summary = ?scene.summary_lines,
                                    "drew HUD scene"
                                );
                            }
                            FrameOutcome::Clear => {
                                if let Some(h) = &mut hud {
                                    h.clear();
                                }
                            }
                            FrameOutcome::Unchanged => {}
                        },
                        Err(e) => tracing::warn!(error = %e, "screen capture failed"),
                    }
                } else if let Some(h) = &mut hud {
                    h.clear();
                    engine.last_scene = None;
                }
            } else {
                last_seen_win = false;
                if let Some(h) = &mut hud {
                    h.clear();
                    engine.last_scene = None;
                }
            }
        }

        // Sync companion web dashboard snapshot ~every 500ms
        if last_snap_sync.elapsed() >= Duration::from_millis(500) {
            last_snap_sync = Instant::now();
            if let Ok(mut snap) = web_snap.lock() {
                snap.league = league.clone();
                snap.ex_per_div = engine.price_book.ex_per_div;
                snap.chaos_per_div = engine.price_book.chaos_per_div;
                snap.price_items = engine.price_book.by_name.len();
                snap.hud_enabled = enabled;
                snap.poe_attached = last_seen_win;
                snap.current_zone = engine.state.current_zone.clone();
                snap.last_draw_ms = last_draw_ms;
                snap.floor_div = engine.settings.floor_value;
                snap.theme = engine.settings.theme.clone();
                snap.diag_seq = diag_seq;
                snap.session_div_per_hr = engine.run_tracker.session_div_per_hr();
                snap.state = engine.state.clone();
                snap.history = engine.stash_history.clone();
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

        std::thread::sleep(Duration::from_millis(25));
    }
}
