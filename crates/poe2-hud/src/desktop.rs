//! Native Windows desktop shell for `poe2-hud`:
//! - Single-instance Win32 mutex (re-launching focuses the existing window)
//! - Native WebView2 window (`tao` + `wry`) with dark obsidian titlebar & embedded PoE2 icon
//! - Native Windows System Tray (`tray-icon`) — closing the window minimizes to tray while the
//!   passive PoE2 HUD stays live; right-click tray menu controls HUD or quits cleanly.

#![cfg(windows)]

use crate::web::WebCmd;
use anyhow::Result;
use std::path::Path;
use std::sync::mpsc;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::windows::WindowExtWindows;
use tao::window::{Icon as WindowIcon, Window, WindowBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon as TrayIconImg, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
};
use windows::core::w;
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

const WINDOW_TITLE: &str = "poe2-hud — Stash Tracker & Companion";
const EMBEDDED_ICO: &[u8] = include_bytes!("../../../assets/poe2pricer.ico");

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
        let handle = CreateMutexW(None, false, w!("Local\\poe2-hud-single-instance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            if let Ok(hwnd) = FindWindowW(None, w!("poe2-hud — Stash Tracker & Companion"))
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

#[derive(Debug, Clone)]
enum AppEvent {
    ShowWindow,
    ToggleHud,
    TakeScreenshot,
    RefreshPrices,
    OpenDataFolder,
    Quit,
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
/// Blocks until the user chooses "Quit poe2-hud" from the tray menu.
pub fn run_desktop_app(
    url: String,
    state_dir: &Path,
    start_minimized: bool,
    cmd_tx: mpsc::Sender<WebCmd>,
    worker_handle: std::thread::JoinHandle<()>,
) -> Result<()> {
    let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let (win_icon, tray_icon_img) = load_icons();

    let window = WindowBuilder::new()
        .with_title(WINDOW_TITLE)
        .with_inner_size(LogicalSize::new(1280.0, 860.0))
        .with_min_inner_size(LogicalSize::new(860.0, 600.0))
        .with_window_icon(win_icon)
        .with_visible(!start_minimized)
        .build(&event_loop)?;

    apply_dark_titlebar(&window);

    // Store WebView2 profile under %LOCALAPPDATA%\poe2-hud\webview2 so read-only install folders
    // (like Program Files) always work.
    let webview_dir = state_dir.join("webview2");
    let _ = std::fs::create_dir_all(&webview_dir);
    let mut web_context = WebContext::new(Some(webview_dir));

    let mut webview = Some(
        WebViewBuilder::new_with_web_context(&mut web_context)
            .with_url(&url)
            .with_background_color((12, 11, 9, 255))
            .with_devtools(cfg!(debug_assertions))
            .with_new_window_req_handler(|target_url, _features| {
                if target_url.starts_with("http://") || target_url.starts_with("https://") {
                    let _ = std::process::Command::new("cmd")
                        .args(["/C", "start", "", &target_url])
                        .spawn();
                }
                NewWindowResponse::Deny
            })
            .build(&window)?,
    );

    // Build native System Tray menu
    let menu = Menu::new();
    let mi_open = MenuItem::new("Open Stash Tracker", true, None);
    let mi_toggle = MenuItem::new("Toggle HUD Overlay (Alt+F)", true, None);
    let mi_shot = MenuItem::new("Take HUD Screenshot (Alt+Shift+F)", true, None);
    let mi_refresh = MenuItem::new("Refresh Prices", true, None);
    let mi_data = MenuItem::new("Open Data Folder", true, None);
    let mi_quit = MenuItem::new("Quit poe2-hud", true, None);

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
        .with_tooltip("poe2-hud — PoE2 Stash Tracker & Passive HUD");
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
                window.set_visible(false);
            }
            Event::UserEvent(app_ev) => match app_ev {
                AppEvent::ShowWindow => show_and_focus(&window),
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
                AppEvent::Quit => {
                    let _ = cmd_tx.send(WebCmd::Quit);
                    // Drop tray icon and webview cleanly before exiting
                    tray_icon.take();
                    webview.take();
                    if let Some(h) = worker_handle.take() {
                        let _ = h.join();
                    }
                    *control_flow = ControlFlow::Exit;
                }
            },
            _ => {}
        }
    });
}
