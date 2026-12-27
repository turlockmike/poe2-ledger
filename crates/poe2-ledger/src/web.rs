//! Built-in loopback companion web app (`127.0.0.1:47821`) styled after PoE2's dark-gold UI:
//! - Stash Value Over Time (interactive SVG area chart from `history.jsonl`)
//! - Value Breakdown (interactive SVG donut chart by stash category)
//! - Snapshot Details (LIST / STASHES toggle, search, value filters, eye mute, sortable columns)
//! - Live HUD Colors, Thresholds & Size Customizer + PoE2 Stash Slot Simulator
//! - Live HUD Screenshot / Clean Game / Split Compare viewer + read-only Diag Folder Browser
//! - Per-Map Runs ledger (`runs.jsonl`) with expandable waystone/tablet/loot-delta drawers

use chrono::{DateTime, Utc};
use poe2_core::oauth::GggCharacterEntry;
use poe2_core::pob2_bridge::{BuildFileEntry, ItemSimOutcome, LoadedBuildSnapshot};
use poe2_core::item_filter::ItemFilterConfig;
use poe2_core::state::{HudTheme, MapRunRecord, PlayerState, Settings, StashHistoryPoint};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, UNIX_EPOCH};

const MAX_DIAG_FILE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_HEADER_LINES: usize = 64;
const MAX_CONCURRENT_HTTP_CLIENTS: usize = 16;
const SOCKET_TIMEOUT: Duration = Duration::from_secs(5);
const CACHE_NO_STORE: &str = "no-store";
const CACHE_ICON: &str = "public, max-age=86400, immutable";
const DASHBOARD_HTML: &str = include_str!("../ui/index.html");

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeUpdatePayload {
    pub theme: HudTheme,
    pub floor_div: f64,
}

fn default_true() -> bool {
    true
}

fn default_scan_key() -> String {
    "~".to_string()
}

fn default_glance_ms() -> u64 {
    50
}

fn default_auto_ms() -> u64 {
    200
}

fn default_oauth_port() -> u16 {
    47822
}

fn default_oauth_path() -> String {
    "/oauth/callback".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsUpdatePayload {
    pub league: String,
    pub language: String,
    #[serde(default = "default_scan_key")]
    pub scan_key: String,
    pub auto_stash: bool,
    pub auto_map_runs: bool,
    pub enable_rare_check: bool,
    #[serde(default = "default_true")]
    pub enable_ctrl_c_sim: bool,
    #[serde(default = "default_true")]
    pub enable_hideout_key: bool,
    #[serde(default = "default_true")]
    pub tooltip_cutout: bool,
    pub trade_in_person: bool,
    pub start_minimized: bool,
    #[serde(default = "default_glance_ms")]
    pub glance_interval_ms: u64,
    #[serde(default = "default_auto_ms")]
    pub auto_interval_ms: u64,
    pub price_refresh_minutes: u32,
    pub pob2_exe: Option<String>,
    pub pob2_build_xml: Option<String>,
    #[serde(default)]
    pub oauth_client_id: Option<String>,
    #[serde(default = "default_oauth_port")]
    pub oauth_redirect_port: u16,
    #[serde(default = "default_oauth_path")]
    pub oauth_redirect_path: String,
    #[serde(default)]
    pub bag_skip_left_cols: usize,
    #[serde(default)]
    pub hide_muted_stash: Option<bool>,
    #[serde(default)]
    pub craft_stash_min_gain_div: Option<f64>,
    #[serde(default, alias = "min_craft_net_div")]
    pub min_craft_net_div: Option<f64>,
    #[serde(default, alias = "keep_overlay_visible_when_unfocused")]
    pub keep_overlay_visible_when_unfocused: bool,
}

#[derive(Debug, Clone)]
pub enum WebCmd {
    TakeScreenshot,
    ToggleHud,
    RefreshPrices,
    OpenDiagFolder,
    OpenDataFolder,
    UpdateTheme(ThemeUpdatePayload),
    UpdateSettings(SettingsUpdatePayload),
    LoadBuildFile(PathBuf),
    LoadBuildCode { code: String, name: Option<String> },
    RefreshLocalBuilds,
    EquipLastSimItem,
    UndoBuildSwap,
    UndoAllBuildSwaps,
    SaveBuildXml,
    ReloadBuildFromDisk,
    OpenWeightedTrade { slot: String, max_price: Option<f64> },
    OAuthConnect,
    OAuthDisconnect,
    OAuthRefreshCharacters,
    OAuthImportCharacter(String),
    SolveCraftClipboard,
    SolveCraftText { text: String },
    FetchCraftLiveComps { no_cache: bool },
    RefreshCraftRecipes { no_cache: bool },
    MarkRepriceDone { id: String },
    RefreshMerchantSheet { force: bool },
    RefreshLiveMerchantTabs,
    AngeLogin,
    AngeLogout,
    RefreshAngeSales { force: bool },
    ScanCraftStash { force: bool },
    ToggleCraftStashDone { id: String },
    MarkCraftStashBatchDone { ids: Vec<String> },
    ScanClientLogTrades,
    SetHudPob2Mode(bool),
    UpdateItemFilters(ItemFilterConfig),
    ClearFilterPins,
    Quit,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CompanionSnapshot {
    pub league: String,
    pub ex_per_div: f64,
    pub chaos_per_div: f64,
    pub price_items: usize,
    pub prices_updated_at: Option<DateTime<Utc>>,
    pub prices_refreshing: bool,
    pub available_leagues: Vec<String>,
    pub hud_enabled: bool,
    pub hud_visible: bool,
    pub hud_pob2_upgrade_enabled: bool,
    pub poe_attached: bool,
    pub current_zone: Option<String>,
    pub last_draw_ms: Option<u64>,
    pub floor_div: f64,
    pub theme: HudTheme,
    pub settings: Settings,
    pub item_filters: ItemFilterConfig,
    pub diag_seq: u64,
    pub session_div_per_hr: f64,
    pub state: PlayerState,
    pub history: Vec<StashHistoryPoint>,
    pub recent_runs: Vec<MapRunRecord>,
    pub pob2_exe_detected: Option<String>,
    pub local_builds: Vec<BuildFileEntry>,
    pub active_build: Option<LoadedBuildSnapshot>,
    pub last_item_sim: Option<ItemSimOutcome>,
    pub build_status: Option<String>,
    pub oauth_connected: bool,
    pub oauth_username: Option<String>,
    pub oauth_characters: Vec<GggCharacterEntry>,
    pub oauth_busy: bool,
    pub craft_lab: Option<crate::craft_lab_worker::CraftLabSnapshot>,
    pub craft_stash_scanning: bool,
    pub craft_stash_status: Option<String>,
    pub craft_stash_seq: u64,
    pub merchant_refreshing: bool,
    pub merchant_status: Option<String>,
    pub merchant_seq: u64,
    pub trade2_cooldown_secs: u64,
    pub ange_connected: bool,
    pub ange_logging_in: bool,
    pub ange_refreshing: bool,
    pub ange_status: Option<String>,
    pub ange_seq: u64,
    pub trades_scanning: bool,
    pub trades_status: Option<String>,
    pub trades_seq: u64,
}

#[derive(Debug, Clone, Serialize)]
struct DiagFileEntry {
    name: String,
    size: u64,
    modified_ms: u64,
    kind: &'static str,
}

struct ActiveClientGuard(Arc<AtomicUsize>);

impl Drop for ActiveClientGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_client_slot(active: &Arc<AtomicUsize>) -> Option<ActiveClientGuard> {
    let mut cur = active.load(Ordering::Acquire);
    loop {
        if cur >= MAX_CONCURRENT_HTTP_CLIENTS {
            return None;
        }
        match active.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(ActiveClientGuard(Arc::clone(active))),
            Err(next) => cur = next,
        }
    }
}

pub fn spawn_companion_server(
    port: u16,
    state_dir: PathBuf,
    item_icons: Arc<HashMap<String, PathBuf>>,
    snapshot: Arc<Mutex<CompanionSnapshot>>,
    cmd_tx: mpsc::Sender<WebCmd>,
) -> anyhow::Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let actual_port = listener.local_addr()?.port();
    let active_clients = Arc::new(AtomicUsize::new(0));

    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let Some(slot_guard) = try_acquire_client_slot(&active_clients) else {
                let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                let _ = send_bytes(
                    &mut stream,
                    "503 Service Unavailable",
                    "application/json",
                    CACHE_NO_STORE,
                    br#"{"ok":false,"error":"too many concurrent requests"}"#,
                );
                continue;
            };
            let snap = Arc::clone(&snapshot);
            let icons = Arc::clone(&item_icons);
            let tx = cmd_tx.clone();
            let sdir = state_dir.clone();
            let _ = std::thread::Builder::new()
                .name("poe2-http-client".into())
                .spawn(move || {
                    let _guard = slot_guard;
                    let _ = handle_client(stream, actual_port, &sdir, &icons, &snap, &tx);
                });
        }
    });

    Ok(actual_port)
}

