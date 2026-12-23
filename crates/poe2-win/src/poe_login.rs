//! Pure-Rust 1-click isolated PoE2 Trade2 sign-in window (`msedge.exe` / `chrome.exe`).
//!
//! Security & isolation guarantees:
//! - NEVER touches the user's personal browser profile or browser SQLite cookie DB.
//! - Launches Edge/Chrome in `--app` popup mode with a dedicated `--user-data-dir`
//!   under `%LOCALAPPDATA%\poe2-ledger\login_profile` and an ephemeral loopback
//!   `--remote-debugging-port` bound on `127.0.0.1`.
//! - Queries `Network.getCookies` strictly over loopback CDP after the user signs in
//!   themselves and lands on an authenticated `pathofexile.com` page.
//! - Verifies `POESESSID` via the caller-supplied `verify_sid` callback before saving
//!   to Windows Credential Manager (`poe2-ledger/poesessid`) and closing the popup.

use crate::credential::{normalize_poe_session, write_poe_session};
use anyhow::{Context, Result, anyhow, bail};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Target PoE2 Trade2 history page opened in the isolated sign-in popup.
pub const POE_LOGIN_URL: &str = "https://www.pathofexile.com/trade2/history";

/// Default maximum time to wait for the user to complete sign-in (5 minutes).
pub const DEFAULT_LOGIN_TIMEOUT: Duration = Duration::from_secs(300);

/// Fast timeout used when automatically refreshing an already-signed-in isolated `login_profile`.
pub const AUTO_REFRESH_LOGIN_TIMEOUT: Duration = Duration::from_secs(15);

const POLL_INTERVAL: Duration = Duration::from_millis(600);
const SAME_SID_RECHECK_INTERVAL: Duration = Duration::from_secs(4);
const LOOPBACK_IO_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_WS_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;

// RFC 6455 opcodes
const WS_OP_CONTINUATION: u8 = 0x0;
const WS_OP_TEXT: u8 = 0x1;
const WS_OP_CLOSE: u8 = 0x8;
const WS_OP_PING: u8 = 0x9;
const WS_OP_PONG: u8 = 0xA;

/// Isolated browser profile directory dedicated strictly to the PoE sign-in popup.
pub fn isolated_login_profile_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("poe2-ledger")
        .join("login_profile")
}

/// Returns `true` when `profile_dir` already contains a Chromium `Default` profile
/// (indicating the user has signed in at least once via the isolated sign-in flow).
pub fn has_saved_login_profile_in(profile_dir: &std::path::Path) -> bool {
    profile_dir.join("Default").is_dir()
}

/// Returns `true` when the isolated PoE `login_profile` directory already exists on disk.
pub fn has_saved_login_profile() -> bool {
    has_saved_login_profile_in(&isolated_login_profile_dir())
}

/// Locate an installed Chromium-based browser (`msedge.exe` preferred, `chrome.exe` fallback).
pub fn find_chromium_browser() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    let pf86 = std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
    let pf = std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    let local_app = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);

    // 1. Microsoft Edge
    candidates.push(pf86.join(r"Microsoft\Edge\Application\msedge.exe"));
    candidates.push(pf.join(r"Microsoft\Edge\Application\msedge.exe"));
    if let Some(ref la) = local_app {
        candidates.push(la.join(r"Microsoft\Edge\Application\msedge.exe"));
    }

    // 2. Google Chrome fallback
    candidates.push(pf.join(r"Google\Chrome\Application\chrome.exe"));
    candidates.push(pf86.join(r"Google\Chrome\Application\chrome.exe"));
    if let Some(ref la) = local_app {
        candidates.push(la.join(r"Google\Chrome\Application\chrome.exe"));
    }

    candidates.into_iter().find(|p| p.is_file())
}

/// Guard ensuring the isolated popup browser process is cleanly terminated on every exit path.
struct ChildCleanup {
    child: Child,
}

impl ChildCleanup {
    fn kill_and_wait(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ChildCleanup {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            self.kill_and_wait();
        }
    }
}

