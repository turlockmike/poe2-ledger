//! Built-in loopback companion web app (`127.0.0.1:47821`) styled after PoE2's dark-gold UI:
//! - Stash Value Over Time (interactive SVG area chart from `history.jsonl`)
//! - Value Breakdown (interactive SVG donut chart by stash category)
//! - Snapshot Details (LIST / STASHES toggle, search, value filters, eye mute, sortable columns)
//! - Live HUD Colors, Thresholds & Size Customizer + PoE2 Stash Slot Simulator
//! - Live HUD Screenshot / Clean Game / Split Compare viewer + read-only Diag Folder Browser
//! - Per-Map Runs ledger (`runs.jsonl`) with expandable waystone/tablet/loot-delta drawers

use poe2_core::state::{HudTheme, MapRunRecord, PlayerState, StashHistoryPoint};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, UNIX_EPOCH};

const MAX_DIAG_FILE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_HEADER_LINES: usize = 64;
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

#[derive(Debug, Clone)]
pub enum WebCmd {
    TakeScreenshot,
    ToggleHud,
    RefreshPrices,
    OpenDiagFolder,
    OpenDataFolder,
    UpdateTheme(ThemeUpdatePayload),
    Quit,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CompanionSnapshot {
    pub league: String,
    pub ex_per_div: f64,
    pub chaos_per_div: f64,
    pub price_items: usize,
    pub hud_enabled: bool,
    pub poe_attached: bool,
    pub current_zone: Option<String>,
    pub last_draw_ms: Option<u64>,
    pub floor_div: f64,
    pub theme: HudTheme,
    pub diag_seq: u64,
    pub session_div_per_hr: f64,
    pub state: PlayerState,
    pub history: Vec<StashHistoryPoint>,
    pub recent_runs: Vec<MapRunRecord>,
}

#[derive(Debug, Clone, Serialize)]
struct DiagFileEntry {
    name: String,
    size: u64,
    modified_ms: u64,
    kind: &'static str,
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

    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let snap = Arc::clone(&snapshot);
            let icons = Arc::clone(&item_icons);
            let tx = cmd_tx.clone();
            let sdir = state_dir.clone();
            std::thread::spawn(move || {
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
            } else if key.eq_ignore_ascii_case("x-poe2-hud") && val == "1" {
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
                let guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                serde_json::to_vec(&*guard).unwrap_or_else(|_| b"{}".to_vec())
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
                return send_bytes(&mut stream, "200 OK", "image/png", CACHE_ICON, &bytes);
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
                return send_bytes(&mut stream, "200 OK", "image/png", CACHE_ICON, &bytes);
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
            let Ok(payload) = serde_json::from_slice::<ThemeUpdatePayload>(&body) else {
                return send_bytes(
                    &mut stream,
                    "400 Bad Request",
                    "application/json",
                    CACHE_NO_STORE,
                    br#"{"ok":false,"error":"malformed json"}"#,
                );
            };
            if !validate_theme_payload(&payload) {
                return send_bytes(
                    &mut stream,
                    "400 Bad Request",
                    "application/json",
                    CACHE_NO_STORE,
                    br#"{"ok":false,"error":"invalid theme values"}"#,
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
        _ => send_bytes(
            &mut stream,
            "404 Not Found",
            "text/plain",
            CACHE_NO_STORE,
            b"Not Found",
        ),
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

fn validate_theme_payload(p: &ThemeUpdatePayload) -> bool {
    let t = &p.theme;
    let nums_ok = p.floor_div.is_finite()
        && p.floor_div >= 0.0
        && t.mid_threshold_div.is_finite()
        && t.mid_threshold_div >= 0.0
        && t.high_threshold_div.is_finite()
        && t.high_threshold_div >= t.mid_threshold_div
        && t.unit_hint_min_div.is_finite()
        && t.unit_hint_min_div >= 0.0;
    let sizes_ok = t.low_size.is_finite()
        && (8.0..=24.0).contains(&t.low_size)
        && t.mid_size.is_finite()
        && (8.0..=24.0).contains(&t.mid_size)
        && t.high_size.is_finite()
        && (8.0..=24.0).contains(&t.high_size);
    let colors_ok = is_valid_hex_color(&t.low_color)
        && is_valid_hex_color(&t.mid_color)
        && is_valid_hex_color(&t.high_color);
    nums_ok && sizes_ok && colors_ok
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
