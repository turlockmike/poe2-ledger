//! Background sync coordinators and Companion UI / HTTP API / System Tray command dispatch.
//!
//! Centralizes all asynchronous network/disk jobs spawned from the HUD worker thread
//! (`poe.ninja` price refreshes, Ange sales history, Trade2 live surface warming, Merchant
//! Repricer, Craft Stash scan, and `Client.txt` trade scanning) behind single-flight atomic
//! guards so concurrent UI clicks never race against GGG's IP rate-limit buckets.

#![cfg(windows)]

use crate::AtomicFlagGuard;
use crate::web::{CompanionSnapshot, WebCmd};
use poe2_core::engine::OverlayEngine;
use poe2_core::market::{NinjaClient, PriceBook, TradeClient};
use poe2_core::state::league_state_dir;
use poe2_win::input::win::KeyEdgeTracker;
use poe2_win::input::{ScanKey, read_clipboard_text};
use poe2_win::ocr::WinRtOcr;
use poe2_win::overlay::win::CompositionHud;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Shared background-sync flags, HTTP clients, and single-flight Trade2 serialization gate
/// owned by the HUD worker thread.
pub(crate) struct AsyncSyncTasks {
    pub(crate) ninja: Arc<NinjaClient>,
    pub(crate) trade: Arc<TradeClient>,
    pub(crate) state_dir: PathBuf,
    pub(crate) data_dir: PathBuf,
    pub(crate) web_snap: Arc<Mutex<CompanionSnapshot>>,
    pub(crate) price_tx: mpsc::Sender<PriceBook>,
    pub(crate) price_fetch_in_flight: Arc<AtomicBool>,
    pub(crate) pending_price_fetch: Option<(bool, String)>,
    pub(crate) craft_stash_scan_in_flight: Arc<AtomicBool>,
    pub(crate) merchant_refresh_in_flight: Arc<AtomicBool>,
    pub(crate) ange_login_in_flight: Arc<AtomicBool>,
    pub(crate) ange_refresh_in_flight: Arc<AtomicBool>,
    pub(crate) ange_manually_signed_out: Arc<AtomicBool>,
    pub(crate) ange_last_auto_refresh: Arc<Mutex<Option<Instant>>>,
    pub(crate) trades_scan_in_flight: Arc<AtomicBool>,
    pub(crate) surface_warm_in_flight: Arc<AtomicBool>,
    /// Single-flight gate serializing ALL Trade2 syncs (Reprice, Live Tabs, Craft Stash, Surface Warm)
    /// so concurrent clicks or background warms can NEVER race against GGG's IP search/fetch buckets.
    pub(crate) trade2_sync_in_flight: Arc<AtomicBool>,
}

impl AsyncSyncTasks {
    pub(crate) fn new(
        state_dir: PathBuf,
        data_dir: PathBuf,
        web_snap: Arc<Mutex<CompanionSnapshot>>,
        price_tx: mpsc::Sender<PriceBook>,
    ) -> Self {
        let ninja = Arc::new(NinjaClient::new(state_dir.join("ninja")));
        let trade = Arc::new(
            TradeClient::with_state_dir(&state_dir)
                .with_session_cookie(poe2_win::credential::read_poe_session()),
        );
        Self {
            ninja,
            trade,
            state_dir,
            data_dir,
            web_snap,
            price_tx,
            price_fetch_in_flight: Arc::new(AtomicBool::new(false)),
            pending_price_fetch: None,
            craft_stash_scan_in_flight: Arc::new(AtomicBool::new(false)),
            merchant_refresh_in_flight: Arc::new(AtomicBool::new(false)),
            ange_login_in_flight: Arc::new(AtomicBool::new(false)),
            ange_refresh_in_flight: Arc::new(AtomicBool::new(false)),
            ange_manually_signed_out: Arc::new(AtomicBool::new(false)),
            ange_last_auto_refresh: Arc::new(Mutex::new(None)),
            trades_scan_in_flight: Arc::new(AtomicBool::new(false)),
            surface_warm_in_flight: Arc::new(AtomicBool::new(false)),
            trade2_sync_in_flight: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Deduplicated background `poe.ninja` price fetcher sharing a single [`NinjaClient`].
    pub(crate) fn try_spawn_price_fetch(&mut self, force: bool, target_league: String) {
        if self.price_fetch_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            self.pending_price_fetch = Some((force, target_league));
            return;
        }
        if let Ok(mut snap) = self.web_snap.lock() {
            snap.prices_refreshing = true;
        }
        let ninja_bg = Arc::clone(&self.ninja);
        let flag = Arc::clone(&self.price_fetch_in_flight);
        let tx = self.price_tx.clone();
        let snap_bg = Arc::clone(&self.web_snap);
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
            self.price_fetch_in_flight.store(false, Ordering::Release);
            if let Ok(mut snap) = self.web_snap.lock() {
                snap.prices_refreshing = false;
            }
        }
    }