/// Launch the isolated PoE sign-in window with the default 300-second timeout,
/// wait for a verified `POESESSID`, persist it to Windows Credential Manager,
/// close the popup cleanly, and return the normalized session token.
pub fn run_poe_login<F>(verify_sid: F) -> Result<String>
where
    F: Fn(&str) -> bool,
{
    run_poe_login_with_timeout(DEFAULT_LOGIN_TIMEOUT, verify_sid)
}

fn spawn_isolated_browser(
    browser: &std::path::Path,
    profile_dir: &std::path::Path,
    port: u16,
) -> Result<Child> {
    Command::new(browser)
        .arg(format!("--app={POE_LOGIN_URL}"))
        .arg("--window-size=1100,780")
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg(format!("--remote-debugging-port={port}"))
        .arg("--remote-allow-origins=*")
        .arg("--edge-skip-compat-layer-relaunch")
        .arg("--disable-background-mode")
        .arg("--disable-features=msEdgeStartupBoost")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("failed to launch {}", browser.display()))
}

/// Launch the isolated PoE sign-in window with a custom timeout.
pub fn run_poe_login_with_timeout<F>(timeout: Duration, verify_sid: F) -> Result<String>
where
    F: Fn(&str) -> bool,
{
    run_poe_login_inner(timeout, verify_sid, true)
}

/// Automatically refresh `POESESSID` from an existing isolated `login_profile` without
/// opening a blank profile for first-time users. Persists the verified cookie into Windows
/// Credential Manager and closes the isolated browser cleanly.
pub fn try_auto_refresh_poe_session<F>(timeout: Duration, verify_sid: F) -> Result<String>
where
    F: Fn(&str) -> bool,
{
    if !has_saved_login_profile() {
        bail!("No saved isolated PoE login profile found");
    }
    run_poe_login_inner(timeout, verify_sid, false)
}

fn run_poe_login_inner<F>(
    timeout: Duration,
    verify_sid: F,
    allow_fresh_fallback: bool,
) -> Result<String>
where
    F: Fn(&str) -> bool,
{
    let browser = find_chromium_browser().ok_or_else(|| {
        anyhow!("Could not find Microsoft Edge (msedge.exe) or Google Chrome (chrome.exe)")
    })?;

    let mut profile_dir = isolated_login_profile_dir();
    std::fs::create_dir_all(&profile_dir).with_context(|| {
        format!(
            "failed to create isolated login profile dir {}",
            profile_dir.display()
        )
    })?;

    let port = pick_ephemeral_loopback_port()?;
    let child = spawn_isolated_browser(&browser, &profile_dir, port)?;

    let mut proc_guard = ChildCleanup { child };
    let started = Instant::now();
    let deadline = started + timeout;
    let mut last_failed_sid: Option<(String, Instant)> = None;
    let mut saw_cdp_ready = false;
    let mut retried_fresh_profile = false;
    let mut cdp_lost_since: Option<Instant> = None;

    while Instant::now() < deadline {
        let child_exited = matches!(proc_guard.child.try_wait(), Ok(Some(_)));

        match http_get_loopback(port, "/json/list") {
            Ok(json_list) => {
                saw_cdp_ready = true;
                cdp_lost_since = None;
                if let Some((ws_url, page_url)) = find_cdp_page_ws_url(&json_list) {
                    match fetch_poesessid_via_cdp(&ws_url) {
                        Ok(Some(sid)) => {
                            let should_check = match &last_failed_sid {
                                Some((prev, at)) if prev == &sid => {
                                    at.elapsed() >= SAME_SID_RECHECK_INTERVAL
                                }
                                _ => true,
                            };
                            if should_check {
                                if verify_sid(&sid) {
                                    write_poe_session(&sid)?;
                                    let _ = close_browser_via_cdp(&ws_url);
                                    proc_guard.kill_and_wait();
                                    return Ok(sid);
                                }
                                tracing::debug!(
                                    url = %page_url,
                                    "PoE sign-in candidate POESESSID not yet authenticated"
                                );
                                last_failed_sid = Some((sid, Instant::now()));
                            }
                        }
                        Ok(None) => {}
                        Err(err) => {
                            tracing::debug!(error = %err, "CDP cookie read retry");
                        }
                    }
                }
            }
            Err(_) => {
                if child_exited {
                    let lost_at = *cdp_lost_since.get_or_insert_with(Instant::now);
                    if saw_cdp_ready && lost_at.elapsed() >= Duration::from_secs(2) {
                        bail!("Sign-in window closed");
                    }
                    if !saw_cdp_ready && started.elapsed() >= Duration::from_secs(12) {
                        if allow_fresh_fallback && !retried_fresh_profile {
                            // Edge handed off to a stale background process on `login_profile` that
                            // lacks our debugging port — fall back cleanly to a fresh session dir.
                            retried_fresh_profile = true;
                            cdp_lost_since = None;
                            profile_dir = isolated_login_profile_dir()
                                .with_file_name(format!("login_profile_{port}"));
                            let _ = std::fs::create_dir_all(&profile_dir);
                            proc_guard.child = spawn_isolated_browser(&browser, &profile_dir, port)?;
                            std::thread::sleep(POLL_INTERVAL);
                            continue;
                        }
                        if !allow_fresh_fallback || lost_at.elapsed() >= Duration::from_secs(12) {
                            bail!("Sign-in window closed");
                        }
                    }
                }
            }
        }

        std::thread::sleep(POLL_INTERVAL);
    }

    proc_guard.kill_and_wait();
    bail!("Sign-in timed out after {}s", timeout.as_secs())
}