fn handle_client(
    mut stream: TcpStream,
    bound_port: u16,
    state_dir: &Path,
    item_icons: &HashMap<String, PathBuf>,
    snapshot: &Arc<Mutex<CompanionSnapshot>>,
    cmd_tx: &mpsc::Sender<WebCmd>,
) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(SOCKET_TIMEOUT));
    let _ = stream.set_write_timeout(Some(SOCKET_TIMEOUT));

    let mut reader = BufReader::new(stream.try_clone()?);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line)? == 0 {
        return Ok(());
    }

    let mut content_len: usize = 0;
    let mut host_header: Option<String> = None;
    let mut csrf_ok = false;
    let mut header_count: usize = 0;
    let mut hdr = String::new();

    loop {
        hdr.clear();
        let n = reader.read_line(&mut hdr)?;
        if n == 0 || hdr == "\r\n" || hdr == "\n" {
            break;
        }
        header_count += 1;
        if header_count > MAX_HEADER_LINES {
            return send_bytes(
                &mut stream,
                "431 Request Header Fields Too Large",
                "text/plain",
                CACHE_NO_STORE,
                b"Too many headers",
            );
        }
        if let Some((k, v)) = hdr.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("content-length") {
                match val.parse::<usize>() {
                    Ok(len) if len <= MAX_BODY_BYTES => content_len = len,
                    Ok(_) => {
                        return send_bytes(
                            &mut stream,
                            "413 Payload Too Large",
                            "application/json",
                            CACHE_NO_STORE,
                            br#"{"ok":false,"error":"payload too large"}"#,
                        );
                    }
                    Err(_) => {
                        return send_bytes(
                            &mut stream,
                            "400 Bad Request",
                            "application/json",
                            CACHE_NO_STORE,
                            br#"{"ok":false,"error":"invalid content-length"}"#,
                        );
                    }
                }
            } else if key.eq_ignore_ascii_case("host") {
                host_header = Some(val.to_string());
            } else if (key.eq_ignore_ascii_case("x-poe2-ledger")
                || key.eq_ignore_ascii_case("x-poe2-hud"))
                && val == "1"
            {
                csrf_ok = true;
            }
        }
    }

    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body)?;
    }

    let parts: Vec<&str> = req_line.split_whitespace().collect();
    let method = parts.first().copied().unwrap_or("GET");
    let raw_path = parts.get(1).copied().unwrap_or("/");
    let (path, query) = raw_path.split_once('?').unwrap_or((raw_path, ""));

    if method == "POST" && (!csrf_ok || !is_valid_loopback_host(host_header.as_deref(), bound_port))
    {
        return send_bytes(
            &mut stream,
            "403 Forbidden",
            "application/json",
            CACHE_NO_STORE,
            br#"{"ok":false,"error":"forbidden"}"#,
        );
    }

    match (method, path) {
        ("GET", "/") => send_bytes(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            CACHE_NO_STORE,
            DASHBOARD_HTML.as_bytes(),
        ),
        ("GET", "/api/data") => {
            let json = {
                let mut guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                guard.state.normalize_totals();
                // Strip the 5,000+ node passive tree preview (~537 KB) from the 1.8s polling payload
                // while keeping `active_build.tree` intact in-memory for GPUI and `/api/build-tree`.
                let saved_tree = guard.active_build.as_mut().and_then(|b| b.tree.take());
                let bytes = serde_json::to_vec(&*guard).unwrap_or_else(|_| b"{}".to_vec());
                if let (Some(b), Some(tree)) = (guard.active_build.as_mut(), saved_tree) {
                    b.tree = Some(tree);
                }
                bytes
            };
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                &json,
            )
        }
        ("GET", "/api/build-tree") => {
            let json = {
                let guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                let tree = guard.active_build.as_ref().and_then(|b| b.tree.as_ref());
                serde_json::to_vec(&tree).unwrap_or_else(|_| b"null".to_vec())
            };
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                &json,
            )
        }
        ("GET", "/api/settings") => {
            let json = {
                let guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                serde_json::to_vec(&guard.settings).unwrap_or_else(|_| b"{}".to_vec())
            };
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                &json,
            )
        }
        ("GET", "/api/theme") => {
            let json = {
                let guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                serde_json::to_vec(&guard.theme).unwrap_or_else(|_| b"{}".to_vec())
            };
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                &json,
            )
        }
        ("GET", "/api/div-icon.png") => {
            if let Some(p) = item_icons.get("Divine Orb")
                && let Ok(bytes) = std::fs::read(p)
            {
                let mime = icon_content_type(p);
                return send_bytes(&mut stream, "200 OK", mime, CACHE_ICON, &bytes);
            }
            send_bytes(
                &mut stream,
                "404 Not Found",
                "text/plain",
                CACHE_NO_STORE,
                b"Missing",
            )
        }
        ("GET", "/api/item-icon") => {
            let name = query_param(query, "name").unwrap_or_default();
            if let Some(p) = item_icons.get(&name)
                && let Ok(bytes) = std::fs::read(p)
            {
                let mime = icon_content_type(p);
                return send_bytes(&mut stream, "200 OK", mime, CACHE_ICON, &bytes);
            }
            send_bytes(
                &mut stream,
                "404 Not Found",
                "text/plain",
                CACHE_NO_STORE,
                b"Missing",
            )
        }
        ("GET", "/api/screenshot/hud.png") => {
            let p = state_dir.join("diag").join("latest_hud.png");
            match std::fs::read(&p) {
                Ok(bytes) => send_bytes(&mut stream, "200 OK", "image/png", CACHE_NO_STORE, &bytes),
                Err(_) => send_bytes(
                    &mut stream,
                    "404 Not Found",
                    "text/plain",
                    CACHE_NO_STORE,
                    b"None yet",
                ),
            }
        }
        ("GET", "/api/screenshot/raw.png") => {
            let p = state_dir.join("diag").join("latest.png");
            match std::fs::read(&p) {
                Ok(bytes) => send_bytes(&mut stream, "200 OK", "image/png", CACHE_NO_STORE, &bytes),
                Err(_) => send_bytes(
                    &mut stream,
                    "404 Not Found",
                    "text/plain",
                    CACHE_NO_STORE,
                    b"None yet",
                ),
            }
        }
        ("GET", "/api/diag-files") => {
            let files = list_diag_files(state_dir);
            let json = serde_json::to_vec(&files).unwrap_or_else(|_| b"[]".to_vec());
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                &json,
            )
        }
        ("GET", "/api/diag-file") => serve_diag_file(&mut stream, state_dir, query),
        ("POST", "/api/screenshot") => {
            let _ = cmd_tx.send(WebCmd::TakeScreenshot);
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                br#"{"ok":true}"#,
            )
        }
        ("POST", "/api/toggle") => {
            {
                let mut guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                guard.hud_enabled = !guard.hud_enabled;
            }
            let _ = cmd_tx.send(WebCmd::ToggleHud);
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                br#"{"ok":true}"#,
            )
        }
        ("POST", "/api/refresh-prices") => {
            {
                let mut guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                guard.prices_refreshing = true;
            }
            let _ = cmd_tx.send(WebCmd::RefreshPrices);
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                br#"{"ok":true}"#,
            )
        }
        ("POST", "/api/open-diag") => {
            let _ = cmd_tx.send(WebCmd::OpenDiagFolder);
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                br#"{"ok":true}"#,
            )
        }
        ("POST", "/api/theme") => {
            let Ok(mut payload) = serde_json::from_slice::<ThemeUpdatePayload>(&body) else {
                return send_bytes(
                    &mut stream,
                    "400 Bad Request",
                    "application/json",
                    CACHE_NO_STORE,
                    br#"{"ok":false,"error":"malformed json"}"#,
                );
            };
            if let Err(msg) = validate_and_normalize_theme_payload(&mut payload) {
                let err_json = serde_json::json!({"ok": false, "error": msg}).to_string();
                return send_bytes(
                    &mut stream,
                    "400 Bad Request",
                    "application/json",
                    CACHE_NO_STORE,
                    err_json.as_bytes(),
                );
            }
            {
                let mut guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                guard.theme = payload.theme.clone();
                guard.floor_div = payload.floor_div;
            }
            let _ = cmd_tx.send(WebCmd::UpdateTheme(payload));
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                br#"{"ok":true}"#,
            )
        }
        ("POST", "/api/settings") => {
            let Ok(mut payload) = serde_json::from_slice::<SettingsUpdatePayload>(&body) else {
                return send_bytes(
                    &mut stream,
                    "400 Bad Request",
                    "application/json",
                    CACHE_NO_STORE,
                    br#"{"ok":false,"error":"malformed json"}"#,
                );
            };
            if let Err(msg) = validate_and_normalize_settings(&mut payload) {
                let err_json = serde_json::json!({"ok": false, "error": msg}).to_string();
                return send_bytes(
                    &mut stream,
                    "400 Bad Request",
                    "application/json",
                    CACHE_NO_STORE,
                    err_json.as_bytes(),
                );
            }
            {
                let mut guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                let league_changed = guard.league != payload.league;
                guard.settings.league = Some(payload.league.clone());
                guard.settings.language = payload.language.clone();
                guard.settings.scan_key = payload.scan_key.clone();
                guard.settings.auto_stash = payload.auto_stash;
                guard.settings.auto_map_runs = payload.auto_map_runs;
                guard.settings.enable_rare_check = payload.enable_rare_check;
                guard.settings.enable_ctrl_c_sim = payload.enable_ctrl_c_sim;
                guard.settings.enable_hideout_key = payload.enable_hideout_key;
                guard.settings.tooltip_cutout = payload.tooltip_cutout;
                guard.settings.trade_in_person = payload.trade_in_person;
                guard.settings.start_minimized = payload.start_minimized;
                guard.settings.keep_overlay_visible_when_unfocused =
                    payload.keep_overlay_visible_when_unfocused;
                guard.settings.glance_interval_seconds =
                    payload.glance_interval_ms as f64 / 1000.0;
                guard.settings.auto_interval_seconds = payload.auto_interval_ms as f64 / 1000.0;
                guard.settings.price_refresh_minutes = payload.price_refresh_minutes;
                guard.settings.pob2_exe = payload.pob2_exe.clone();
                guard.settings.pob2_build_xml = payload.pob2_build_xml.clone();
                guard.settings.oauth_client_id = payload.oauth_client_id.clone();
                guard.settings.oauth_redirect_port = payload.oauth_redirect_port;
                guard.settings.oauth_redirect_path = payload.oauth_redirect_path.clone();
                guard.settings.bag_skip_left_cols = payload.bag_skip_left_cols.min(6);
                if let Some(hide) = payload.hide_muted_stash {
                    guard.settings.hide_muted_stash = hide;
                }
                if let Some(min_gain) = payload.craft_stash_min_gain_div
                    && min_gain.is_finite()
                    && min_gain >= 0.0
                {
                    guard.settings.craft_stash_min_gain_div = min_gain;
                }
                if let Some(min_net) = payload.min_craft_net_div
                    && min_net.is_finite()
                    && min_net >= 0.0
                {
                    guard.settings.min_craft_net_div = min_net;
                }
                if league_changed {
                    guard.league = payload.league.clone();
                    guard.prices_refreshing = true;
                    guard.prices_updated_at = None;
                }
            }
            let _ = cmd_tx.send(WebCmd::UpdateSettings(payload));
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                br#"{"ok":true}"#,
            )
        }
        ("GET", "/api/item-filters") => {
            let body = {
                let guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                serde_json::to_vec(&guard.item_filters).unwrap_or_else(|_| b"{}".to_vec())
            };
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json; charset=utf-8",
                CACHE_NO_STORE,
                &body,
            )
        }
        ("POST", "/api/item-filters") => {
            let mut cfg: ItemFilterConfig = match serde_json::from_slice(&body) {
                Ok(p) => p,
                Err(e) => {
                    let msg = serde_json::json!({"ok": false, "error": format!("Invalid item-filters JSON: {e}")}).to_string();
                    return send_bytes(
                        &mut stream,
                        "400 Bad Request",
                        "application/json",
                        CACHE_NO_STORE,
                        msg.as_bytes(),
                    );
                }
            };
            cfg.normalize();
            {
                let mut guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                guard.item_filters = cfg.clone();
            }
            let _ = cmd_tx.send(WebCmd::UpdateItemFilters(cfg));
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                br#"{"ok":true}"#,
            )
        }
        ("POST", "/api/item-filters/clear-pins") => {
            let _ = cmd_tx.send(WebCmd::ClearFilterPins);
            send_bytes(
                &mut stream,
                "200 OK",
                "application/json",
                CACHE_NO_STORE,
                br#"{"ok":true}"#,
            )
        }
        _ => send_bytes(
            &mut stream,
            "404 Not Found",
            "text/plain",
            CACHE_NO_STORE,
            b"Not Found",
        ),
    }
}