    /// Background Ange sales history sync with automatic isolated `login_profile` session recovery.
    pub(crate) fn spawn_ange_refresh(
        &self,
        target_league: String,
        ex_per_div: f64,
        chaos_per_div: f64,
        force: bool,
    ) {
        let initial_sid = poe2_win::credential::read_poe_session();
        let manual_out = self.ange_manually_signed_out.load(Ordering::Acquire);
        let has_saved_profile = !manual_out && poe2_win::poe_login::has_saved_login_profile();
        let can_auto_refresh_now = has_saved_profile
            && (force
                || self.ange_last_auto_refresh
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(600)));

        if initial_sid.is_none() && !can_auto_refresh_now {
            if let Ok(mut snap) = self.web_snap.lock() {
                snap.ange_connected = false;
                snap.ange_refreshing = false;
                snap.ange_status = Some("Not signed in — click Sign in to PoE".into());
                snap.ange_seq = snap.ange_seq.wrapping_add(1);
            }
            return;
        }
        if self.ange_refresh_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        if let Ok(mut snap) = self.web_snap.lock() {
            snap.ange_connected = initial_sid.is_some();
            snap.ange_refreshing = true;
            if initial_sid.is_none() {
                snap.ange_status = Some("Auto-refreshing PoE session...".into());
            } else if force {
                snap.ange_status = Some("Refreshing Ange sales...".into());
            }
        }
        let flag_bg = Arc::clone(&self.ange_refresh_in_flight);
        let snap_bg = Arc::clone(&self.web_snap);
        let last_auto_bg = Arc::clone(&self.ange_last_auto_refresh);
        let cache_path = poe2_merchant::ange_sales_path_under(&self.state_dir, &target_league);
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
            self.ange_refresh_in_flight.store(false, Ordering::Release);
            if let Ok(mut snap) = self.web_snap.lock() {
                snap.ange_refreshing = false;
                snap.ange_status = Some(format!("Ange thread error: {e:#}"));
            }
        }
    }
}

/// Outcome of draining queued [`WebCmd`] messages on a HUD worker tick.
pub(crate) enum DrainOutcome {
    Continue { trigger_diag: bool },
    Quit,
}

/// Mutable worker context passed into [`drain_web_commands`].
pub(crate) struct WebCmdCtx<'a> {
    pub(crate) engine: &'a mut OverlayEngine,
    pub(crate) league: &'a mut String,
    pub(crate) auto_detect_league: &'a mut bool,
    pub(crate) available_leagues: &'a mut Vec<String>,
    pub(crate) pob2_exe: &'a Option<PathBuf>,
    pub(crate) build_xml: &'a Option<PathBuf>,
    pub(crate) settings_path: &'a Path,
    pub(crate) ocr: &'a WinRtOcr,
    pub(crate) keys: &'a mut KeyEdgeTracker,
    pub(crate) hud: &'a mut Option<CompositionHud>,
    pub(crate) hud_visible: &'a mut bool,
    pub(crate) enabled: &'a mut bool,
    pub(crate) last_price_refresh: &'a mut Instant,
    pub(crate) last_snap_sync: &'a mut Instant,
    pub(crate) next_craft_req_id: &'a mut u64,
    pub(crate) active_craft_depth: &'a mut u8,
    pub(crate) hud_pob2_upgrade_enabled: &'a mut bool,
    pub(crate) last_item_sim: &'a Option<poe2_core::pob2_bridge::ItemSimOutcome>,
    pub(crate) build_req_tx: &'a mpsc::Sender<crate::build_worker::BuildReq>,
    pub(crate) craft_req_tx: &'a mpsc::Sender<crate::craft_lab_worker::CraftLabReq>,
    pub(crate) tasks: &'a mut AsyncSyncTasks,
}