fn pick_ephemeral_loopback_port() -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .context("failed to bind ephemeral loopback port for isolated sign-in")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    Ok(port)
}

/// Returns `true` when `url` is a live `pathofexile.com` page outside login/OAuth/Steam flows.
pub fn is_authenticated_poe_page_url(url: &str) -> bool {
    let low = url.trim().to_ascii_lowercase();
    let Some(rest) = low
        .strip_prefix("https://")
        .or_else(|| low.strip_prefix("http://"))
    else {
        return false;
    };
    let (host, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let host_no_port = host.split(':').next().unwrap_or(host);
    if host_no_port != "pathofexile.com" && !host_no_port.ends_with(".pathofexile.com") {
        return false;
    }
    if host_no_port.contains("steamcommunity.com") {
        return false;
    }
    if path.starts_with("/login")
        || path.contains("/login/")
        || path.starts_with("/oauth")
        || path.contains("/oauth/")
        || path.contains("steamcommunity.com")
    {
        return false;
    }
    true
}

/// Inspect CDP `/json/list` JSON and return `(webSocketDebuggerUrl, page_url)` for the first
/// page target currently on an authenticated `pathofexile.com` URL.
pub fn find_cdp_page_ws_url(json_list: &str) -> Option<(String, String)> {
    let targets: serde_json::Value = serde_json::from_str(json_list).ok()?;
    let arr = targets.as_array()?;
    for t in arr {
        let kind = t.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if kind != "page" {
            continue;
        }
        let url = t.get("url").and_then(|v| v.as_str()).unwrap_or("");
        if !is_authenticated_poe_page_url(url) {
            continue;
        }
        if let Some(ws) = t.get("webSocketDebuggerUrl").and_then(|v| v.as_str())
            && !ws.trim().is_empty()
        {
            return Some((ws.to_string(), url.to_string()));
        }
    }
    None
}

/// Extract the normalized `POESESSID` cookie value from a CDP `Network.getCookies` response JSON.
pub fn extract_poesessid_from_cdp_response(json_msg: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(json_msg).ok()?;
    let cookies = val
        .get("result")
        .and_then(|r| r.get("cookies"))
        .and_then(|c| c.as_array())?;
    for c in cookies {
        let name = c.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if !name.eq_ignore_ascii_case("POESESSID") {
            continue;
        }
        let domain = c
            .get("domain")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !domain.is_empty() && !domain.contains("pathofexile.com") {
            continue;
        }
        if let Some(raw_val) = c.get("value").and_then(|v| v.as_str()) {
            let sid = normalize_poe_session(raw_val);
            if !sid.is_empty() {
                return Some(sid);
            }
        }
    }
    None
}

/// Parse and strictly validate a loopback CDP WebSocket URL (`ws://127.0.0.1:<port>/...`).
pub fn parse_ws_url(ws_url: &str) -> Result<(String, String)> {
    let rest = ws_url
        .trim()
        .strip_prefix("ws://")
        .ok_or_else(|| anyhow!("CDP URL must use ws:// scheme"))?;
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let host = host_port.split(':').next().unwrap_or("");
    if host != "127.0.0.1" && !host.eq_ignore_ascii_case("localhost") {
        bail!("refusing non-loopback CDP WebSocket host: {host}");
    }
    Ok((host_port.to_string(), path.to_string()))
}

fn http_get_loopback(port: u16, path: &str) -> Result<String> {
    let addr = format!("127.0.0.1:{port}");
    let mut stream = TcpStream::connect(&addr)?;
    let _ = stream.set_read_timeout(Some(LOOPBACK_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(LOOPBACK_IO_TIMEOUT));

    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nAccept: application/json\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;
    stream.flush()?;

    // Read HTTP headers byte-by-byte so we honor Content-Length without blocking on
    // keep-alive servers (Chromium/Edge CDP ignores `Connection: close` on /json/list).
    let mut hdr_raw = Vec::with_capacity(512);
    let mut b = [0u8; 1];
    loop {
        stream.read_exact(&mut b)?;
        hdr_raw.push(b[0]);
        if hdr_raw.ends_with(b"\r\n\r\n") {
            break;
        }
        if hdr_raw.len() > 32 * 1024 {
            bail!("loopback HTTP response header too large");
        }
    }
    let headers_str = String::from_utf8_lossy(&hdr_raw);
    let mut content_len: Option<usize> = None;
    let mut is_chunked = false;
    for line in headers_str.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let vl = v.trim();
            if kl == "content-length" {
                content_len = vl.parse::<usize>().ok();
            } else if kl == "transfer-encoding" && vl.to_ascii_lowercase().contains("chunked") {
                is_chunked = true;
            }
        }
    }

    if let Some(len) = content_len {
        if len > MAX_WS_PAYLOAD_BYTES {
            bail!("loopback HTTP body too large ({len} bytes)");
        }
        let mut body = vec![0u8; len];
        if len > 0 {
            stream.read_exact(&mut body)?;
        }
        return Ok(String::from_utf8_lossy(&body).into_owned());
    }

    let mut body = Vec::new();
    let _ = stream.read_to_end(&mut body);
    if is_chunked {
        decode_chunked_body(&body)
    } else {
        Ok(String::from_utf8_lossy(&body).into_owned())
    }
}

