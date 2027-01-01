//! Native Windows desktop shell for `PoE2 Crafting Bench`:
//! - Single-instance Win32 mutex (re-launching focuses the existing window)
//! - Native Rust GPUI (`gpui 0.2.2`) Companion window — zero Chromium/WebView2 processes
//! - Native Windows System Tray (`tray-icon`) on a dedicated blocking Win32 message thread —
//!   closing the window hides it to the tray (0% UI CPU/GPU) while the passive PoE2 HUD stays live.

#![cfg(windows)]

use crate::gpui_app::LedgerApp;
use crate::web::{CompanionSnapshot, WebCmd};
use anyhow::Result;
use futures::{StreamExt, channel::mpsc as fmpsc};
use poe2_core::item_filter::FilterDb;
use gpui::{
    App, Application, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions,
    prelude::*, px, size,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{
    Icon as TrayIconImg, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, FindWindowW, GetMessageW, IsWindowVisible, MB_ICONERROR, MB_OK, MSG,
    MessageBoxW, PostThreadMessageW, SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    TranslateMessage, WM_APP,
};
use windows::core::{PCWSTR, w};

const WINDOW_TITLE: &str = "PoE2 Crafting Bench";
const EMBEDDED_ICO: &[u8] = include_bytes!("../../../assets/poe2-ledger.ico");
const FONT_CINZEL_TTF: &[u8] = include_bytes!("../assets/fonts/Cinzel.ttf");
const FONT_INTER_TTF: &[u8] = include_bytes!("../assets/fonts/Inter.ttf");
const WM_TRAY_SYNC: u32 = WM_APP + 17;

/// RAII guard for the Win32 single-instance mutex.
pub struct SingleInstanceGuard(HANDLE);

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Acquire single-instance mutex. If another instance is already running, restore/focus its
/// window and return `Ok(None)` so this process can exit cleanly.
pub fn acquire_single_instance() -> Result<Option<SingleInstanceGuard>> {
    unsafe {
        let handle = CreateMutexW(None, false, w!("Local\\poe2-crafting-bench-single-instance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            if let Some(hwnd) = find_companion_hwnd() {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
            return Ok(None);
        }
        Ok(Some(SingleInstanceGuard(handle)))
    }
}

/// Display a native Win32 error dialog when launching without a console (release builds).
pub fn show_error_dialog(title: &str, message: &str) {
    let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let msg_w: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR::from_raw(msg_w.as_ptr()),
            PCWSTR::from_raw(title_w.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[derive(Debug, Clone)]
enum AppEvent {
    ShowWindow,
    HiddenToTray,
    Quit,
}

/// Delay after hiding the Companion window to tray before invoking `IDXGIDevice3::Trim` so
/// immediate hide/show toggles do not stall restore while normal hides release VRAM cleanly.
const HIDDEN_VRAM_TRIM_DELAY: Duration = Duration::from_millis(300);

/// Pure gating predicate: invoke DXGI/D3D11 VRAM trim only when the Companion window is hidden.
pub(crate) fn should_run_vram_trim(window_visible: bool) -> bool {
    !window_visible
}

fn schedule_hidden_vram_trim(window_visible: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new()
        .name("poe2-vram-trim".into())
        .spawn(move || {
            std::thread::sleep(HIDDEN_VRAM_TRIM_DELAY);
            if should_run_vram_trim(window_visible.load(Ordering::Acquire)) {
                let trimmed = poe2_win::trim_gpu_memory();
                tracing::debug!(trimmed, "Companion hidden to tray — DXGI VRAM trim complete");
            }
        });
}

#[derive(Default)]
struct TraySyncState {
    thread_id: u32,
    latest_status: Option<(bool, bool)>,
    quit: bool,
}

/// Thread-safe handle allowing the HUD worker to sync live status into the Windows System Tray.
#[derive(Clone)]
pub struct TrayHandle {
    state: Arc<Mutex<TraySyncState>>,
}

impl TrayHandle {
    pub fn update_status(&self, hud_enabled: bool, poe_attached: bool) {
        let tid = {
            let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
            g.latest_status = Some((hud_enabled, poe_attached));
            g.thread_id
        };
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_TRAY_SYNC, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn shutdown(&self) {
        let tid = {
            let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
            g.quit = true;
            g.thread_id
        };
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_TRAY_SYNC, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Lightweight desktop coordination bundle created before spawning the HUD worker so `TrayHandle`
/// is available immediately.
pub struct DesktopLoop {
    tray_state: Arc<Mutex<TraySyncState>>,
}

impl DesktopLoop {
    pub fn new() -> (Self, TrayHandle) {
        let tray_state = Arc::new(Mutex::new(TraySyncState::default()));
        let handle = TrayHandle {
            state: Arc::clone(&tray_state),
        };
        (Self { tray_state }, handle)
    }
}

fn find_companion_hwnd() -> Option<HWND> {
    let title_w: Vec<u16> = WINDOW_TITLE.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let hwnd = FindWindowW(None, PCWSTR::from_raw(title_w.as_ptr())).ok()?;
        if hwnd.0.is_null() { None } else { Some(hwnd) }
    }
}

/// Returns `true` if the native GPUI Companion window is currently visible on screen.
pub fn is_companion_window_visible() -> bool {
    find_companion_hwnd()
        .map(|hwnd| unsafe { IsWindowVisible(hwnd).as_bool() })
        .unwrap_or(false)
}

fn apply_dark_titlebar(hwnd: HWND) {
    let dark: i32 = 1;
    // COLORREF is 0x00BBGGRR — matches #0d0c0a obsidian header
    let caption_color: u32 = 0x000A_0C0D;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&raw const caption_color).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

fn load_tray_icon() -> Option<TrayIconImg> {
    let img = image::load_from_memory(EMBEDDED_ICO).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    TrayIconImg::from_rgba(rgba.into_raw(), w, h).ok()
}

fn spawn_tray_thread(
    tray_state: Arc<Mutex<TraySyncState>>,
    app_tx: fmpsc::UnboundedSender<AppEvent>,
    cmd_tx: mpsc::Sender<WebCmd>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("poe2-crafting-bench-tray".into())
        .spawn(move || {
            let tid = unsafe { GetCurrentThreadId() };
            let initial_status = {
                let mut g = tray_state.lock().unwrap_or_else(|e| e.into_inner());
                g.thread_id = tid;
                if g.quit {
                    return;
                }
                g.latest_status
            };

            let menu = Menu::new();
            let mi_open = MenuItem::new("Open PoE2 Crafting Bench", true, None);
            let mi_toggle = MenuItem::new("Hide / Disable HUD Overlay (Alt+F)", true, None);
            let mi_shot = MenuItem::new("Diagnostic Snapshot (Alt+Shift+F)", true, None);
            let mi_refresh = MenuItem::new("Refresh Prices", true, None);
            let mi_data = MenuItem::new("Open Data Folder", true, None);
            let mi_quit = MenuItem::new("Quit PoE2 Crafting Bench", true, None);

            let id_open = mi_open.id().clone();
            let id_toggle = mi_toggle.id().clone();
            let id_shot = mi_shot.id().clone();
            let id_refresh = mi_refresh.id().clone();
            let id_data = mi_data.id().clone();
            let id_quit = mi_quit.id().clone();

            let _ = menu.append(&mi_open);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&mi_toggle);
            let _ = menu.append(&mi_shot);
            let _ = menu.append(&mi_refresh);
            let _ = menu.append(&mi_data);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&mi_quit);

            let mut tray_builder = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("PoE2 Crafting Bench — HUD ON · Waiting for PoE2");
            if let Some(icon) = load_tray_icon() {
                tray_builder = tray_builder.with_icon(icon);
            }
            let mut tray_icon = tray_builder.build().ok();

            let apply_status =
                |tray: &Option<tray_icon::TrayIcon>, hud_enabled: bool, poe_attached: bool| {
                    let hud_txt = if hud_enabled { "HUD ON" } else { "HUD OFF" };
                    let poe_txt = if poe_attached {
                        "PoE2 Attached"
                    } else {
                        "Waiting for PoE2"
                    };
                    let tip = format!("PoE2 Crafting Bench — {hud_txt} · {poe_txt}");
                    if let Some(t) = tray {
                        let _ = t.set_tooltip(Some(tip));
                    }
                    let toggle_label = if hud_enabled {
                        "Pause HUD Overlay (Alt+F)"
                    } else {
                        "Resume HUD Overlay (Alt+F)"
                    };
                    mi_toggle.set_text(toggle_label);
                };

            if let Some((hud_on, poe_on)) = initial_status {
                apply_status(&tray_icon, hud_on, poe_on);
            }

            let menu_app_tx = app_tx.clone();
            let menu_cmd_tx = cmd_tx.clone();
            MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
                if ev.id == id_open {
                    let _ = menu_app_tx.unbounded_send(AppEvent::ShowWindow);
                } else if ev.id == id_toggle {
                    let _ = menu_cmd_tx.send(WebCmd::ToggleHud);
                } else if ev.id == id_shot {
                    let _ = menu_cmd_tx.send(WebCmd::TakeScreenshot);
                } else if ev.id == id_refresh {
                    let _ = menu_cmd_tx.send(WebCmd::RefreshPrices);
                } else if ev.id == id_data {
                    let _ = menu_cmd_tx.send(WebCmd::OpenDataFolder);
                } else if ev.id == id_quit {
                    let _ = menu_app_tx.unbounded_send(AppEvent::Quit);
                }
            }));

            let click_app_tx = app_tx;
            TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| match ev {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    let _ = click_app_tx.unbounded_send(AppEvent::ShowWindow);
                }
                _ => {}
            }));

            // Blocking Win32 message loop for the System Tray window (0.00% CPU while idle)
            let mut msg = MSG::default();
            loop {
                let res = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                if res.0 <= 0 {
                    break;
                }
                if msg.message == WM_TRAY_SYNC {
                    let (quit, status) = {
                        let g = tray_state.lock().unwrap_or_else(|e| e.into_inner());
                        (g.quit, g.latest_status)
                    };
                    if quit {
                        break;
                    }
                    if let Some((hud_on, poe_on)) = status {
                        apply_status(&tray_icon, hud_on, poe_on);
                    }
                    continue;
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            // Drop tray icon cleanly before thread exits so Windows removes the taskbar glyph
            tray_icon.take();
        })
}

