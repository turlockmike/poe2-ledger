//! Dedicated background worker managing:
//! - Warm `pob2 serve --stdio` session (`Pob2Client`) for millisecond `Ctrl+C` item sims
//! - Local PoB2 `.xml` / `.build` / synced GGG character `.json` discovery & mtime auto-reload
//! - Optional user-configured GGG OAuth 2.1 PKCE loopback login & PoE2 character import

use poe2_core::oauth::{
    GggCharacterEntry, OAuthToken, fetch_poe2_character_json, list_poe2_characters,
    refresh_access_token, run_pkce_loopback_flow,
};
use poe2_core::pob2_bridge::{
    BuildFileEntry, ItemSimOutcome, LoadedBuildSnapshot, Pob2Client, discover_local_builds,
    discover_pob2_exe,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone)]
pub enum BuildReq {
    Configure {
        pob2_exe: Option<String>,
        build_xml: Option<String>,
        oauth_client_id: Option<String>,
        oauth_redirect_port: u16,
        oauth_redirect_path: String,
    },
    RefreshLocalBuilds,
    LoadFile(PathBuf),
    LoadCode {
        code: String,
        name: Option<String>,
    },
    CompareClipboard {
        item_text: String,
        cursor_x: i32,
        cursor_y: i32,
    },
    EquipItem {
        slot: String,
        item_text: String,
        cursor: Option<(i32, i32)>,
    },
    UndoLastSwap,
    UndoAllSwaps,
    SaveBuildXml,
    ReloadFromDisk,
    WeightedTrade {
        slot: String,
        league: String,
        max_price: Option<f64>,
    },
    OAuthConnect,
    OAuthDisconnect,
    OAuthRefreshCharacters,
    OAuthImportCharacter(String),
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum BuildEvt {
    Pob2ExeDetected(Option<String>),
    LocalBuilds(Vec<BuildFileEntry>),
    BuildLoaded(Box<LoadedBuildSnapshot>),
    ItemSimReady(Box<ItemSimOutcome>),
    Status(String),
    OAuthState {
        connected: bool,
        username: Option<String>,
        characters: Vec<GggCharacterEntry>,
        busy: bool,
    },
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_build_worker(
    state_dir: PathBuf,
    initial_pob2_exe: Option<String>,
    initial_build_xml: Option<String>,
    initial_oauth_client_id: Option<String>,
    initial_oauth_redirect_port: u16,
    initial_oauth_redirect_path: String,
    evt_tx: mpsc::Sender<BuildEvt>,
) -> std::io::Result<mpsc::Sender<BuildReq>> {
    let (req_tx, req_rx) = mpsc::channel::<BuildReq>();
    let req_tx_self = req_tx.clone();
    std::thread::Builder::new()
        .name("poe2-build-sim".into())
        .spawn(move || {
            run_build_worker(
                state_dir,
                initial_pob2_exe,
                initial_build_xml,
                initial_oauth_client_id,
                initial_oauth_redirect_port,
                initial_oauth_redirect_path,
                req_rx,
                req_tx_self,
                evt_tx,
            );
        })?;
    Ok(req_tx)
}

#[allow(clippy::too_many_arguments)]
fn run_build_worker(
    state_dir: PathBuf,
    mut cfg_pob2_exe: Option<String>,
    mut cfg_build_xml: Option<String>,
    mut cfg_oauth_client_id: Option<String>,
    mut cfg_oauth_redirect_port: u16,
    mut cfg_oauth_redirect_path: String,
    req_rx: mpsc::Receiver<BuildReq>,
    req_tx_self: mpsc::Sender<BuildReq>,
    evt_tx: mpsc::Sender<BuildEvt>,
) {
    let token_path = state_dir.join("oauth_token.json");
    let builds_dir = state_dir.join("builds");
    let _ = std::fs::create_dir_all(&builds_dir);

    let mut client: Option<Pob2Client> = None;
    let mut watched_file: Option<(PathBuf, Option<SystemTime>)> = None;
    let mut oauth_token: Option<OAuthToken> = OAuthToken::load(&token_path);
    let mut oauth_chars: Vec<GggCharacterEntry> = Vec::new();
    let mut oauth_busy = false;
    let (oauth_done_tx, oauth_done_rx) = mpsc::channel::<Result<OAuthToken, String>>();

    let emit_oauth = |tok: &Option<OAuthToken>,
                      chars: &[GggCharacterEntry],
                      busy: bool,
                      tx: &mpsc::Sender<BuildEvt>| {
        let _ = tx.send(BuildEvt::OAuthState {
            connected: tok.is_some(),
            username: tok.as_ref().and_then(|t| t.username.clone()),
            characters: chars.to_vec(),
            busy,
        });
    };

    // Initial local discovery
    let initial_exe = discover_pob2_exe(cfg_pob2_exe.as_deref());
    let _ = evt_tx.send(BuildEvt::Pob2ExeDetected(
        initial_exe.as_ref().map(|p| p.display().to_string()),
    ));
    let local_builds = discover_local_builds(&state_dir);
    let _ = evt_tx.send(BuildEvt::LocalBuilds(local_builds.clone()));
    emit_oauth(&oauth_token, &oauth_chars, oauth_busy, &evt_tx);

    // Auto-load configured build XML on startup (if pob2.exe & file exist)
    if let Some(ref xml_str) = cfg_build_xml
        && !xml_str.trim().is_empty()
    {
        let p = PathBuf::from(xml_str.trim());
        if p.is_file() {
            let _ = req_tx_self.send(BuildReq::LoadFile(p));
        }
    } else if let Some(first) = local_builds.first()
        && initial_exe.is_some()
    {
        let _ = req_tx_self.send(BuildReq::LoadFile(first.path.clone()));
    }

    // If an OAuth token is already saved, refresh character list cleanly on startup
    if oauth_token.is_some() {
        let _ = req_tx_self.send(BuildReq::OAuthRefreshCharacters);
    }

    let mut last_mtime_check = std::time::Instant::now();

    loop {
        // Check background OAuth browser flow completion
        if let Ok(res) = oauth_done_rx.try_recv() {
            oauth_busy = false;
            match res {
                Ok(tok) => {
                    let _ = tok.save_atomic(&token_path);
                    oauth_token = Some(tok);
                    let _ = evt_tx.send(BuildEvt::Status(
                        "GGG OAuth connected — fetching PoE2 characters…".into(),
                    ));
                    emit_oauth(&oauth_token, &oauth_chars, oauth_busy, &evt_tx);
                    let _ = req_tx_self.send(BuildReq::OAuthRefreshCharacters);
                }
                Err(e) => {
                    let _ = evt_tx.send(BuildEvt::Status(format!("OAuth failed: {e}")));
                    emit_oauth(&oauth_token, &oauth_chars, oauth_busy, &evt_tx);
                }
            }
        }

        // Poll active XML file mtime every 2s so saving in PoB2 auto-reloads live
        if last_mtime_check.elapsed() >= Duration::from_secs(2) {
            last_mtime_check = std::time::Instant::now();
            if let Some((ref path, ref mut last_mod)) = watched_file
                && let Ok(cur_mod) = std::fs::metadata(path).and_then(|m| m.modified())
                && *last_mod != Some(cur_mod)
            {
                *last_mod = Some(cur_mod);
                let _ = req_tx_self.send(BuildReq::LoadFile(path.clone()));
            }
        }

        match req_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(BuildReq::Shutdown) => return,
            Ok(BuildReq::Configure {
                pob2_exe,
                build_xml,
                oauth_client_id,
                oauth_redirect_port,
                oauth_redirect_path,
            }) => {
                let xml_changed = build_xml != cfg_build_xml;
                cfg_pob2_exe = pob2_exe;
                cfg_build_xml = build_xml;
                cfg_oauth_client_id = oauth_client_id;
                cfg_oauth_redirect_port = oauth_redirect_port;
                cfg_oauth_redirect_path = oauth_redirect_path;
                let det = discover_pob2_exe(cfg_pob2_exe.as_deref());
                let _ = evt_tx.send(BuildEvt::Pob2ExeDetected(
                    det.as_ref().map(|p| p.display().to_string()),
                ));
                if xml_changed
                    && let Some(ref xml_str) = cfg_build_xml
                    && !xml_str.trim().is_empty()
                {
                    let p = PathBuf::from(xml_str.trim());
                    if p.is_file() {
                        let _ = req_tx_self.send(BuildReq::LoadFile(p));
                    }
                }
            }
            Ok(BuildReq::RefreshLocalBuilds) => {
                let _ = evt_tx.send(BuildEvt::LocalBuilds(discover_local_builds(&state_dir)));
            }
            Ok(BuildReq::LoadFile(path)) => {
                let _ = evt_tx.send(BuildEvt::Status(format!(
                    "Loading build {}…",
                    path.file_name().and_then(|s| s.to_str()).unwrap_or("")
                )));
                match ensure_client(&mut client, cfg_pob2_exe.as_deref(), &evt_tx)
                    .and_then(|c| c.load_build_file(&path))
                {
                    Ok(snap) => {
                        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                        watched_file = Some((path, mtime));
                        let _ = evt_tx.send(BuildEvt::Status(format!(
                            "Loaded {} (Lv{} {})",
                            snap.name, snap.level, snap.ascendancy
                        )));
                        let _ = evt_tx.send(BuildEvt::BuildLoaded(Box::new(snap)));
                    }
                    Err(e) => {
                        let _ = evt_tx.send(BuildEvt::Status(format!("Build load failed: {e}")));
                    }
                }
            }
            Ok(BuildReq::LoadCode { code, name }) => {
                let _ = evt_tx.send(BuildEvt::Status("Importing PoB2 share code…".into()));
                match ensure_client(&mut client, cfg_pob2_exe.as_deref(), &evt_tx)
                    .and_then(|c| c.load_share_code(&code, name.as_deref()))
                {
                    Ok(snap) => {
                        watched_file = None;
                        let _ = evt_tx.send(BuildEvt::Status(format!(
                            "Loaded {} (Lv{} {})",
                            snap.name, snap.level, snap.ascendancy
                        )));
                        let _ = evt_tx.send(BuildEvt::BuildLoaded(Box::new(snap)));
                    }
                    Err(e) => {
                        let _ = evt_tx.send(BuildEvt::Status(format!("Share code failed: {e}")));
                    }
                }
            }
            Ok(BuildReq::CompareClipboard {
                item_text,
                cursor_x,
                cursor_y,
            }) => {
                let Some(c) = client.as_mut() else {
                    continue;
                };
                match c.compare_clipboard_item(&item_text, (cursor_x, cursor_y)) {
                    Ok(Some(outcome)) => {
                        let _ = evt_tx.send(BuildEvt::ItemSimReady(Box::new(outcome)));
                    }
                    Ok(None) => {}
                    Err(e) => {
                        tracing::debug!(error = %e, "Ctrl+C pob2 item sim skipped/failed");
                    }
                }
            }
            Ok(BuildReq::EquipItem {
                slot,
                item_text,
                cursor,
            }) => {
                let t0 = std::time::Instant::now();
                // Non-destructive: stage swap in the warm pob2 session WITHOUT writing XML to disk
                // until the user explicitly clicks Save XML.
                match ensure_client(&mut client, cfg_pob2_exe.as_deref(), &evt_tx)
                    .and_then(|c| c.equip_item_in_session(&slot, &item_text))
                {
                    Ok(snap) => {
                        let count = snap.pending_swaps.len();
                        let _ = evt_tx.send(BuildEvt::Status(format!(
                            "Equipped into {slot} in-session ({count} unsaved swap{}) — click Save XML to persist",
                            if count == 1 { "" } else { "s" }
                        )));
                        if let Some((cx, cy)) = cursor {
                            let parsed = poe2_core::rare::parse_clipboard_item(&item_text);
                            let item_title = parsed
                                .as_ref()
                                .map(|it| {
                                    if !it.name.is_empty() && !it.base_type.is_empty() && it.name != it.base_type {
                                        format!("{} · {}", it.name, it.base_type)
                                    } else if !it.base_type.is_empty() {
                                        it.base_type.clone()
                                    } else {
                                        it.name.clone()
                                    }
                                })
                                .unwrap_or_else(|| slot.clone());
                            let _ = evt_tx.send(BuildEvt::ItemSimReady(Box::new(ItemSimOutcome {
                                card: poe2_core::models::HudUpgradeCard {
                                    anchor_x: cx,
                                    anchor_y: cy,
                                    verdict: poe2_core::models::UpgradeVerdict::Equipped,
                                    slot: slot.clone(),
                                    item_title,
                                    build_name: snap.name.clone(),
                                    dps_pct: 0.0,
                                    ehp_pct: 0.0,
                                    life_delta: 0.0,
                                    es_delta: 0.0,
                                    spirit_delta: 0.0,
                                    red_flags: Vec::new(),
                                    elapsed_ms: t0.elapsed().as_millis() as u64,
                                    price_headline: None,
                                    price_detail: None,
                                    craft_hud: None,
                                },
                                raw_item_text: item_text,
                                item_class: parsed.as_ref().map(|p| p.item_class.clone()).unwrap_or_default(),
                                rarity: parsed.as_ref().map(|p| p.rarity.clone()).unwrap_or_default(),
                            })));
                        }
                        let _ = evt_tx.send(BuildEvt::BuildLoaded(Box::new(snap)));
                    }
                    Err(e) => {
                        let _ = evt_tx.send(BuildEvt::Status(format!("Equip failed: {e}")));
                    }
                }
            }
            Ok(BuildReq::UndoLastSwap) => {
                let Some(c) = client.as_mut() else {
                    continue;
                };
                match c.undo_last_swap() {
                    Ok(Some((popped, snap))) => {
                        let _ = evt_tx.send(BuildEvt::Status(format!(
                            "Undid swap on {} ({} unsaved remaining)",
                            popped.slot,
                            snap.pending_swaps.len()
                        )));
                        let _ = evt_tx.send(BuildEvt::BuildLoaded(Box::new(snap)));
                    }
                    Ok(None) => {
                        let _ = evt_tx.send(BuildEvt::Status("No in-session swaps to undo.".into()));
                    }
                    Err(e) => {
                        let _ = evt_tx.send(BuildEvt::Status(format!("Undo swap failed: {e}")));
                    }
                }
            }
            Ok(BuildReq::UndoAllSwaps) => {
                let Some(c) = client.as_mut() else {
                    continue;
                };
                match c.undo_all_swaps() {
                    Ok(snap) => {
                        let _ = evt_tx.send(BuildEvt::Status(
                            "Reverted all unsaved in-session swaps.".into(),
                        ));
                        let _ = evt_tx.send(BuildEvt::BuildLoaded(Box::new(snap)));
                    }
                    Err(e) => {
                        let _ = evt_tx.send(BuildEvt::Status(format!("Undo All failed: {e}")));
                    }
                }
            }
            Ok(BuildReq::SaveBuildXml) => {
                let Some(c) = client.as_mut() else {
                    let _ = evt_tx.send(BuildEvt::Status("No active build loaded to save.".into()));
                    continue;
                };
                let save_path = watched_file
                    .as_ref()
                    .map(|(p, _)| p.clone())
                    .filter(|p| {
                        p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("xml"))
                    })
                    .unwrap_or_else(|| builds_dir.join("active-build.xml"));
                match c.save_active_xml(&save_path) {
                    Ok(snap) => {
                        let mtime = std::fs::metadata(&save_path).and_then(|m| m.modified()).ok();
                        watched_file = Some((save_path.clone(), mtime));
                        let _ = evt_tx.send(BuildEvt::Status(format!(
                            "Saved build XML to {}",
                            save_path.file_name().and_then(|s| s.to_str()).unwrap_or("build.xml")
                        )));
                        let _ = evt_tx.send(BuildEvt::BuildLoaded(Box::new(snap)));
                        let _ = evt_tx.send(BuildEvt::LocalBuilds(discover_local_builds(&state_dir)));
                    }
                    Err(e) => {
                        let _ = evt_tx.send(BuildEvt::Status(format!("Save XML failed: {e}")));
                    }
                }
            }
            Ok(BuildReq::ReloadFromDisk) => {
                let Some(c) = client.as_mut() else {
                    continue;
                };
                match c.reload_from_disk() {
                    Ok(snap) => {
                        if let Some(ref src) = snap.source_path {
                            let p = PathBuf::from(src);
                            let mtime = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
                            watched_file = Some((p, mtime));
                        }
                        let _ = evt_tx.send(BuildEvt::Status(format!(
                            "Reloaded {} from disk (in-session swaps cleared)",
                            snap.name
                        )));
                        let _ = evt_tx.send(BuildEvt::BuildLoaded(Box::new(snap)));
                    }
                    Err(e) => {
                        let _ = evt_tx.send(BuildEvt::Status(format!("Reload from disk failed: {e}")));
                    }
                }
            }
            Ok(BuildReq::WeightedTrade {
                slot,
                league,
                max_price,
            }) => {
                let Some(c) = client.as_mut() else {
                    let _ = evt_tx.send(BuildEvt::Status(
                        "Load a build first to compute Weighted Trade2 links.".into(),
                    ));
                    continue;
                };
                match c.compute_slot_weights(&slot, &league, true, max_price, "divine") {
                    Ok(res) => {
                        let summary = res
                            .top_weights
                            .iter()
                            .map(|(lbl, w)| format!("{lbl} ×{w:.1}"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        match open_url_in_browser(&res.trade_url) {
                            Ok(()) => {
                                let _ = evt_tx.send(BuildEvt::Status(format!(
                                    "Opened Flux-aware Weighted Trade2 for {} ({}): {}",
                                    res.slot, res.league, summary
                                )));
                            }
                            Err(e) => {
                                let _ = evt_tx.send(BuildEvt::Status(format!(
                                    "Weighted Trade2 built for {} ({}), browser launch failed: {e}",
                                    res.slot, summary
                                )));
                            }
                        }
                    }
                    Err(e) => {
                        let _ = evt_tx.send(BuildEvt::Status(format!(
                            "Weighted Trade2 failed for {slot}: {e}"
                        )));
                    }
                }
            }
            Ok(BuildReq::OAuthConnect) => {
                if oauth_busy {
                    continue;
                }
                let Some(cid) = cfg_oauth_client_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                else {
                    let _ = evt_tx.send(BuildEvt::Status(
                        "Set your OAuth Client ID in Settings first.".into(),
                    ));
                    continue;
                };
                oauth_busy = true;
                emit_oauth(&oauth_token, &oauth_chars, oauth_busy, &evt_tx);
                let port = cfg_oauth_redirect_port;
                let path = cfg_oauth_redirect_path.clone();
                let done_tx = oauth_done_tx.clone();
                let _ = evt_tx.send(BuildEvt::Status(format!(
                    "Opening browser for GGG OAuth (listening on localhost:{port})…"
                )));
                let _ = std::thread::Builder::new()
                    .name("poe2-oauth-pkce".into())
                    .spawn(move || {
                        let res = run_pkce_loopback_flow(
                            &cid,
                            port,
                            &path,
                            Duration::from_secs(180),
                            open_url_in_browser,
                        )
                        .map_err(|e| format!("{e:#}"));
                        let _ = done_tx.send(res);
                    });
            }
            Ok(BuildReq::OAuthDisconnect) => {
                oauth_token = None;
                oauth_chars.clear();
                oauth_busy = false;
                let _ = std::fs::remove_file(&token_path);
                let _ = evt_tx.send(BuildEvt::Status("Disconnected GGG OAuth.".into()));
                emit_oauth(&oauth_token, &oauth_chars, oauth_busy, &evt_tx);
            }
            Ok(BuildReq::OAuthRefreshCharacters) => {
                let Some(tok) = ensure_valid_token(
                    &mut oauth_token,
                    cfg_oauth_client_id.as_deref(),
                    &token_path,
                ) else {
                    emit_oauth(&oauth_token, &oauth_chars, oauth_busy, &evt_tx);
                    continue;
                };
                match list_poe2_characters(&tok.access_token) {
                    Ok(chars) => {
                        let count = chars.len();
                        oauth_chars = chars;
                        let _ = evt_tx.send(BuildEvt::Status(format!(
                            "Found {count} PoE2 character(s) via GGG OAuth"
                        )));
                        emit_oauth(&oauth_token, &oauth_chars, oauth_busy, &evt_tx);
                    }
                    Err(e) => {
                        let _ = evt_tx.send(BuildEvt::Status(format!(
                            "Character list fetch failed: {e}"
                        )));
                    }
                }
            }
            Ok(BuildReq::OAuthImportCharacter(char_name)) => {
                let Some(tok) = ensure_valid_token(
                    &mut oauth_token,
                    cfg_oauth_client_id.as_deref(),
                    &token_path,
                ) else {
                    let _ = evt_tx.send(BuildEvt::Status(
                        "Not connected to GGG OAuth — connect first.".into(),
                    ));
                    continue;
                };
                let _ = evt_tx.send(BuildEvt::Status(format!(
                    "Fetching {char_name} from GGG Character API…"
                )));
                match fetch_poe2_character_json(&tok.access_token, &char_name) {
                    Ok(raw_json) => {
                        let safe_name = sanitize_filename(&char_name);
                        let saved_path = builds_dir.join(format!("{safe_name}.ggg.json"));
                        let _ = std::fs::write(&saved_path, &raw_json);
                        match ensure_client(&mut client, cfg_pob2_exe.as_deref(), &evt_tx)
                            .and_then(|c| {
                                c.load_ggg_character_json(&raw_json, &char_name, Some(&saved_path))
                            }) {
                            Ok(snap) => {
                                watched_file = None;
                                let _ = evt_tx.send(BuildEvt::Status(format!(
                                    "Synced {} (Lv{} {}) via GGG API",
                                    snap.name, snap.level, snap.ascendancy
                                )));
                                let _ = evt_tx.send(BuildEvt::BuildLoaded(Box::new(snap)));
                                let _ = evt_tx.send(BuildEvt::LocalBuilds(discover_local_builds(
                                    &state_dir,
                                )));
                            }
                            Err(e) => {
                                let _ = evt_tx.send(BuildEvt::Status(format!(
                                    "pob2 import failed for {char_name}: {e}"
                                )));
                            }
                        }
                    }
                    Err(e) => {
                        let _ = evt_tx.send(BuildEvt::Status(format!(
                            "Failed to fetch {char_name}: {e}"
                        )));
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn ensure_client<'a>(
    client: &'a mut Option<Pob2Client>,
    exe_cfg: Option<&str>,
    evt_tx: &mpsc::Sender<BuildEvt>,
) -> anyhow::Result<&'a mut Pob2Client> {
    let Some(exe) = discover_pob2_exe(exe_cfg) else {
        let _ = evt_tx.send(BuildEvt::Pob2ExeDetected(None));
        anyhow::bail!("pob2.exe not found — configure its path in Settings or build pob2-core");
    };
    let _ = evt_tx.send(BuildEvt::Pob2ExeDetected(Some(exe.display().to_string())));
    let need_spawn = match client {
        None => true,
        Some(c) => c.exe_path() != exe.as_path() || !c.is_alive(),
    };
    if need_spawn {
        *client = Some(Pob2Client::spawn(&exe)?);
    }
    client
        .as_mut()
        .ok_or_else(|| anyhow::anyhow!("pob2.exe client unavailable after spawn"))
}

fn ensure_valid_token(
    slot: &mut Option<OAuthToken>,
    client_id: Option<&str>,
    token_path: &Path,
) -> Option<OAuthToken> {
    let tok = slot.clone()?;
    if !tok.is_expired() {
        return Some(tok);
    }
    if let (Some(cid), Some(rt)) = (client_id, tok.refresh_token.as_deref())
        && let Ok(fresh) = refresh_access_token(cid, rt)
    {
        let _ = fresh.save_atomic(token_path);
        *slot = Some(fresh.clone());
        return Some(fresh);
    }
    Some(tok)
}

fn sanitize_filename(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() { "character".into() } else { s }
}

pub(crate) fn open_url_in_browser(url: &str) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::{PCWSTR, w};

        // Use Win32 ShellExecuteW directly so `&` query separators in OAuth URLs are preserved verbatim.
        let url_w: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        let res = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(url_w.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        if (res.0 as isize) <= 32 {
            anyhow::bail!("ShellExecuteW failed to open browser (code {})", res.0 as isize);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = url;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn browser_launcher_uses_shell_execute_and_never_cmd_start() {
        // Regression guard: `cmd.exe /C start` truncates OAuth URLs at `&`, dropping `redirect_uri`.
        let src = include_str!("build_worker.rs");
        let code_before_tests = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(
            code_before_tests.contains("ShellExecuteW"),
            "open_url_in_browser must use ShellExecuteW"
        );
        assert!(
            !code_before_tests.contains("cmd.exe"),
            "open_url_in_browser must never invoke cmd.exe (truncates '&' in query strings)"
        );
    }
}