fn decode_chunked_body(mut data: &[u8]) -> Result<String> {
    let mut out = Vec::new();
    while let Some(crlf) = data.windows(2).position(|w| w == b"\r\n") {
        let size_line = std::str::from_utf8(&data[..crlf])
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_line, 16)
            .map_err(|_| anyhow!("invalid chunked size '{size_line}'"))?;
        data = &data[crlf + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size {
            bail!("truncated chunked HTTP body");
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Decoded RFC 6455 WebSocket frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsFrame {
    pub fin: bool,
    pub opcode: u8,
    pub payload: Vec<u8>,
}

/// Encode a single RFC 6455 client-to-server masked WebSocket frame (`FIN=1`, `MASK=1`).
pub fn encode_ws_client_frame(opcode: u8, payload: &[u8], mask_key: [u8; 4]) -> Vec<u8> {
    let len = payload.len();
    let mut out = Vec::with_capacity(len + 14);
    out.push(0x80 | (opcode & 0x0F));
    if len <= 125 {
        out.push(0x80 | (len as u8));
    } else if len <= 65_535 {
        out.push(0x80 | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(&mask_key);
    for (i, &b) in payload.iter().enumerate() {
        out.push(b ^ mask_key[i % 4]);
    }
    out
}

/// Decode one RFC 6455 WebSocket frame from `bytes`, returning `(frame, bytes_consumed)`.
pub fn decode_ws_frame(bytes: &[u8]) -> Result<(WsFrame, usize)> {
    if bytes.len() < 2 {
        bail!("incomplete WebSocket frame header");
    }
    let fin = (bytes[0] & 0x80) != 0;
    let opcode = bytes[0] & 0x0F;
    let masked = (bytes[1] & 0x80) != 0;
    let len_code = bytes[1] & 0x7F;

    let mut pos = 2usize;
    let payload_len: usize = match len_code {
        0..=125 => len_code as usize,
        126 => {
            if bytes.len() < pos + 2 {
                bail!("incomplete 16-bit WebSocket length");
            }
            let n = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
            pos += 2;
            n
        }
        127 => {
            if bytes.len() < pos + 8 {
                bail!("incomplete 64-bit WebSocket length");
            }
            let n_u64 = u64::from_be_bytes([
                bytes[pos],
                bytes[pos + 1],
                bytes[pos + 2],
                bytes[pos + 3],
                bytes[pos + 4],
                bytes[pos + 5],
                bytes[pos + 6],
                bytes[pos + 7],
            ]);
            pos += 8;
            usize::try_from(n_u64).map_err(|_| anyhow!("WebSocket payload too large"))?
        }
        _ => unreachable!(),
    };

    if payload_len > MAX_WS_PAYLOAD_BYTES {
        bail!("WebSocket payload exceeds safety cap ({payload_len} bytes)");
    }

    let mask_key = if masked {
        if bytes.len() < pos + 4 {
            bail!("incomplete WebSocket mask key");
        }
        let k = [bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]];
        pos += 4;
        Some(k)
    } else {
        None
    };

    if bytes.len() < pos + payload_len {
        bail!("incomplete WebSocket payload");
    }

    let mut payload = bytes[pos..pos + payload_len].to_vec();
    if let Some(k) = mask_key {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= k[i % 4];
        }
    }

    Ok((WsFrame { fin, opcode, payload }, pos + payload_len))
}

fn read_ws_frame_from_stream<R: Read>(stream: &mut R) -> Result<WsFrame> {
    let mut hdr = [0u8; 2];
    stream.read_exact(&mut hdr)?;
    let fin = (hdr[0] & 0x80) != 0;
    let opcode = hdr[0] & 0x0F;
    let masked = (hdr[1] & 0x80) != 0;
    let len_code = hdr[1] & 0x7F;

    let payload_len: usize = match len_code {
        0..=125 => len_code as usize,
        126 => {
            let mut ext = [0u8; 2];
            stream.read_exact(&mut ext)?;
            u16::from_be_bytes(ext) as usize
        }
        127 => {
            let mut ext = [0u8; 8];
            stream.read_exact(&mut ext)?;
            usize::try_from(u64::from_be_bytes(ext))
                .map_err(|_| anyhow!("WebSocket payload too large"))?
        }
        _ => unreachable!(),
    };

    if payload_len > MAX_WS_PAYLOAD_BYTES {
        bail!("WebSocket payload exceeds safety cap ({payload_len} bytes)");
    }

    let mask_key = if masked {
        let mut k = [0u8; 4];
        stream.read_exact(&mut k)?;
        Some(k)
    } else {
        None
    };

    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        stream.read_exact(&mut payload)?;
    }
    if let Some(k) = mask_key {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= k[i % 4];
        }
    }

    Ok(WsFrame {
        fin,
        opcode,
        payload,
    })
}

fn make_mask_key() -> [u8; 4] {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15);
    let mixed = nanos ^ (u64::from(std::process::id()) << 17) ^ 0x517c_c1b7_2722_0a95;
    (mixed as u32).to_be_bytes()
}