/// Launch the native GPUI Companion window + Windows System Tray on the main thread.
/// Blocks until the user chooses "Quit PoE2 Crafting Bench" from the System Tray menu.
#[allow(clippy::too_many_arguments)]
pub fn run_desktop_app(
    desktop_loop: DesktopLoop,
    state_dir: &Path,
    start_minimized: bool,
    web_snap: Arc<Mutex<CompanionSnapshot>>,
    item_icons: Arc<HashMap<String, PathBuf>>,
    filter_db: Arc<FilterDb>,
    cmd_tx: mpsc::Sender<WebCmd>,
    shutdown_flag: Arc<AtomicBool>,
    worker_done: Arc<AtomicBool>,
    worker_handle: std::thread::JoinHandle<()>,
) -> Result<()> {
    let tray_handle = TrayHandle {
        state: Arc::clone(&desktop_loop.tray_state),
    };
    let (app_tx, mut app_rx) = fmpsc::unbounded::<AppEvent>();
    let app_tx_for_close = app_tx.clone();
    let tray_thread = spawn_tray_thread(desktop_loop.tray_state, app_tx, cmd_tx.clone())?;

    let state_dir_owned = state_dir.to_path_buf();
    let window_visible = Arc::new(AtomicBool::new(!start_minimized));

    let mut worker_handle = Some(worker_handle);
    let mut tray_thread = Some(tray_thread);

    Application::new().run(move |cx: &mut App| {
        if let Err(err) = cx.text_system().add_fonts(vec![
            std::borrow::Cow::Borrowed(FONT_CINZEL_TTF),
            std::borrow::Cow::Borrowed(FONT_INTER_TTF),
        ]) {
            tracing::warn!(error = %err, "failed to register embedded Cinzel/Inter fonts");
        }

        let bounds = Bounds::centered(None, size(px(1280.0), px(860.0)), cx);
        let vis_for_view = Arc::clone(&window_visible);
        let vis_for_close = Arc::clone(&window_visible);
        let snap_for_view = Arc::clone(&web_snap);
        let icons_for_view = Arc::clone(&item_icons);
        let db_for_view = Arc::clone(&filter_db);
        let sdir_for_view = state_dir_owned.clone();
        let cmd_for_view = cmd_tx.clone();

        let win_handle = match cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(SharedString::from(WINDOW_TITLE)),
                    ..Default::default()
                }),
                focus: !start_minimized,
                show: !start_minimized,
                ..Default::default()
            },
            move |window, cx| {
                // Intercept close (X) -> hide to System Tray instead of quitting the HUD
                let close_app_tx = app_tx_for_close.clone();
                window.on_window_should_close(cx, move |_w, _cx| {
                    vis_for_close.store(false, Ordering::Release);
                    if let Some(hwnd) = find_companion_hwnd() {
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        }
                    }
                    let _ = close_app_tx.unbounded_send(AppEvent::HiddenToTray);
                    schedule_hidden_vram_trim(Arc::clone(&vis_for_close));
                    false
                });

                cx.new(|cx| {
                    LedgerApp::new(
                        snap_for_view,
                        icons_for_view,
                        db_for_view,
                        sdir_for_view,
                        cmd_for_view,
                        vis_for_view,
                        cx,
                    )
                })
            },
        ) {
            Ok(h) => h,
            Err(err) => {
                tracing::error!(error = %err, "failed to open GPUI companion window");
                cx.quit();
                return;
            }
        };

        if let Some(hwnd) = find_companion_hwnd() {
            apply_dark_titlebar(hwnd);
            if start_minimized {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                schedule_hidden_vram_trim(Arc::clone(&window_visible));
            }
        }
        if !start_minimized {
            cx.activate(true);
        }

        // Listen for System Tray commands (ShowWindow / Quit) without any polling
        let vis_for_events = Arc::clone(&window_visible);
        let cmd_for_quit = cmd_tx.clone();
        let shutdown_for_quit = Arc::clone(&shutdown_flag);
        let worker_done_for_quit = Arc::clone(&worker_done);
        let tray_for_quit = tray_handle.clone();

        cx.spawn(async move |cx| {
            while let Some(ev) = app_rx.next().await {
                match ev {
                    AppEvent::ShowWindow => {
                        vis_for_events.store(true, Ordering::Release);
                        if let Some(hwnd) = find_companion_hwnd() {
                            unsafe {
                                let _ = ShowWindow(hwnd, SW_SHOW);
                                let _ = ShowWindow(hwnd, SW_RESTORE);
                                let _ = SetForegroundWindow(hwnd);
                            }
                        }
                        let _ = cx.update(|cx| {
                            let _ = win_handle.update(cx, |app, window, cx| {
                                window.activate_window();
                                app.force_refresh(cx);
                            });
                            cx.activate(true);
                        });
                    }
                    AppEvent::HiddenToTray => {
                        let _ = cx.update(|cx| {
                            let _ = win_handle.update(cx, |app, _window, _cx| {
                                // Drop heavy cached diagnostic textures without triggering a hidden paint.
                                app.on_hidden_to_tray();
                            });
                        });
                    }
                    AppEvent::Quit => {
                        shutdown_for_quit.store(true, Ordering::SeqCst);
                        let _ = cmd_for_quit.send(WebCmd::Quit);
                        tray_for_quit.shutdown();
                        if let Some(th) = tray_thread.take() {
                            let _ = th.join();
                        }
                        if let Some(h) = worker_handle.take() {
                            let deadline = Instant::now() + Duration::from_secs(2);
                            while !worker_done_for_quit.load(Ordering::Acquire)
                                && Instant::now() < deadline
                            {
                                std::thread::sleep(Duration::from_millis(20));
                            }
                            if worker_done_for_quit.load(Ordering::Acquire) {
                                let _ = h.join();
                            } else {
                                tracing::warn!(
                                    "hud worker did not exit within 2s on quit; exiting cleanly"
                                );
                            }
                        }
                        let _ = cx.update(|cx| cx.quit());
                        break;
                    }
                }
            }
        })
        .detach();
    });

    Ok(())
}