fn icon_content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("webp") => "image/webp",
        Some("jpg" | "jpeg") => "image/jpeg",
        _ => "image/png",
    }
}

fn is_valid_loopback_host(host: Option<&str>, port: u16) -> bool {
    let Some(h) = host else {
        return false;
    };
    let low = h.trim().to_ascii_lowercase();
    low == "127.0.0.1"
        || low == "localhost"
        || low == format!("127.0.0.1:{port}")
        || low == format!("localhost:{port}")
}

fn is_valid_hex_color(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(u8::is_ascii_hexdigit)
}

pub(crate) fn validate_and_normalize_theme_payload(
    p: &mut ThemeUpdatePayload,
) -> Result<(), &'static str> {
    if !p.floor_div.is_finite() || p.floor_div < 0.0 {
        return Err("floorDiv must be a finite number >= 0");
    }
    let t = &mut p.theme;
    if !t.unit_hint_min_div.is_finite() || t.unit_hint_min_div < 0.0 {
        return Err("unitHintMinDiv must be a finite number >= 0");
    }

    if !t.tiers.is_empty() {
        if t.tiers.len() > poe2_core::state::MAX_HUD_TIERS {
            return Err("too many tiers (maximum 10)");
        }
        let mut prev_min = -1.0f64;
        for (idx, tier) in t.tiers.iter_mut().enumerate() {
            tier.label = tier.label.trim().to_string();
            if tier.label.is_empty()
                || tier.label.chars().count() > 28
                || tier.label.chars().any(char::is_control)
            {
                return Err("tier label must be 1..=28 printable characters");
            }
            if !tier.min_div.is_finite() || tier.min_div < 0.0 {
                return Err("tier threshold must be a finite number >= 0");
            }
            if idx == 0 {
                tier.min_div = 0.0;
                prev_min = 0.0;
            } else {
                if tier.min_div <= prev_min {
                    return Err("tier thresholds must be strictly increasing");
                }
                prev_min = tier.min_div;
            }
            if !is_valid_hex_color(&tier.color) {
                return Err("tier color must be a valid #RRGGBB hex value");
            }
            tier.color = tier.color.to_ascii_lowercase();
            if !tier.size.is_finite() || !(8.0..=24.0).contains(&tier.size) {
                return Err("tier font size must be between 8 and 24 px");
            }
        }
        t.sync_legacy_fields();
        return Ok(());
    }

    // Legacy 3-tier payload fallback
    if !t.mid_threshold_div.is_finite()
        || t.mid_threshold_div < 0.0
        || !t.high_threshold_div.is_finite()
        || t.high_threshold_div < t.mid_threshold_div
    {
        return Err("invalid legacy thresholds");
    }
    if !t.low_size.is_finite()
        || !(8.0..=24.0).contains(&t.low_size)
        || !t.mid_size.is_finite()
        || !(8.0..=24.0).contains(&t.mid_size)
        || !t.high_size.is_finite()
        || !(8.0..=24.0).contains(&t.high_size)
    {
        return Err("font sizes must be between 8 and 24 px");
    }
    if !is_valid_hex_color(&t.low_color)
        || !is_valid_hex_color(&t.mid_color)
        || !is_valid_hex_color(&t.high_color)
    {
        return Err("colors must be valid #RRGGBB hex values");
    }
    t.low_color = t.low_color.to_ascii_lowercase();
    t.mid_color = t.mid_color.to_ascii_lowercase();
    t.high_color = t.high_color.to_ascii_lowercase();
    t.tiers = t.effective_tiers();
    Ok(())
}

