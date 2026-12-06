//! Native Windows desktop shell for `poe2-ledger`:
//! - Single-instance Win32 mutex (re-launching focuses the existing window)
//! - Native WebView2 window (`tao` + `wry`) with dark obsidian titlebar & embedded PoE2 icon
//! - Native Windows System Tray (`tray-icon`) — closing the window minimizes to tray while the
//!   passive PoE2 HUD stays live; right-click tray menu controls HUD or quits cleanly.

#![cfg(windows)]

use crate::web::WebCmd;
use anyhow::Result;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::WindowExtWindows;
use tao::window::{Icon as WindowIcon, Window, WindowBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon as TrayIconImg, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, MB_ICONERROR, MB_OK, MessageBoxW, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL,
    SetForegroundWindow, ShowWindow,
};
use windows::core::{PCWSTR, w};
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

const WINDOW_TITLE: &str = "poe2-ledger — Stash Ledger & Companion";
const EMBEDDED_ICO: &[u8] = include_bytes!("../../../assets/poe2-ledger.ico");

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
        let handle = CreateMutexW(None, false, w!("Local\\poe2-ledger-single-instance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            if let Ok(hwnd) = FindWindowW(None, w!("poe2-ledger — Stash Ledger & Companion"))
                && !hwnd.0.is_null()
            {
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

/// Open an `http://` or `https://` URL directly via Win32 `ShellExecuteW` (zero `cmd.exe`
/// shell injection, zero console flash).
pub fn open_url_shell(url: &str) {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    let url_w: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            PCWSTR::from_raw(url_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

#[derive(Debug, Clone)]
enum AppEvent {
    ShowWindow,
    ToggleHud,
    TakeScreenshot,
    RefreshPrices,
    OpenDataFolder,
    UpdateStatus {
        hud_enabled: bool,
        poe_attached: bool,
    },
    Quit,
}

/// Thread-safe handle allowing the HUD worker to sync live status into the Windows System Tray.
#[derive(Clone)]
pub struct TrayHandle {
    proxy: EventLoopProxy<AppEvent>,
}

impl TrayHandle {
    pub fn update_status(&self, hud_enabled: bool, poe_attached: bool) {
        let _ = self.proxy.send_event(AppEvent::UpdateStatus {
            hud_enabled,
            poe_attached,
        });
    }
}

/// Main-thread desktop event loop prepared before spawning the HUD worker so `TrayHandle`
/// is available immediately.
pub struct DesktopLoop {
    event_loop: EventLoop<AppEvent>,
}

impl DesktopLoop {
    pub fn new() -> (Self, TrayHandle) {
        let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();
        let proxy = event_loop.create_proxy();
        (Self { event_loop }, TrayHandle { proxy })
    }
}

fn load_icons() -> (Option<WindowIcon>, Option<TrayIconImg>) {
    let Ok(img) = image::load_from_memory(EMBEDDED_ICO) else {
        return (None, None);
    };
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let bytes = rgba.into_raw();
    let win_icon = WindowIcon::from_rgba(bytes.clone(), w, h).ok();
    let tray_icon = TrayIconImg::from_rgba(bytes, w, h).ok();
    (win_icon, tray_icon)
}

fn apply_dark_titlebar(window: &Window) {
    let hwnd = HWND(window.hwnd() as *mut std::ffi::c_void);
    let dark: i32 = 1;
    // COLORREF is 0x00BBGGRR — matches #14120f obsidian header
    let caption_color: u32 = 0x000F_1214;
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

fn show_and_focus(window: &Window) {
    window.set_visible(true);
    window.set_minimized(false);
    window.set_focus();
}

/// Launch the native desktop window + Windows System Tray on the main thread.
/// Falls back cleanly to default browser + System Tray if WebView2 runtime is unavailable.
/// Blocks until the user chooses "Quit poe2-hud" from the tray menu.
#[allow(clippy::too_many_arguments)]
pub fn run_desktop_app(
    desktop_loop: DesktopLoop,
    url: String,
    state_dir: &Path,
    start_minimized: bool,
    cmd_tx: mpsc::Sender<WebCmd>,
    shutdown_flag: Arc<AtomicBool>,
    worker_done: Arc<AtomicBool>,
    worker_handle: std::thread::JoinHandle<()>,
) -> Result<()> {
    let event_loop = desktop_loop.event_loop;
    let proxy = event_loop.create_proxy();

    let (win_icon, tray_icon_img) = load_icons();

    let built_window = WindowBuilder::new()
        .with_title(WINDOW_TITLE)
        .with_inner_size(LogicalSize::new(1280.0, 860.0))
        .with_min_inner_size(LogicalSize::new(860.0, 600.0))
        .with_window_icon(win_icon)
        .with_visible(!start_minimized)
        .build(&event_loop)?;

    apply_dark_titlebar(&built_window);

    // Store WebView2 profile under %LOCALAPPDATA%\poe2-ledger\webview2 so read-only install folders
    // (like Program Files) always work.
    let webview_dir = state_dir.join("webview2");
    let _ = std::fs::create_dir_all(&webview_dir);
    let mut web_context = WebContext::new(Some(webview_dir));

    let (mut window, mut webview) = match WebViewBuilder::new_with_web_context(&mut web_context)
        .with_url(&url)
        .with_background_color((12, 11, 9, 255))
        .with_devtools(cfg!(debug_assertions))
        .with_new_window_req_handler(|target_url, _features| {
            open_url_shell(&target_url);
            NewWindowResponse::Deny
        })
        .build(&built_window)
    {
        Ok(wv) => (Some(built_window), Some(wv)),
        Err(e) => {
            tracing::warn!(
                error = %e,
                url = %url,
                "WebView2 runtime unavailable; opening companion UI in default browser and keeping System Tray active"
            );
            built_window.set_visible(false);
            drop(built_window);
            if !start_minimized {
                open_url_shell(&url);
            }
            (None, None)
        }
    };

    // Build native System Tray menu
    let menu = Menu::new();
    let mi_open = MenuItem::new("Open Stash Tracker", true, None);
    let mi_toggle = MenuItem::new("Pause HUD Overlay (Alt+F)", true, None);
    let mi_shot = MenuItem::new("Take HUD Screenshot (Alt+Shift+F)", true, None);
    let mi_refresh = MenuItem::new("Refresh Prices", true, None);
    let mi_data = MenuItem::new("Open Data Folder", true, None);
    let mi_quit = MenuItem::new("Quit poe2-ledger", true, None);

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
        .with_tooltip("poe2-ledger — HUD ON · Waiting for PoE2");
    if let Some(icon) = tray_icon_img {
        tray_builder = tray_builder.with_icon(icon);
    }
    let mut tray_icon = tray_builder.build().ok();

    let menu_proxy = proxy.clone();
    MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
        if ev.id == id_open {
            let _ = menu_proxy.send_event(AppEvent::ShowWindow);
        } else if ev.id == id_toggle {
            let _ = menu_proxy.send_event(AppEvent::ToggleHud);
        } else if ev.id == id_shot {
            let _ = menu_proxy.send_event(AppEvent::TakeScreenshot);
        } else if ev.id == id_refresh {
            let _ = menu_proxy.send_event(AppEvent::RefreshPrices);
        } else if ev.id == id_data {
            let _ = menu_proxy.send_event(AppEvent::OpenDataFolder);
        } else if ev.id == id_quit {
            let _ = menu_proxy.send_event(AppEvent::Quit);
        }
    }));

    let tray_proxy = proxy;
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
            let _ = tray_proxy.send_event(AppEvent::ShowWindow);
        }
        _ => {}
    }));

    let mut worker_handle = Some(worker_handle);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                // Minimize to System Tray so the passive PoE2 HUD stays active
                if let Some(ref w) = window {
                    w.set_visible(false);
                }
            }
            Event::UserEvent(app_ev) => match app_ev {
                AppEvent::ShowWindow => {
                    if webview.is_some()
                        && let Some(ref w) = window
                    {
                        show_and_focus(w);
                    } else {
                        open_url_shell(&url);
                    }
                }
                AppEvent::ToggleHud => {
                    let _ = cmd_tx.send(WebCmd::ToggleHud);
                }
                AppEvent::TakeScreenshot => {
                    let _ = cmd_tx.send(WebCmd::TakeScreenshot);
                }
                AppEvent::RefreshPrices => {
                    let _ = cmd_tx.send(WebCmd::RefreshPrices);
                }
                AppEvent::OpenDataFolder => {
                    let _ = cmd_tx.send(WebCmd::OpenDataFolder);
                }
                AppEvent::UpdateStatus {
                    hud_enabled,
                    poe_attached,
                } => {
                    let hud_txt = if hud_enabled { "HUD ON" } else { "HUD OFF" };
                    let poe_txt = if poe_attached {
                        "PoE2 Attached"
                    } else {
                        "Waiting for PoE2"
                    };
                    let tip = format!("poe2-ledger — {hud_txt} · {poe_txt}");
                    if let Some(ref tray) = tray_icon {
                        let _ = tray.set_tooltip(Some(tip));
                    }
                    let toggle_label = if hud_enabled {
                        "Pause HUD Overlay (Alt+F)"
                    } else {
                        "Resume HUD Overlay (Alt+F)"
                    };
                    mi_toggle.set_text(toggle_label);
                }
                AppEvent::Quit => {
                    shutdown_flag.store(true, Ordering::SeqCst);
                    let _ = cmd_tx.send(WebCmd::Quit);
                    // Drop tray icon, webview, and window cleanly before exiting
                    tray_icon.take();
                    webview.take();
                    window.take();
                    if let Some(h) = worker_handle.take() {
                        let deadline = Instant::now() + Duration::from_secs(2);
                        while !worker_done.load(Ordering::Acquire) && Instant::now() < deadline {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        if worker_done.load(Ordering::Acquire) {
                            let _ = h.join();
                        } else {
                            tracing::warn!(
                                "hud worker did not exit within 2s on quit; exiting cleanly"
                            );
                        }
                    }
                    *control_flow = ControlFlow::Exit;
                }
            },
            _ => {}
        }
    });
}