/// Drain all queued [`WebCmd`] commands from the GPUI Companion UI, loopback HTTP server, and System Tray.
pub(crate) fn drain_web_commands(
    web_rx: &mpsc::Receiver<WebCmd>,
    ctx: WebCmdCtx<'_>,
) -> DrainOutcome {
    let WebCmdCtx {
        engine,
        league,
        auto_detect_league,
        available_leagues,
        pob2_exe,
        build_xml,
        settings_path,
        ocr,
        keys,
        hud,
        hud_visible,
        enabled,
        last_price_refresh,
        last_snap_sync,
        next_craft_req_id,
        active_craft_depth,
        hud_pob2_upgrade_enabled,
        last_item_sim,
        build_req_tx,
        craft_req_tx,
        tasks,
    } = ctx;
    let mut trigger_diag = false;
    while let Ok(cmd) = web_rx.try_recv() {
        match cmd {
            WebCmd::TakeScreenshot => trigger_diag = true,
            WebCmd::ToggleHud => {
                *enabled = !*enabled;
                tracing::info!(enabled = *enabled, "overlay toggled");
                if !*enabled {
                    if let Some(h) = hud.as_mut() {
                        h.clear();
                    }
                    *hud_visible = false;
                    engine.clear_active_stash();
                }
            }
            WebCmd::RefreshPrices => {
                tasks.try_spawn_price_fetch(true, league.clone());
                *last_price_refresh = Instant::now();
            }
            WebCmd::OpenDiagFolder => {
                let diag_dir = tasks.state_dir.join("diag");
                let _ = std::fs::create_dir_all(&diag_dir);
                let _ = std::process::Command::new("explorer.exe")
                    .arg(&diag_dir)
                    .spawn();
            }
            WebCmd::OpenDataFolder => {
                let _ = std::process::Command::new("explorer.exe")
                    .arg(&tasks.state_dir)
                    .spawn();
            }
            WebCmd::UpdateTheme(payload) => {
                engine.settings.theme = payload.theme;
                engine.settings.floor_value = payload.floor_div.max(0.0);
                engine.settings.floor_unit = "div".into();
                let _ = engine.settings.save_atomic(settings_path);
                if let Some(h) = hud.as_mut() {
                    h.clear();
                }
                *hud_visible = false;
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
                *auto_detect_league = false;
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
                engine.settings.keep_overlay_visible_when_unfocused =
                    payload.keep_overlay_visible_when_unfocused;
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
                            .send(crate::craft_lab_worker::CraftLabReq::SetMinCraftNet(min_net));
                    }
                }
                ocr.set_language(&engine.settings.language);
                let _ = build_req_tx.send(crate::build_worker::BuildReq::Configure {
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

                if payload.league != *league {
                    tracing::info!(
                        from = %league,
                        to = %payload.league,
                        "switching active PoE2 league"
                    );
                    *league = payload.league;
                    engine.switch_league(league.clone());
                    let cached = tasks.ninja.load_cached_book(league);
                    if !cached.by_name.is_empty() {
                        engine.apply_price_book(cached);
                    }
                    let _ = craft_req_tx
                        .send(crate::craft_lab_worker::CraftLabReq::SetLeague(league.clone()));
                    let _ = craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SetPriceBook(
                        Box::new(engine.price_book.clone()),
                    ));
                    if !available_leagues.iter().any(|l| l == league.as_str()) {
                        available_leagues.push(league.clone());
                    }
                    let _ = engine.settings.save_atomic(settings_path);
                    tasks.try_spawn_price_fetch(false, league.clone());
                    *last_price_refresh = Instant::now();
                } else {
                    engine.settings.league = Some(league.clone());
                    let _ = engine.settings.save_atomic(settings_path);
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
                let _ = engine.settings.save_atomic(settings_path);
                let _ = build_req_tx.send(crate::build_worker::BuildReq::LoadFile(path));
            }
            WebCmd::LoadBuildCode { code, name } => {
                let _ = build_req_tx.send(crate::build_worker::BuildReq::LoadCode { code, name });
            }
            WebCmd::RefreshLocalBuilds => {
                let _ = build_req_tx.send(crate::build_worker::BuildReq::RefreshLocalBuilds);
            }
            WebCmd::EquipLastSimItem => {
                if let Some(sim) = last_item_sim {
                    let _ = build_req_tx.send(crate::build_worker::BuildReq::EquipItem {
                        slot: sim.card.slot.clone(),
                        item_text: sim.raw_item_text.clone(),
                        cursor: None,
                    });
                }
            }
            WebCmd::UndoBuildSwap => {
                let _ = build_req_tx.send(crate::build_worker::BuildReq::UndoLastSwap);
            }
            WebCmd::UndoAllBuildSwaps => {
                let _ = build_req_tx.send(crate::build_worker::BuildReq::UndoAllSwaps);
            }
            WebCmd::SaveBuildXml => {
                let _ = build_req_tx.send(crate::build_worker::BuildReq::SaveBuildXml);
            }
            WebCmd::ReloadBuildFromDisk => {
                let _ = build_req_tx.send(crate::build_worker::BuildReq::ReloadFromDisk);
            }
            WebCmd::OpenWeightedTrade { slot, max_price } => {
                let _ = build_req_tx.send(crate::build_worker::BuildReq::WeightedTrade {
                    slot,
                    league: league.clone(),
                    max_price,
                });
            }
            WebCmd::OAuthConnect => {
                let _ = build_req_tx.send(crate::build_worker::BuildReq::OAuthConnect);
            }
            WebCmd::OAuthDisconnect => {
                let _ = build_req_tx.send(crate::build_worker::BuildReq::OAuthDisconnect);
            }
            WebCmd::OAuthRefreshCharacters => {
                let _ = build_req_tx.send(crate::build_worker::BuildReq::OAuthRefreshCharacters);
            }
            WebCmd::OAuthImportCharacter(name) => {
                let _ = build_req_tx.send(crate::build_worker::BuildReq::OAuthImportCharacter(name));
            }
            WebCmd::SolveCraftClipboard { depth } => {
                *active_craft_depth = depth.clamp(2, 3);
                *next_craft_req_id = next_craft_req_id.wrapping_add(1).max(1);
                let text = read_clipboard_text().unwrap_or_default();
                let _ = craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SolveText {
                    req_id: *next_craft_req_id,
                    item_text: text,
                    depth: *active_craft_depth,
                    include_mdp: true,
                    auto_triggered: false,
                });
            }
            WebCmd::SolveCraftText { text, depth } => {
                *active_craft_depth = depth.clamp(2, 3);
                *next_craft_req_id = next_craft_req_id.wrapping_add(1).max(1);
                let _ = craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::SolveText {
                    req_id: *next_craft_req_id,
                    item_text: text,
                    depth: *active_craft_depth,
                    include_mdp: true,
                    auto_triggered: false,
                });
            }
            WebCmd::FetchCraftLiveComps { no_cache } => {
                let _ = craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::FetchLiveComps {
                    no_cache,
                });
            }
            WebCmd::WarmCraftSurface { slot_key } => {
                if !poe2_merchant::live_surface::is_live_surface_supported(&slot_key) {
                    tracing::info!(slot = %slot_key, "live surface not configured for slot");
                    continue;
                }
                let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
                    &tasks.state_dir, league,
                ));
                let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path);
                if rem_cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
                    tracing::info!(
                        slot = %slot_key,
                        cooldown_secs = rem_cd,
                        "skipping live Trade2 surface warm while cooldown is active"
                    );
                    if let Ok(mut s) = tasks.web_snap.lock() {
                        s.trade2_cooldown_secs = rem_cd;
                        if let Some(ref mut cl) = s.craft_lab {
                            cl.last_error = Some(format!(
                                "Trade2 cooling down ({}) — cannot warm {slot_key} surface yet",
                                poe2_merchant::format_cooldown_duration(rem_cd)
                            ));
                            cl.seq = cl.seq.saturating_add(1);
                        }
                    }
                    continue;
                }
                if tasks.trade2_sync_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    tracing::info!(
                        slot = %slot_key,
                        "skipping live Trade2 surface warm while another Trade2 sync is in flight"
                    );
                    if !tasks.surface_warm_in_flight.load(Ordering::Acquire)
                        && let Ok(mut s) = tasks.web_snap.lock()
                        && let Some(ref mut cl) = s.craft_lab
                    {
                        cl.last_error = Some(format!(
                            "Cannot warm {slot_key} surface — another Trade2 sync is already in progress"
                        ));
                        cl.seq = cl.seq.saturating_add(1);
                    }
                    continue;
                }
                if tasks.surface_warm_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    if let Ok(mut s) = tasks.web_snap.lock() {
                        s.surface_warming_slot = Some(slot_key.clone());
                    }
                    let flag_bg = Arc::clone(&tasks.surface_warm_in_flight);
                    let trade2_gate_bg = Arc::clone(&tasks.trade2_sync_in_flight);
                    let snap_bg = Arc::clone(&tasks.web_snap);
                    let craft_tx_bg = craft_req_tx.clone();
                    let state_dir_bg = tasks.state_dir.clone();
                    let league_bg = league.clone();
                    let rl_path_bg = rl_path.clone();
                    let slot_key_bg = slot_key.clone();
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
                            let session = poe2_win::credential::read_poe_session();
                            match poe2_merchant::live_surface::warm_slot_surface_with_cookie(
                                &slot_key_bg,
                                &league_bg,
                                &league_dir,
                                cpd,
                                epd,
                                true,
                                session.as_deref(),
                            ) {
                                Ok(surf) => {
                                    tracing::info!(
                                        slot = %surf.slot_key,
                                        listings = surf.listings.len(),
                                        "warmed live Trade2 slot surface"
                                    );
                                    let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path_bg);
                                    if let Ok(mut s) = snap_bg.lock() {
                                        s.trade2_cooldown_secs = rem_cd;
                                    }
                                    let _ = craft_tx_bg.send(
                                        crate::craft_lab_worker::CraftLabReq::ReloadSurface(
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
                                            crate::craft_lab_worker::CraftLabReq::SolveText {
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
                                        slot = %slot_key_bg,
                                        "failed to warm live Trade2 slot surface"
                                    );
                                    let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path_bg);
                                    if let Ok(mut s) = snap_bg.lock() {
                                        s.trade2_cooldown_secs = rem_cd;
                                        if let Some(ref mut cl) = s.craft_lab {
                                            cl.last_error = Some(format!(
                                                "Failed to warm {slot_key_bg} surface: {e}"
                                            ));
                                            cl.seq = cl.seq.saturating_add(1);
                                        }
                                    }
                                }
                            }
                        });
                    if let Err(e) = spawn_res {
                        tracing::warn!(error = %e, "failed to spawn surface warm thread");
                        if let Ok(mut s) = tasks.web_snap.lock() {
                            s.surface_warming_slot = None;
                            if let Some(ref mut cl) = s.craft_lab {
                                cl.last_error = Some(format!(
                                    "Failed to start {slot_key} surface warm: {e}"
                                ));
                                cl.seq = cl.seq.saturating_add(1);
                            }
                        }
                        tasks.surface_warm_in_flight.store(false, Ordering::Release);
                        tasks.trade2_sync_in_flight.store(false, Ordering::Release);
                    }
                } else {
                    tasks.trade2_sync_in_flight.store(false, Ordering::Release);
                }
            }
            WebCmd::MarkRepriceDone { id } => {
                if let Err(e) = crate::hud_cards::toggle_reprice_done_atomic(&tasks.state_dir, league, &id) {
                    tracing::warn!(error = %e, id = %id, "failed to save reprice_sheet.json done_ids");
                }
            }
            WebCmd::RefreshMerchantSheet { force } => {
                let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
                    &tasks.state_dir, league,
                ));
                let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path);
                if rem_cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
                    if let Ok(mut snap) = tasks.web_snap.lock() {
                        snap.trade2_cooldown_secs = rem_cd;
                        snap.merchant_status = Some(format!(
                            "Trade2 cooling down ({}) — showing cached sheet",
                            poe2_merchant::format_cooldown_duration(rem_cd)
                        ));
                    }
                    continue;
                }
                if tasks.trade2_sync_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    if !tasks.merchant_refresh_in_flight.load(Ordering::Acquire)
                        && let Ok(mut snap) = tasks.web_snap.lock()
                    {
                        snap.merchant_status =
                            Some("Waiting — another Trade2 sync is in progress".into());
                    }
                    continue;
                }
                if tasks.merchant_refresh_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    if let Ok(mut snap) = tasks.web_snap.lock() {
                        snap.merchant_refreshing = true;
                        snap.merchant_status = Some(if force {
                            "Force rescanning...".into()
                        } else {
                            "Refreshing...".into()
                        });
                    }
                    let trade_bg = Arc::clone(&tasks.trade);
                    trade_bg.set_session_cookie(poe2_win::credential::read_poe_session());
                    let snap_bg = Arc::clone(&tasks.web_snap);
                    let flag_bg = Arc::clone(&tasks.merchant_refresh_in_flight);
                    let trade2_gate_bg = Arc::clone(&tasks.trade2_sync_in_flight);
                    let rl_path_bg = rl_path.clone();
                    let opts = poe2_core::reprice::MerchantScanOptions {
                        league: league.clone(),
                        state_dir: tasks.state_dir.clone(),
                        data_dir: tasks.data_dir.clone(),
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
                                            crate::hud_cards::format_trade2_sync_status_error(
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
                        tasks.merchant_refresh_in_flight.store(false, Ordering::Release);
                        tasks.trade2_sync_in_flight.store(false, Ordering::Release);
                        if let Ok(mut snap) = tasks.web_snap.lock() {
                            snap.merchant_refreshing = false;
                            snap.merchant_status =
                                Some(format!("Refresh thread error: {e:#}"));
                        }
                    }
                } else {
                    tasks.trade2_sync_in_flight.store(false, Ordering::Release);
                }
            }
            WebCmd::RefreshLiveMerchantTabs => {
                let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
                    &tasks.state_dir, league,
                ));
                let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path);
                if rem_cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
                    if let Ok(mut snap) = tasks.web_snap.lock() {
                        snap.trade2_cooldown_secs = rem_cd;
                        snap.merchant_status = Some(format!(
                            "Trade2 cooling down ({}) — showing cached sheet",
                            poe2_merchant::format_cooldown_duration(rem_cd)
                        ));
                    }
                    continue;
                }
                if tasks.trade2_sync_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    if !tasks.merchant_refresh_in_flight.load(Ordering::Acquire)
                        && let Ok(mut snap) = tasks.web_snap.lock()
                    {
                        snap.merchant_status =
                            Some("Waiting — another Trade2 sync is in progress".into());
                    }
                    continue;
                }
                if tasks.merchant_refresh_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    let acct_hint = if let Ok(mut snap) = tasks.web_snap.lock() {
                        snap.merchant_refreshing = true;
                        snap.merchant_status = Some("Syncing live Trade2 tabs...".into());
                        snap.oauth_username.clone()
                    } else {
                        None
                    };
                    let snap_bg = Arc::clone(&tasks.web_snap);
                    let flag_bg = Arc::clone(&tasks.merchant_refresh_in_flight);
                    let trade2_gate_bg = Arc::clone(&tasks.trade2_sync_in_flight);
                    let rl_path_bg = rl_path.clone();
                    let sdir_bg = tasks.state_dir.clone();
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
                                            crate::hud_cards::format_trade2_sync_status_error(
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
                        tasks.merchant_refresh_in_flight.store(false, Ordering::Release);
                        tasks.trade2_sync_in_flight.store(false, Ordering::Release);
                        if let Ok(mut snap) = tasks.web_snap.lock() {
                            snap.merchant_refreshing = false;
                            snap.merchant_status =
                                Some(format!("Tab sync thread error: {e:#}"));
                        }
                    }
                } else {
                    tasks.trade2_sync_in_flight.store(false, Ordering::Release);
                }
            }
            WebCmd::AngeLogin => {
                tasks.ange_manually_signed_out.store(false, Ordering::Release);
                if tasks.ange_login_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    if let Ok(mut snap) = tasks.web_snap.lock() {
                        snap.ange_logging_in = true;
                        snap.ange_status = Some("Waiting for sign-in...".into());
                    }
                    let flag_bg = Arc::clone(&tasks.ange_login_in_flight);
                    let snap_bg = Arc::clone(&tasks.web_snap);
                    let league_bg = league.clone();
                    let state_dir_bg = tasks.state_dir.clone();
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
                        tasks.ange_login_in_flight.store(false, Ordering::Release);
                        if let Ok(mut snap) = tasks.web_snap.lock() {
                            snap.ange_logging_in = false;
                            snap.ange_status = Some(format!("Login thread error: {e:#}"));
                        }
                    }
                }
            }
            WebCmd::AngeLogout => {
                tasks.ange_manually_signed_out.store(true, Ordering::Release);
                if let Err(e) = poe2_win::credential::clear_poe_session() {
                    tracing::warn!(error = %e, "failed to clear Windows Credential entry");
                }
                if let Ok(mut snap) = tasks.web_snap.lock() {
                    snap.ange_connected = false;
                    snap.ange_logging_in = false;
                    snap.ange_refreshing = false;
                    snap.ange_status = Some("Signed out".into());
                    snap.ange_seq = snap.ange_seq.wrapping_add(1);
                }
            }
            WebCmd::RefreshAngeSales { force } => {
                tasks.spawn_ange_refresh(
                    league.clone(),
                    engine.price_book.ex_per_div,
                    engine.price_book.chaos_per_div,
                    force,
                );
            }
            WebCmd::ScanCraftStash { force } => {
                let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
                    &tasks.state_dir, league,
                ));
                let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path);
                if rem_cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
                    if let Ok(mut snap) = tasks.web_snap.lock() {
                        snap.trade2_cooldown_secs = rem_cd;
                        snap.craft_stash_status = Some(format!(
                            "Trade2 cooling down ({}) — showing cached sheet",
                            poe2_merchant::format_cooldown_duration(rem_cd)
                        ));
                    }
                    continue;
                }
                if tasks.trade2_sync_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    if !tasks.craft_stash_scan_in_flight.load(Ordering::Acquire)
                        && let Ok(mut snap) = tasks.web_snap.lock()
                    {
                        snap.craft_stash_status =
                            Some("Waiting — another Trade2 sync is in progress".into());
                    }
                    continue;
                }
                if tasks.craft_stash_scan_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    if let Ok(mut snap) = tasks.web_snap.lock() {
                        snap.craft_stash_scanning = true;
                        snap.craft_stash_status = Some(if force {
                            "Force rescanning Craft Stash...".into()
                        } else {
                            "Refreshing Craft Stash...".into()
                        });
                    }
                    let trade_bg = Arc::clone(&tasks.trade);
                    trade_bg.set_session_cookie(poe2_win::credential::read_poe_session());
                    let snap_bg = Arc::clone(&tasks.web_snap);
                    let flag_bg = Arc::clone(&tasks.craft_stash_scan_in_flight);
                    let trade2_gate_bg = Arc::clone(&tasks.trade2_sync_in_flight);
                    let rl_path_bg = rl_path.clone();
                    let opts = poe2_core::craft_stash::CraftStashScanOptions {
                        league: league.clone(),
                        state_dir: tasks.state_dir.clone(),
                        data_dir: tasks.data_dir.clone(),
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
                                            crate::hud_cards::format_trade2_sync_status_error(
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
                        tasks.craft_stash_scan_in_flight.store(false, Ordering::Release);
                        tasks.trade2_sync_in_flight.store(false, Ordering::Release);
                        if let Ok(mut snap) = tasks.web_snap.lock() {
                            snap.craft_stash_scanning = false;
                            snap.craft_stash_status =
                                Some(format!("Scan thread error: {e:#}"));
                        }
                    }
                } else {
                    tasks.trade2_sync_in_flight.store(false, Ordering::Release);
                }
            }
            WebCmd::ToggleCraftStashDone { id } => {
                if let Err(e) =
                    poe2_merchant::toggle_craft_stash_done_atomic(&tasks.state_dir, league, &id)
                {
                    tracing::warn!(error = %e, id = %id, "failed to save craft_stash_done.json");
                }
            }
            WebCmd::MarkCraftStashBatchDone { ids } => {
                if let Err(e) = poe2_merchant::mark_craft_stash_batch_done_atomic(
                    &tasks.state_dir, league, &ids,
                ) {
                    tracing::warn!(
                        error = %e,
                        count = ids.len(),
                        "failed to batch-save craft_stash_done.json"
                    );
                }
            }
            WebCmd::ScanClientLogTrades => {
                if tasks.trades_scan_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    let client_log_path = engine
                        .client_log
                        .as_ref()
                        .map(|t| t.path().to_path_buf())
                        .or_else(poe2_core::trades::discover_client_log_path);
                    let Some(log_path) = client_log_path else {
                        tasks.trades_scan_in_flight.store(false, Ordering::Release);
                        if let Ok(mut snap) = tasks.web_snap.lock() {
                            snap.trades_scanning = false;
                            snap.trades_status = Some(
                                "Client.txt not found — launch PoE2 or set POE2_CLIENT_TXT"
                                    .into(),
                            );
                            snap.trades_seq = snap.trades_seq.wrapping_add(1);
                        }
                        continue;
                    };
                    if let Ok(mut snap) = tasks.web_snap.lock() {
                        snap.trades_scanning = true;
                        snap.trades_status =
                            Some(format!("Scanning {}…", log_path.display()));
                    }
                    let snap_bg = Arc::clone(&tasks.web_snap);
                    let flag_bg = Arc::clone(&tasks.trades_scan_in_flight);
                    let league_bg = league.clone();
                    let state_dir_bg = tasks.state_dir.clone();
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
                        tasks.trades_scan_in_flight.store(false, Ordering::Release);
                        if let Ok(mut snap) = tasks.web_snap.lock() {
                            snap.trades_scanning = false;
                            snap.trades_status =
                                Some(format!("Scan thread error: {e:#}"));
                        }
                    }
                }
            }
            WebCmd::SetHudPob2Mode(on) => {
                *hud_pob2_upgrade_enabled = on;
                tracing::info!(
                    hud_pob2_upgrade_enabled = on,
                    "updated Ctrl+C HUD mode (default: Live Craft Solver)"
                );
            }
            WebCmd::UpdateItemFilters(cfg) => {
                let rules = cfg.rules.len();
                let active = cfg.rules.iter().filter(|r| r.enabled).count();
                engine.set_filter_config(cfg);
                tracing::info!(rules, active, "updated live item filter rules");
            }
            WebCmd::ClearFilterPins => {
                engine.clear_filter_pins();
                engine.last_scene = None;
            }
            WebCmd::Quit => {
                tracing::info!("shutting down PoE2 Crafting Bench worker");
                let _ = build_req_tx.send(crate::build_worker::BuildReq::Shutdown);
                let _ = craft_req_tx.send(crate::craft_lab_worker::CraftLabReq::Shutdown);
                if let Some(h) = hud.as_mut() {
                    h.clear();
                }
                *hud = None;
                return DrainOutcome::Quit;
            }
        }
        *last_snap_sync = Instant::now() - Duration::from_secs(5);
    }
    DrainOutcome::Continue { trigger_diag }
}