fn normalize_optional_path(val: Option<String>) -> Result<Option<String>, &'static str> {
    let Some(raw) = val else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > 1024 || trimmed.chars().any(char::is_control) {
        return Err("invalid path value");
    }
    Ok(Some(trimmed.to_string()))
}

fn validate_and_normalize_settings(p: &mut SettingsUpdatePayload) -> Result<(), &'static str> {
    p.league = p.league.trim().to_string();
    if p.league.is_empty()
        || p.league.chars().count() > 64
        || p.league.chars().any(char::is_control)
    {
        return Err("league must be 1..=64 printable characters");
    }
    p.language = p.language.trim().to_ascii_lowercase();
    if !matches!(p.language.as_str(), "en" | "de") {
        return Err("language must be 'en' or 'de'");
    }
    p.scan_key = poe2_win::input::ScanKey::parse(&p.scan_key)
        .as_str()
        .to_string();
    if !(40..=500).contains(&p.glance_interval_ms) {
        return Err("glanceIntervalMs must be between 40 and 500");
    }
    if !(100..=2000).contains(&p.auto_interval_ms) {
        return Err("autoIntervalMs must be between 100 and 2000");
    }
    if !(1..=60).contains(&p.price_refresh_minutes) {
        return Err("priceRefreshMinutes must be between 1 and 60");
    }
    p.pob2_exe = normalize_optional_path(p.pob2_exe.take())?;
    p.pob2_build_xml = normalize_optional_path(p.pob2_build_xml.take())?;
    p.oauth_client_id = p
        .oauth_client_id
        .take()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(ref cid) = p.oauth_client_id
        && (cid.chars().count() > 128 || cid.chars().any(char::is_control))
    {
        return Err("oauthClientId must be printable and <= 128 characters");
    }
    if p.oauth_redirect_port == 0 {
        p.oauth_redirect_port = default_oauth_port();
    }
    let clean_path = p.oauth_redirect_path.trim().to_string();
    p.oauth_redirect_path = if clean_path.is_empty() || clean_path.starts_with('/') {
        clean_path
    } else {
        format!("/{clean_path}")
    };
    Ok(())
}

