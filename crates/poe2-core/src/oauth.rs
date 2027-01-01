//! Standard GGG OAuth 2.1 PKCE (S256) client for Path of Exile 2 character sync.
//!
//! Strictly follows Grinding Gear Games' documented OAuth 2.1 Authorization Code Grant with PKCE:
//! - No client ID is hardcoded; the user supplies their own registered OAuth `client_id` in Settings.
//! - Uses PoE2 Crafting Bench's own `User-Agent` header (`OAuth poe2-crafting-bench/<version>`).
//! - Receives the authorization callback on a temporary loopback listener (`http://localhost:<port><path>`),
//!   verifies the CSRF `state` token, exchanges the authorization code with `code_verifier`, and stores
//!   the token locally in `%LOCALAPPDATA%\poe2-crafting-bench\oauth_token.json` (falling back to legacy `%LOCALAPPDATA%\poe2-ledger\`).

use crate::market::atomic_write_json;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const GGG_AUTHORIZE_URL: &str = "https://www.pathofexile.com/oauth/authorize";
const GGG_TOKEN_URL: &str = "https://www.pathofexile.com/oauth/token";
const GGG_API_BASE: &str = "https://api.pathofexile.com";
const OAUTH_SCOPE: &str = "account:profile account:characters";

pub fn user_agent() -> String {
    format!(
        "OAuth poe2-crafting-bench/{} (https://github.com/turlockmike/poe2-ledger)",
        env!("CARGO_PKG_VERSION")
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthToken {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    pub obtained_at: DateTime<Utc>,
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
}

impl OAuthToken {
    pub fn load(path: &Path) -> Option<Self> {
        let raw = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        atomic_write_json(path, self)
    }

    pub fn is_expired(&self) -> bool {
        self.expires_at
            .is_some_and(|exp| Utc::now() + ChronoDuration::seconds(60) >= exp)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GggCharacterEntry {
    pub id: Option<String>,
    pub name: String,
    pub class: String,
    pub league: String,
    pub level: u32,
    #[serde(default)]
    pub experience: Option<u64>,
    #[serde(default)]
    pub current: bool,
}

#[derive(Debug, Clone)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

impl PkcePair {
    pub fn generate() -> Self {
        let verifier = random_url_token(48);
        let challenge = pkce_s256_challenge(&verifier);
        let state = random_url_token(24);
        Self {
            verifier,
            challenge,
            state,
        }
    }
}

/// Build the exact redirect URI configured by the user (`http://localhost:<port><path>`).
/// Empty path produces `http://localhost:<port>` (no trailing slash); `"/"` produces `http://localhost:<port>/`.
pub fn build_redirect_uri(port: u16, path: &str) -> String {
    let clean = path.trim();
    if clean.is_empty() {
        format!("http://localhost:{port}")
    } else if clean.starts_with('/') {
        format!("http://localhost:{port}{clean}")
    } else {
        format!("http://localhost:{port}/{clean}")
    }
}

/// Build the GGG OAuth 2.1 PKCE authorization URL.
pub fn build_authorize_url(client_id: &str, redirect_uri: &str, pkce: &PkcePair) -> String {
    format!(
        "{GGG_AUTHORIZE_URL}?client_id={}&response_type=code&scope={}&state={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256",
        url_encode(client_id.trim()),
        url_encode(OAUTH_SCOPE),
        url_encode(&pkce.state),
        url_encode(redirect_uri),
        url_encode(&pkce.challenge),
    )
}

/// Bind `127.0.0.1:<port>`, invoke `open_url(&auth_url)` to launch the user's browser,
/// wait up to `timeout` for the loopback OAuth callback, verify `state`, and exchange the
/// authorization code for an access token via PKCE `code_verifier`.
pub fn run_pkce_loopback_flow<F>(
    client_id: &str,
    redirect_port: u16,
    redirect_path: &str,
    timeout: Duration,
    open_url: F,
) -> Result<OAuthToken>
where
    F: FnOnce(&str) -> Result<()>,
{
    let client_id = client_id.trim();
    if client_id.is_empty() {
        bail!("OAuth Client ID is not configured in Settings");
    }
    let listener = TcpListener::bind(("127.0.0.1", redirect_port))
        .with_context(|| format!("failed to bind OAuth callback on 127.0.0.1:{redirect_port}"))?;
    let actual_port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;

    let redirect_uri = build_redirect_uri(actual_port, redirect_path);
    let pkce = PkcePair::generate();
    let auth_url = build_authorize_url(client_id, &redirect_uri, &pkce);
    open_url(&auth_url)?;

    let deadline = Instant::now() + timeout;
    let code = loop {
        if Instant::now() >= deadline {
            bail!("timed out waiting for OAuth callback on localhost:{actual_port}");
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let mut reader = BufReader::new(stream.try_clone()?);
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_ok() {
                    let target = req_line.split_whitespace().nth(1).unwrap_or("/");
                    if target.starts_with("/favicon.ico") {
                        let _ = write_html_response(
                            &mut stream,
                            "404 Not Found",
                            "Not Found",
                        );
                        continue;
                    }
                    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
                    if let Some(err) = query_param(query, "error") {
                        let desc = query_param(query, "error_description").unwrap_or_default();
                        let _ = write_html_response(
                            &mut stream,
                            "400 Bad Request",
                            &format!(
                                "<h2>Authorization cancelled</h2><p>{err}: {desc}</p><p>You may close this tab.</p>"
                            ),
                        );
                        bail!("OAuth authorization error: {err} {desc}");
                    }
                    let got_state = query_param(query, "state").unwrap_or_default();
                    let got_code = query_param(query, "code").unwrap_or_default();
                    if got_state != pkce.state || got_code.is_empty() {
                        let _ = write_html_response(
                            &mut stream,
                            "400 Bad Request",
                            "<h2>Invalid OAuth callback</h2><p>State mismatch or missing code.</p>",
                        );
                        bail!("OAuth callback state mismatch or missing authorization code");
                    }
                    let _ = write_html_response(
                        &mut stream,
                        "200 OK",
                        "<h2>PoE2 Crafting Bench connected</h2><p>Authorization received. You can close this tab and return to PoE2 Crafting Bench.</p>",
                    );
                    break got_code;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e.into()),
        }
    };

    exchange_code_for_token(client_id, &code, &redirect_uri, &pkce.verifier)
}

fn write_html_response(stream: &mut impl Write, status: &str, body_html: &str) -> std::io::Result<()> {
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>PoE2 Crafting Bench OAuth</title>\
         <style>body{{background:#12100d;color:#e5d8bd;font-family:system-ui,sans-serif;padding:40px;max-width:520px;margin:auto;}}</style>\
         </head><body>{body_html}</body></html>"
    );
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        html.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(html.as_bytes())?;
    stream.flush()
}

fn exchange_code_for_token(
    client_id: &str,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
) -> Result<OAuthToken> {
    let form = format!(
        "client_id={}&grant_type=authorization_code&code={}&redirect_uri={}&scope={}&code_verifier={}",
        url_encode(client_id),
        url_encode(code),
        url_encode(redirect_uri),
        url_encode(OAUTH_SCOPE),
        url_encode(code_verifier),
    );
    let mut resp = ureq::post(GGG_TOKEN_URL)
        .header("User-Agent", &user_agent())
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .send(form)
        .context("GGG OAuth token exchange request failed")?;
    let val: serde_json::Value = resp
        .body_mut()
        .read_json()
        .context("failed to parse GGG OAuth token JSON")?;
    parse_token_response(&val)
}

pub fn refresh_access_token(client_id: &str, refresh_token: &str) -> Result<OAuthToken> {
    let form = format!(
        "client_id={}&grant_type=refresh_token&refresh_token={}",
        url_encode(client_id.trim()),
        url_encode(refresh_token),
    );
    let mut resp = ureq::post(GGG_TOKEN_URL)
        .header("User-Agent", &user_agent())
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .send(form)
        .context("GGG OAuth token refresh failed")?;
    let val: serde_json::Value = resp
        .body_mut()
        .read_json()
        .context("failed to parse GGG OAuth refresh JSON")?;
    parse_token_response(&val)
}

fn parse_token_response(val: &serde_json::Value) -> Result<OAuthToken> {
    if let Some(err) = val.get("error").and_then(|v| v.as_str()) {
        let desc = val
            .get("error_description")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        bail!("GGG OAuth error: {err} {desc}");
    }
    let access_token = val
        .get("access_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .context("GGG OAuth response missing access_token")?
        .to_string();
    let now = Utc::now();
    let expires_at = val
        .get("expires_in")
        .and_then(|v| v.as_i64())
        .map(|secs| now + ChronoDuration::seconds(secs));
    Ok(OAuthToken {
        access_token,
        refresh_token: val
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned),
        token_type: val
            .get("token_type")
            .and_then(|v| v.as_str())
            .unwrap_or("bearer")
            .to_string(),
        scope: val
            .get("scope")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned),
        username: val
            .get("username")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned),
        obtained_at: now,
        expires_at,
    })
}

/// Fetch the list of PoE2 characters on the authorized account (`GET /character/poe2`).
pub fn list_poe2_characters(access_token: &str) -> Result<Vec<GggCharacterEntry>> {
    let url = format!("{GGG_API_BASE}/character/poe2");
    let mut resp = ureq::get(&url)
        .header("Authorization", &format!("Bearer {access_token}"))
        .header("User-Agent", &user_agent())
        .header("Accept", "application/json")
        .call()
        .context("GET /character/poe2 failed")?;
    let val: serde_json::Value = resp
        .body_mut()
        .read_json()
        .context("failed to parse /character/poe2 JSON")?;
    Ok(parse_character_list(&val))
}

pub fn parse_character_list(val: &serde_json::Value) -> Vec<GggCharacterEntry> {
    let arr = val
        .get("characters")
        .and_then(|v| v.as_array())
        .or_else(|| val.as_array());
    let Some(items) = arr else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for c in items {
        let Some(name) = c.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        out.push(GggCharacterEntry {
            id: c.get("id").and_then(|v| v.as_str()).map(ToOwned::to_owned),
            name: name.to_string(),
            class: c
                .get("class")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown")
                .to_string(),
            league: c
                .get("league")
                .and_then(|v| v.as_str())
                .unwrap_or("Standard")
                .to_string(),
            level: c.get("level").and_then(|v| v.as_u64()).unwrap_or(1) as u32,
            experience: c.get("experience").and_then(|v| v.as_u64()),
            current: c.get("current").and_then(|v| v.as_bool()).unwrap_or(false),
        });
    }
    out.sort_by(|a, b| b.level.cmp(&a.level).then_with(|| a.name.cmp(&b.name)));
    out
}

/// Fetch one PoE2 character's full JSON (equipment, passives, gems, jewels) from
/// `GET /character/poe2/<name>`. Returns raw JSON ready for `pob2-core`'s `load({ json })`.
pub fn fetch_poe2_character_json(access_token: &str, character_name: &str) -> Result<String> {
    let url = format!(
        "{GGG_API_BASE}/character/poe2/{}",
        url_encode(character_name)
    );
    let mut resp = ureq::get(&url)
        .header("Authorization", &format!("Bearer {access_token}"))
        .header("User-Agent", &user_agent())
        .header("Accept", "application/json")
        .call()
        .with_context(|| format!("GET /character/poe2/{character_name} failed"))?;
    let body = resp
        .body_mut()
        .read_to_string()
        .context("failed to read character JSON body")?;
    // Validate JSON syntax before returning
    let _: serde_json::Value =
        serde_json::from_str(&body).context("character response was not valid JSON")?;
    Ok(body)
}

// ----------------------------------------------------------------------------- PKCE S256 + Helpers

/// RFC 7636 PKCE S256 challenge: `BASE64URL-ENCODE(SHA256(ASCII(verifier)))` without padding.
pub fn pkce_s256_challenge(verifier: &str) -> String {
    let digest = sha256(verifier.as_bytes());
    base64url_no_pad(&digest)
}

fn random_url_token(num_bytes: usize) -> String {
    let mut bytes = vec![0u8; num_bytes];
    fill_random_bytes(&mut bytes);
    base64url_no_pad(&bytes)
}

#[cfg(windows)]
fn fill_random_bytes(buf: &mut [u8]) {
    // Mix process/time/stack-ASLR + HashMap RandomState entropy via SHA-256 CTR blocks.
    // Sufficient for ephemeral per-session PKCE verifier & CSRF state without adding crates.
    fill_random_fallback(buf);
}

#[cfg(not(windows))]
fn fill_random_bytes(buf: &mut [u8]) {
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        if f.read_exact(buf).is_ok() {
            return;
        }
    }
    fill_random_fallback(buf);
}

fn fill_random_fallback(buf: &mut [u8]) {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let mut seed = Vec::with_capacity(64);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    seed.extend_from_slice(&now.to_le_bytes());
    seed.extend_from_slice(&std::process::id().to_le_bytes());
    let addr = buf.as_ptr() as usize;
    seed.extend_from_slice(&addr.to_le_bytes());
    for i in 0..4u64 {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(i);
        seed.extend_from_slice(&h.finish().to_le_bytes());
    }

    let mut offset = 0usize;
    let mut counter = 0u32;
    while offset < buf.len() {
        let mut block_in = seed.clone();
        block_in.extend_from_slice(&counter.to_le_bytes());
        let block = sha256(&block_in);
        let take = (buf.len() - offset).min(block.len());
        buf[offset..offset + take].copy_from_slice(&block[..take]);
        offset += take;
        counter = counter.wrapping_add(1);
    }
}

/// Pure-Rust FIPS 180-4 SHA-256 (zero external crate deps).
pub fn sha256(input: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (input.len() as u64) * 8;
    let mut msg = Vec::with_capacity((input.len() + 9 + 63) & !63);
    msg.extend_from_slice(input);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn base64url_no_pad(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((data.len() * 4).div_ceil(3));
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        }
    }
    out
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(v) = u8::from_str_radix(hex, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == key {
            return Some(url_decode(v));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256_matches_rfc7636_appendix_b_test_vector() {
        // Official RFC 7636 Appendix B test vector
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert_eq!(pkce_s256_challenge(verifier), expected);
    }

    #[test]
    fn redirect_uri_and_authorize_url_format_cleanly() {
        assert_eq!(
            build_redirect_uri(47822, "/oauth/callback"),
            "http://localhost:47822/oauth/callback"
        );
        assert_eq!(build_redirect_uri(8655, "/"), "http://localhost:8655/");
        assert_eq!(build_redirect_uri(8655, ""), "http://localhost:8655");

        let pkce = PkcePair {
            verifier: "v".into(),
            challenge: "c_123".into(),
            state: "st_abc".into(),
        };
        let url = build_authorize_url("my-app-id", "http://localhost:47822/oauth/callback", &pkce);
        assert!(url.starts_with("https://www.pathofexile.com/oauth/authorize?"));
        assert!(url.contains("client_id=my-app-id"));
        assert!(url.contains("code_challenge=c_123"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("state=st_abc"));
        assert!(url.contains("account%3Acharacters"));
    }

    #[test]
    fn parse_character_list_sorts_by_level_desc() {
        let sample = serde_json::json!({
            "characters": [
                {"id": "1", "name": "Mule", "class": "Warrior", "league": "Dawn", "level": 12, "experience": 120000},
                {"id": "2", "name": "MainWitch", "class": "Infernalist", "league": "Dawn", "level": 95, "experience": 2900000000u64, "current": true}
            ]
        });
        let list = parse_character_list(&sample);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "MainWitch");
        assert_eq!(list[0].level, 95);
        assert_eq!(list[0].experience, Some(2_900_000_000));
        assert!(list[0].current);
        assert_eq!(list[1].name, "Mule");
        assert_eq!(list[1].experience, Some(120_000));
        assert!(!list[1].current);
    }
}