fn fetch_poesessid_via_cdp(ws_url: &str) -> Result<Option<String>> {
    let (host_port, path) = parse_ws_url(ws_url)?;
    let mut stream = TcpStream::connect(&host_port)?;
    let _ = stream.set_read_timeout(Some(LOOPBACK_IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(LOOPBACK_IO_TIMEOUT));

    let upgrade_req = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: {host_port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(upgrade_req.as_bytes())?;
    stream.flush()?;

    // Read HTTP upgrade headers byte-by-byte so zero WebSocket frame bytes are over-read.
    let mut hdr_buf = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    loop {
        stream.read_exact(&mut byte)?;
        hdr_buf.push(byte[0]);
        if hdr_buf.ends_with(b"\r\n\r\n") {
            break;
        }
        if hdr_buf.len() > 16 * 1024 {
            bail!("CDP WebSocket upgrade header too large");
        }
    }
    let hdr_text = String::from_utf8_lossy(&hdr_buf);
    let first_line = hdr_text.lines().next().unwrap_or("");
    if !first_line.contains("101") {
        bail!("CDP WebSocket handshake rejected: {first_line}");
    }

    // Try Storage.getCookies first (works without Network.enable and includes HttpOnly cookies),
    // then fall back to Network.getCookies.
    let cdp_cmd = r#"{"id":1,"method":"Storage.getCookies"}"#;
    let frame_bytes = encode_ws_client_frame(WS_OP_TEXT, cdp_cmd.as_bytes(), make_mask_key());
    stream.write_all(&frame_bytes)?;
    stream.flush()?;

    let mut assembled: Vec<u8> = Vec::new();
    let mut in_text_msg = false;

    for _ in 0..32 {
        let frame = read_ws_frame_from_stream(&mut stream)?;
        match frame.opcode {
            WS_OP_PING => {
                let pong = encode_ws_client_frame(WS_OP_PONG, &frame.payload, make_mask_key());
                let _ = stream.write_all(&pong);
                let _ = stream.flush();
            }
            WS_OP_PONG => {}
            WS_OP_CLOSE => break,
            WS_OP_TEXT => {
                assembled.clear();
                assembled.extend_from_slice(&frame.payload);
                in_text_msg = !frame.fin;
                if frame.fin {
                    let text = String::from_utf8_lossy(&assembled);
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
                        && v.get("id").and_then(|id| id.as_u64()) == Some(1)
                    {
                        let close = encode_ws_client_frame(WS_OP_CLOSE, &[], make_mask_key());
                        let _ = stream.write_all(&close);
                        return Ok(extract_poesessid_from_cdp_response(&text));
                    }
                }
            }
            WS_OP_CONTINUATION if in_text_msg => {
                assembled.extend_from_slice(&frame.payload);
                if frame.fin {
                    in_text_msg = false;
                    let text = String::from_utf8_lossy(&assembled);
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
                        && v.get("id").and_then(|id| id.as_u64()) == Some(1)
                    {
                        let close = encode_ws_client_frame(WS_OP_CLOSE, &[], make_mask_key());
                        let _ = stream.write_all(&close);
                        return Ok(extract_poesessid_from_cdp_response(&text));
                    }
                }
            }
            _ => {}
        }
    }

    Ok(None)
}

fn close_browser_via_cdp(ws_url: &str) -> Result<()> {
    let (host_port, path) = parse_ws_url(ws_url)?;
    let mut stream = TcpStream::connect(&host_port)?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let upgrade_req = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: {host_port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(upgrade_req.as_bytes())?;
    stream.flush()?;
    let mut hdr_buf = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    loop {
        stream.read_exact(&mut byte)?;
        hdr_buf.push(byte[0]);
        if hdr_buf.ends_with(b"\r\n\r\n") || hdr_buf.len() > 16 * 1024 {
            break;
        }
    }
    let cmd = r#"{"id":2,"method":"Browser.close"}"#;
    let frame = encode_ws_client_frame(WS_OP_TEXT, cmd.as_bytes(), make_mask_key());
    let _ = stream.write_all(&frame);
    let _ = stream.flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ws_client_frame_roundtrip_short_medium_and_large() {
        let mask = [0x37, 0xfa, 0x21, 0x3d];

        // 1) Short payload (< 126 bytes)
        let short_msg = b"{\"id\":1,\"method\":\"Network.getCookies\"}";
        let enc_short = encode_ws_client_frame(WS_OP_TEXT, short_msg, mask);
        assert_eq!(enc_short[0], 0x81);
        assert_eq!(enc_short[1], 0x80 | (short_msg.len() as u8));
        let (dec_short, used_short) = decode_ws_frame(&enc_short).expect("decode short");
        assert_eq!(used_short, enc_short.len());
        assert!(dec_short.fin);
        assert_eq!(dec_short.opcode, WS_OP_TEXT);
        assert_eq!(dec_short.payload, short_msg);

        // 2) Medium payload (126..=65535 bytes -> 16-bit extended length)
        let med_msg = vec![b'A'; 300];
        let enc_med = encode_ws_client_frame(WS_OP_TEXT, &med_msg, mask);
        assert_eq!(enc_med[1], 0x80 | 126);
        let (dec_med, used_med) = decode_ws_frame(&enc_med).expect("decode medium");
        assert_eq!(used_med, enc_med.len());
        assert_eq!(dec_med.payload, med_msg);

        // 3) Large payload (> 65535 bytes -> 64-bit extended length)
        let large_msg = vec![b'Z'; 70_000];
        let enc_large = encode_ws_client_frame(WS_OP_TEXT, &large_msg, mask);
        assert_eq!(enc_large[1], 0x80 | 127);
        let (dec_large, used_large) = decode_ws_frame(&enc_large).expect("decode large");
        assert_eq!(used_large, enc_large.len());
        assert_eq!(dec_large.payload, large_msg);

        // 4) Unmasked server frame decode
        let server_payload = b"{\"id\":1,\"result\":{\"cookies\":[]}}";
        let mut srv = vec![0x81, server_payload.len() as u8];
        srv.extend_from_slice(server_payload);
        let (dec_srv, used_srv) = decode_ws_frame(&srv).expect("decode unmasked server");
        assert_eq!(used_srv, srv.len());
        assert_eq!(dec_srv.payload, server_payload);
    }

    #[test]
    fn cdp_page_url_filter_rejects_login_oauth_and_steam() {
        assert!(is_authenticated_poe_page_url(
            "https://www.pathofexile.com/trade2/history"
        ));
        assert!(is_authenticated_poe_page_url(
            "https://pathofexile.com/my-account"
        ));
        assert!(!is_authenticated_poe_page_url(
            "https://www.pathofexile.com/login"
        ));
        assert!(!is_authenticated_poe_page_url(
            "https://www.pathofexile.com/login?redirect=/trade2/history"
        ));
        assert!(!is_authenticated_poe_page_url(
            "https://www.pathofexile.com/oauth/authorize?client_id=test"
        ));
        assert!(!is_authenticated_poe_page_url(
            "https://steamcommunity.com/openid/login"
        ));
        assert!(!is_authenticated_poe_page_url("about:blank"));
    }

    #[test]
    fn cdp_targets_and_cookie_json_parsing() {
        let targets_json = r#"[
            {
                "type": "page",
                "url": "https://www.pathofexile.com/login",
                "webSocketDebuggerUrl": "ws://127.0.0.1:9222/devtools/page/LOGIN"
            },
            {
                "type": "service_worker",
                "url": "https://www.pathofexile.com/sw.js",
                "webSocketDebuggerUrl": "ws://127.0.0.1:9222/devtools/page/SW"
            },
            {
                "type": "page",
                "url": "https://www.pathofexile.com/trade2/history",
                "webSocketDebuggerUrl": "ws://127.0.0.1:9222/devtools/page/HISTORY"
            }
        ]"#;
        let (ws, url) = find_cdp_page_ws_url(targets_json).expect("find authenticated target");
        assert_eq!(ws, "ws://127.0.0.1:9222/devtools/page/HISTORY");
        assert_eq!(url, "https://www.pathofexile.com/trade2/history");

        let (hp, p) = parse_ws_url(&ws).expect("parse loopback ws url");
        assert_eq!(hp, "127.0.0.1:9222");
        assert_eq!(p, "/devtools/page/HISTORY");
        assert!(parse_ws_url("ws://example.com:9222/devtools/page/1").is_err());

        let cdp_cookies = r#"{
            "id": 1,
            "result": {
                "cookies": [
                    { "name": "cf_clearance", "value": "abc", "domain": ".pathofexile.com" },
                    { "name": "POESESSID", "value": "0123456789abcdef0123456789abcdef", "domain": "www.pathofexile.com" }
                ]
            }
        }"#;
        assert_eq!(
            extract_poesessid_from_cdp_response(cdp_cookies).as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );

        let cdp_empty = r#"{"id": 1, "result": {"cookies": []}}"#;
        assert_eq!(extract_poesessid_from_cdp_response(cdp_empty), None);
    }

    #[test]
    fn saved_login_profile_detection_checks_default_dir() {
        let dir = std::env::temp_dir().join(format!(
            "poe2-login-profile-detect-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!has_saved_login_profile_in(&dir));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!has_saved_login_profile_in(&dir));
        std::fs::create_dir_all(dir.join("Default")).unwrap();
        assert!(has_saved_login_profile_in(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