fn list_diag_files(state_dir: &Path) -> Vec<DiagFileEntry> {
    let diag_dir = state_dir.join("diag");
    let Ok(entries) = std::fs::read_dir(&diag_dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !is_safe_diag_basename(&name) {
            continue;
        }
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
            .unwrap_or(0);
        let kind = match Path::new(&name)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("png" | "jpg" | "jpeg" | "webp") => "image",
            Some("json" | "jsonl") => "json",
            _ => "other",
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

fn serve_diag_file(stream: &mut TcpStream, state_dir: &Path, query: &str) -> std::io::Result<()> {
    let name = query_param(query, "name").unwrap_or_default();
    if !is_safe_diag_basename(&name) {
        return send_bytes(
            stream,
            "400 Bad Request",
            "text/plain",
            CACHE_NO_STORE,
            b"Invalid filename",
        );
    }

    let diag_dir = state_dir.join("diag");
    let target = diag_dir.join(&name);
    let (Ok(canon_dir), Ok(canon_target)) =
        (std::fs::canonicalize(&diag_dir), std::fs::canonicalize(&target))
    else {
        return send_bytes(
            stream,
            "404 Not Found",
            "text/plain",
            CACHE_NO_STORE,
            b"Not Found",
        );
    };
    if canon_target.parent() != Some(canon_dir.as_path()) {
        return send_bytes(
            stream,
            "400 Bad Request",
            "text/plain",
            CACHE_NO_STORE,
            b"Invalid path",
        );
    }

    let Ok(file) = File::open(&canon_target) else {
        return send_bytes(
            stream,
            "404 Not Found",
            "text/plain",
            CACHE_NO_STORE,
            b"Not Found",
        );
    };
    let Ok(meta) = file.metadata() else {
        return send_bytes(
            stream,
            "404 Not Found",
            "text/plain",
            CACHE_NO_STORE,
            b"Not Found",
        );
    };
    if !meta.is_file() {
        return send_bytes(
            stream,
            "404 Not Found",
            "text/plain",
            CACHE_NO_STORE,
            b"Not Found",
        );
    }
    if meta.len() > MAX_DIAG_FILE_BYTES {
        return send_bytes(
            stream,
            "413 Payload Too Large",
            "text/plain",
            CACHE_NO_STORE,
            b"File exceeds 20 MB limit",
        );
    }

    let mut bytes = Vec::with_capacity(meta.len().min(MAX_DIAG_FILE_BYTES) as usize);
    if file
        .take(MAX_DIAG_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return send_bytes(
            stream,
            "500 Internal Server Error",
            "text/plain",
            CACHE_NO_STORE,
            b"Read error",
        );
    }
    if bytes.len() as u64 > MAX_DIAG_FILE_BYTES {
        return send_bytes(
            stream,
            "413 Payload Too Large",
            "text/plain",
            CACHE_NO_STORE,
            b"File exceeds 20 MB limit",
        );
    }

    let content_type = match Path::new(&name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("json") => "application/json; charset=utf-8",
        Some("jsonl") => "application/x-ndjson; charset=utf-8",
        _ => "text/plain; charset=utf-8",
    };

    send_bytes(stream, "200 OK", content_type, CACHE_NO_STORE, &bytes)
}

fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("");
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn is_safe_diag_basename(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with('.')
        || name.ends_with(' ')
        || name.contains("..")
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.contains(':')
        || is_windows_reserved_device_name(name)
    {
        return false;
    }
    let mut comps = Path::new(name).components();
    matches!((comps.next(), comps.next()), (Some(Component::Normal(_)), None))
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == key
        {
            return Some(url_decode(v));
        }
    }
    None
}

fn send_bytes(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    cache_control: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: {cache_control}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        } else if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_settings_payload() -> SettingsUpdatePayload {
        SettingsUpdatePayload {
            league: "Standard".to_string(),
            language: "en".to_string(),
            scan_key: "~".to_string(),
            auto_stash: true,
            auto_map_runs: true,
            enable_rare_check: true,
            enable_ctrl_c_sim: true,
            enable_hideout_key: true,
            tooltip_cutout: true,
            trade_in_person: false,
            start_minimized: false,
            glance_interval_ms: 50,
            auto_interval_ms: 200,
            price_refresh_minutes: 5,
            pob2_exe: None,
            pob2_build_xml: None,
            oauth_client_id: None,
            oauth_redirect_port: 47822,
            oauth_redirect_path: "/oauth/callback".to_string(),
            bag_skip_left_cols: 0,
            hide_muted_stash: None,
            craft_stash_min_gain_div: None,
            min_craft_net_div: None,
            keep_overlay_visible_when_unfocused: false,
        }
    }

    #[test]
    fn settings_validation_accepts_and_normalizes_valid_payload() {
        let mut p = valid_settings_payload();
        p.league = "  Dawn of the Hunt  ".to_string();
        p.language = " DE ".to_string();
        p.pob2_exe = Some("   ".to_string());
        p.pob2_build_xml = Some("  build.xml  ".to_string());
        assert!(validate_and_normalize_settings(&mut p).is_ok());
        assert_eq!(p.league, "Dawn of the Hunt");
        assert_eq!(p.language, "de");
        assert_eq!(p.pob2_exe, None);
        assert_eq!(p.pob2_build_xml.as_deref(), Some("build.xml"));
    }

    #[test]
    fn settings_validation_rejects_invalid_fields() {
        let mut empty_league = valid_settings_payload();
        empty_league.league = "   ".to_string();
        assert!(validate_and_normalize_settings(&mut empty_league).is_err());

        let mut long_league = valid_settings_payload();
        long_league.league = "A".repeat(65);
        assert!(validate_and_normalize_settings(&mut long_league).is_err());

        let mut bad_lang = valid_settings_payload();
        bad_lang.language = "fr".to_string();
        assert!(validate_and_normalize_settings(&mut bad_lang).is_err());

        let mut bad_glance = valid_settings_payload();
        bad_glance.glance_interval_ms = 20;
        assert!(validate_and_normalize_settings(&mut bad_glance).is_err());

        let mut bad_auto = valid_settings_payload();
        bad_auto.auto_interval_ms = 5000;
        assert!(validate_and_normalize_settings(&mut bad_auto).is_err());

        let mut bad_refresh = valid_settings_payload();
        bad_refresh.price_refresh_minutes = 0;
        assert!(validate_and_normalize_settings(&mut bad_refresh).is_err());

        let mut ctrl_path = valid_settings_payload();
        ctrl_path.pob2_exe = Some("pob2.exe\n--bad".to_string());
        assert!(validate_and_normalize_settings(&mut ctrl_path).is_err());
    }

    #[test]
    fn client_slot_cap_enforced_and_released_on_drop() {
        let active = Arc::new(AtomicUsize::new(0));
        let mut guards = Vec::new();
        for _ in 0..MAX_CONCURRENT_HTTP_CLIENTS {
            let g = try_acquire_client_slot(&active).expect("slot available");
            guards.push(g);
        }
        assert_eq!(active.load(Ordering::Acquire), MAX_CONCURRENT_HTTP_CLIENTS);
        assert!(try_acquire_client_slot(&active).is_none());

        guards.pop();
        assert_eq!(
            active.load(Ordering::Acquire),
            MAX_CONCURRENT_HTTP_CLIENTS - 1
        );
        let extra = try_acquire_client_slot(&active).expect("slot freed on drop");
        drop(extra);
        drop(guards);
        assert_eq!(active.load(Ordering::Acquire), 0);
    }

    fn send_http(port: u16, req: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream.write_all(req.as_bytes()).expect("write");
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut resp = String::new();
        stream.read_to_string(&mut resp).expect("read");
        resp
    }

    #[test]
    fn settings_and_refresh_endpoints_update_snapshot_and_emit_cmds() {
        let snap = Arc::new(Mutex::new(CompanionSnapshot {
            league: "Standard".to_string(),
            ..Default::default()
        }));
        let (tx, rx) = mpsc::channel();
        let port = spawn_companion_server(
            0,
            std::env::temp_dir(),
            Arc::new(HashMap::new()),
            Arc::clone(&snap),
            tx,
        )
        .expect("spawn server");

        // Missing CSRF header -> 403
        let r403 = send_http(
            port,
            &format!(
                "POST /api/refresh-prices HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\n\r\n"
            ),
        );
        assert!(r403.starts_with("HTTP/1.1 403 Forbidden"));

        // Valid refresh -> 200 and sets prices_refreshing immediately
        let r_ref = send_http(
            port,
            &format!(
                "POST /api/refresh-prices HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Poe2-Ledger: 1\r\nContent-Length: 0\r\n\r\n"
            ),
        );
        assert!(r_ref.starts_with("HTTP/1.1 200 OK"));
        assert!(snap.lock().unwrap().prices_refreshing);
        assert!(matches!(rx.try_recv(), Ok(WebCmd::RefreshPrices)));

        // Invalid settings -> 400
        let bad_body = serde_json::json!({"league": "", "language": "en", "autoStash": true, "autoRitual": true, "autoMapRuns": true, "enableRareCheck": true, "tradeInPerson": false, "startMinimized": false, "glanceIntervalMs": 50, "autoIntervalMs": 200, "priceRefreshMinutes": 5}).to_string();
        let r400 = send_http(
            port,
            &format!(
                "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Poe2-Ledger: 1\r\nContent-Length: {}\r\n\r\n{bad_body}",
                bad_body.len()
            ),
        );
        assert!(r400.starts_with("HTTP/1.1 400 Bad Request"));

        // Valid settings with new league -> 200, snapshot updated, WebCmd::UpdateSettings emitted
        let mut p = valid_settings_payload();
        p.league = "Dawn of the Hunt".to_string();
        p.language = "de".to_string();
        p.glance_interval_ms = 80;
        p.auto_interval_ms = 400;
        p.price_refresh_minutes = 10;
        p.start_minimized = true;
        let ok_body = serde_json::to_string(&p).expect("serialize");
        let r200 = send_http(
            port,
            &format!(
                "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Poe2-Ledger: 1\r\nContent-Length: {}\r\n\r\n{ok_body}",
                ok_body.len()
            ),
        );
        assert!(r200.starts_with("HTTP/1.1 200 OK"));
        {
            let guard = snap.lock().unwrap();
            assert_eq!(guard.league, "Dawn of the Hunt");
            assert_eq!(guard.settings.language, "de");
            assert_eq!(guard.settings.price_refresh_minutes, 10);
            assert!(guard.settings.start_minimized);
            assert!(guard.prices_refreshing);
        }
        assert!(matches!(rx.try_recv(), Ok(WebCmd::UpdateSettings(_))));
    }

    #[test]
    fn theme_endpoint_supports_dynamic_add_delete_tiers_and_rejects_invalid() {
        let snap = Arc::new(Mutex::new(CompanionSnapshot {
            league: "Standard".to_string(),
            ..Default::default()
        }));
        let (tx, rx) = mpsc::channel();
        let port = spawn_companion_server(
            0,
            std::env::temp_dir(),
            Arc::new(HashMap::new()),
            Arc::clone(&snap),
            tx,
        )
        .expect("spawn server");

        let post_theme = |body: &str| {
            send_http(
                port,
                &format!(
                    "POST /api/theme HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Poe2-Ledger: 1\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                ),
            )
        };

        // 1. Add custom 5-tier theme -> 200 OK and snapshot + legacy fields sync
        let five_body = serde_json::json!({
            "floorDiv": 0.05,
            "theme": {
                "unitHintMinDiv": 0.25,
                "tiers": [
                    { "label": "Low", "minDiv": 0.0, "color": "#8F96A3", "size": 9.5 },
                    { "label": "Mid", "minDiv": 0.5, "color": "#E6D28A", "size": 11.0 },
                    { "label": "High", "minDiv": 2.0, "color": "#63E6BE", "size": 12.5 },
                    { "label": "Mega", "minDiv": 10.0, "color": "#5EC8FF", "size": 14.0 },
                    { "label": "Mirror", "minDiv": 50.0, "color": "#F472FF", "size": 16.0 }
                ]
            }
        })
        .to_string();
        let r5 = post_theme(&five_body);
        assert!(r5.starts_with("HTTP/1.1 200 OK"), "unexpected resp: {r5}");
        {
            let guard = snap.lock().unwrap();
            assert_eq!(guard.theme.tiers.len(), 5);
            assert_eq!(guard.theme.tiers[4].color, "#f472ff");
            assert_eq!(guard.theme.high_color, "#f472ff");
            assert!((guard.theme.high_threshold_div - 50.0).abs() < 1e-6);
            assert!((guard.floor_div - 0.05).abs() < 1e-6);
        }
        assert!(matches!(rx.try_recv(), Ok(WebCmd::UpdateTheme(_))));

        // 2. Delete thresholds down to 1 base tier -> 200 OK
        let one_body = serde_json::json!({
            "floorDiv": 0.0,
            "theme": {
                "unitHintMinDiv": 0.25,
                "tiers": [
                    { "label": "All", "minDiv": 0.0, "color": "#ffd45c", "size": 12.0 }
                ]
            }
        })
        .to_string();
        let r1 = post_theme(&one_body);
        assert!(r1.starts_with("HTTP/1.1 200 OK"), "unexpected resp: {r1}");
        assert_eq!(snap.lock().unwrap().theme.tiers.len(), 1);
        assert!(matches!(rx.try_recv(), Ok(WebCmd::UpdateTheme(_))));

        // 3. Reject non-increasing thresholds -> 400 Bad Request
        let dup_body = serde_json::json!({
            "floorDiv": 0.0,
            "theme": {
                "unitHintMinDiv": 0.25,
                "tiers": [
                    { "label": "Low", "minDiv": 0.0, "color": "#adb0ba", "size": 10.0 },
                    { "label": "Mid", "minDiv": 5.0, "color": "#fff078", "size": 12.0 },
                    { "label": "High", "minDiv": 5.0, "color": "#4df273", "size": 14.0 }
                ]
            }
        })
        .to_string();
        assert!(post_theme(&dup_body).starts_with("HTTP/1.1 400 Bad Request"));

        // 4. Reject > 10 tiers -> 400 Bad Request
        let eleven: Vec<_> = (0..11)
            .map(|i| {
                serde_json::json!({
                    "label": format!("T{i}"),
                    "minDiv": i as f64,
                    "color": "#ffffff",
                    "size": 12.0
                })
            })
            .collect();
        let over_body = serde_json::json!({
            "floorDiv": 0.0,
            "theme": { "unitHintMinDiv": 0.25, "tiers": eleven }
        })
        .to_string();
        assert!(post_theme(&over_body).starts_with("HTTP/1.1 400 Bad Request"));

        // 5. Reject invalid hex color or blank label -> 400 Bad Request
        let bad_hex = serde_json::json!({
            "floorDiv": 0.0,
            "theme": {
                "unitHintMinDiv": 0.25,
                "tiers": [{ "label": "Low", "minDiv": 0.0, "color": "#GGGGGG", "size": 10.0 }]
            }
        })
        .to_string();
        assert!(post_theme(&bad_hex).starts_with("HTTP/1.1 400 Bad Request"));

        let bad_lbl = serde_json::json!({
            "floorDiv": 0.0,
            "theme": {
                "unitHintMinDiv": 0.25,
                "tiers": [{ "label": "   ", "minDiv": 0.0, "color": "#ffffff", "size": 10.0 }]
            }
        })
        .to_string();
        assert!(post_theme(&bad_lbl).starts_with("HTTP/1.1 400 Bad Request"));

        // 6. Legacy 3-tier payload without `tiers` still succeeds and populates 3 tiers
        let legacy_body = serde_json::json!({
            "floorDiv": 0.0,
            "theme": {
                "midThresholdDiv": 1.0,
                "highThresholdDiv": 5.0,
                "lowColor": "#adb0ba",
                "midColor": "#fff078",
                "highColor": "#4df273",
                "lowSize": 10.0,
                "midSize": 12.0,
                "highSize": 13.5,
                "unitHintMinDiv": 0.25
            }
        })
        .to_string();
        assert!(post_theme(&legacy_body).starts_with("HTTP/1.1 200 OK"));
        assert_eq!(snap.lock().unwrap().theme.tiers.len(), 3);
    }

    #[test]
    fn ui_html_embeds_all_theme_presets_and_threshold_controls() {
        for preset in [
            "default:",
            "lootfilter:",
            "mirror:",
            "contrast:",
            "emerald:",
            "ice:",
            "vaal:",
            "breach:",
            "solar:",
            "colorblind:",
        ] {
            assert!(
                DASHBOARD_HTML.contains(preset),
                "missing theme preset {preset} in ui/index.html"
            );
        }
        assert!(DASHBOARD_HTML.contains("id=\"btnAddTier\""));
        assert!(DASHBOARD_HTML.contains("id=\"cardAddTier\""));
        assert!(DASHBOARD_HTML.contains("function addThemeTier()"));
        assert!(DASHBOARD_HTML.contains("function removeThemeTier("));
        assert!(DASHBOARD_HTML.contains("visibilitychange"));
        assert!(DASHBOARD_HTML.contains("if (!document.hidden) poll(false)"));
    }

    #[test]
    fn api_data_omits_build_tree_and_serves_build_tree_settings_theme_endpoints() {
        use poe2_core::pob2_bridge::{BuildTreePreview, TreePreviewNode};

        let nodes: Vec<TreePreviewNode> = (0..5_000u32)
            .map(|id| TreePreviewNode {
                id,
                x: id as f32 * 1.5,
                y: id as f32 * -0.5,
                kind: (id % 4) as u8,
                allocated: id < 100,
                name: format!("Passive Node {id}"),
            })
            .collect();
        let build = LoadedBuildSnapshot {
            build_id: "b1".into(),
            name: "Spectre Witch".into(),
            class: "Witch".into(),
            ascendancy: "Infernalist".into(),
            level: 95,
            tree: Some(BuildTreePreview {
                tree_version: "1_0".into(),
                min_x: 0.0,
                min_y: -2500.0,
                max_x: 7500.0,
                max_y: 0.0,
                nodes,
                allocated_edges: vec![(0, 1), (1, 2)],
            }),
            ..Default::default()
        };

        let mut st = PlayerState {
            league: "Conquerors of Wraeclast".into(),
            stash_total_div: -0.0,
            inventory_total_div: -0.0,
            ..Default::default()
        };
        st.stash.insert(
            "currency".into(),
            poe2_core::state::StashTabState {
                kind: "currency".into(),
                seen_at: Utc::now(),
                total_div: -0.0,
                items: Vec::new(),
            },
        );

        let snap = Arc::new(Mutex::new(CompanionSnapshot {
            league: "Conquerors of Wraeclast".into(),
            state: st,
            active_build: Some(build),
            ..Default::default()
        }));
        let (tx, _rx) = mpsc::channel();
        let port = spawn_companion_server(
            0,
            std::env::temp_dir(),
            Arc::new(HashMap::new()),
            Arc::clone(&snap),
            tx,
        )
        .expect("spawn server");

        fn split_body(resp: &str) -> (&str, &str) {
            resp.split_once("\r\n\r\n").expect("http response split")
        }

        // 1. GET /api/data must strip active_build.tree (tiny payload, no -0.0), while keeping
        //    snap.active_build.tree intact in memory for GPUI!
        let r_data = send_http(
            port,
            &format!("GET /api/data HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
        );
        assert!(r_data.starts_with("HTTP/1.1 200 OK"));
        let (_, data_body) = split_body(&r_data);
        assert!(
            data_body.len() < 32_768,
            "/api/data must omit 5,000-node tree bloat (got {} bytes)",
            data_body.len()
        );
        assert!(
            !data_body.contains("-0.0"),
            "/api/data must not emit -0.0: {data_body}"
        );
        let data_json: serde_json::Value = serde_json::from_str(data_body).expect("parse /api/data");
        assert!(
            data_json["active_build"].get("tree").is_none(),
            "active_build.tree must be omitted from /api/data"
        );
        assert_eq!(data_json["active_build"]["name"], "Spectre Witch");
        assert_eq!(
            snap.lock()
                .unwrap()
                .active_build
                .as_ref()
                .and_then(|b| b.tree.as_ref())
                .map(|t| t.nodes.len()),
            Some(5_000),
            "in-memory active_build.tree must remain intact for GPUI"
        );

        // 2. GET /api/build-tree serves the full passive tree on demand
        let r_tree = send_http(
            port,
            &format!("GET /api/build-tree HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
        );
        assert!(r_tree.starts_with("HTTP/1.1 200 OK"));
        let (_, tree_body) = split_body(&r_tree);
        let tree_json: serde_json::Value =
            serde_json::from_str(tree_body).expect("parse /api/build-tree");
        assert_eq!(
            tree_json["nodes"].as_array().map(Vec::len),
            Some(5_000)
        );

        // 3. GET /api/settings returns 200 OK JSON of snap.settings
        let r_set = send_http(
            port,
            &format!("GET /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
        );
        assert!(r_set.starts_with("HTTP/1.1 200 OK"), "got {r_set}");
        let (_, set_body) = split_body(&r_set);
        let set_json: serde_json::Value =
            serde_json::from_str(set_body).expect("parse /api/settings");
        assert_eq!(set_json["language"], "en");

        // 4. GET /api/theme returns 200 OK JSON of snap.theme
        let r_theme = send_http(
            port,
            &format!("GET /api/theme HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
        );
        assert!(r_theme.starts_with("HTTP/1.1 200 OK"), "got {r_theme}");
        let (_, theme_body) = split_body(&r_theme);
        let theme_json: serde_json::Value =
            serde_json::from_str(theme_body).expect("parse /api/theme");
        assert!(theme_json.get("midThresholdDiv").is_some());
    }
}
