//! The overlay window: click-through, always on top and never focused, with a transparent
//! DirectComposition surface that `painter` paints.

use super::fonts::FontSizes;
use super::painter::Painter;
use super::scene::{layout_scene, scene_scale};
use poe2_core::models::{HudScene, PixelBox};
use std::path::Path;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HTTRANSPARENT, HWND_TOPMOST,
    IsIconic, LWA_ALPHA, MSG, PM_REMOVE, PeekMessageW, RegisterClassExW, SC_MINIMIZE, SW_HIDE,
    SW_SHOWNA, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetWindowDisplayAffinity, SetWindowPos, ShowWindow,
    TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_NCHITTEST, WM_SYSCOMMAND, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{Interface, w};

pub fn enable_per_monitor_dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn pump_messages() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Restore the overlay window without stealing focus if Windows or an external shortcut
/// (e.g. Win+D / Show Desktop) minimized it (`IsIconic`).
fn ensure_not_minimized(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }
}

unsafe extern "system" fn overlay_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    if msg == WM_SYSCOMMAND && (wparam.0 & 0xFFF0) == SC_MINIMIZE as usize {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

pub struct CompositionHud {
    hwnd: HWND,
    width: u32,
    height: u32,
    d3d: ID3D11Device,
    dcomp: IDCompositionDevice,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    swap_chain: IDXGISwapChain1,
    painter: Painter,
}

impl CompositionHud {
    /// Flush this overlay's D3D11 context and trim DXGI driver memory caches.
    pub fn trim_gpu_memory(&self) -> bool {
        crate::gpu::trim_d3d11_device(&self.d3d)
    }

    pub fn create(bounds: PixelBox, div_icon_path: Option<&Path>) -> anyhow::Result<Self> {
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let class_name = w!("Poe2LedgerHudOverlay");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(overlay_wndproc),
                hInstance: hinst.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);

            let ex_style = WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_TRANSPARENT
                | WS_EX_NOREDIRECTIONBITMAP
                | WS_EX_LAYERED;

            let w = bounds.width.max(64);
            let h = bounds.height.max(64);
            let hwnd = CreateWindowExW(
                ex_style,
                class_name,
                w!("poe2-ledger-overlay"),
                WS_POPUP,
                bounds.x,
                bounds.y,
                w,
                h,
                None,
                None,
                Some(hinst.into()),
                None,
            )?;

            let _ = SetLayeredWindowAttributes(
                hwnd,
                windows::Win32::Foundation::COLORREF(0),
                255,
                LWA_ALPHA,
            );
            // Keep the overlay visible to user screenshot & recording tools (Snipping Tool,
            // ShareX, Discord, OBS) by default. We only toggle `WDA_EXCLUDEFROMCAPTURE`
            // transiently for ~25ms during our own manual `~` / `Alt+Shift+F` capture when
            // the HUD is already on screen.
            let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);

            let mut d3d_dev = None;
            let hr = D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d_dev),
                None,
                None,
            );
            if hr.is_err() {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    windows::Win32::Foundation::HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d3d_dev),
                    None,
                    None,
                )?;
            }
            let d3d = d3d_dev.ok_or_else(|| anyhow::anyhow!("D3D11CreateDevice returned null"))?;
            let dxgi_dev: IDXGIDevice = d3d.cast()?;
            let adapter = dxgi_dev.GetAdapter()?;
            let factory: IDXGIFactory2 = adapter.GetParent()?;

            let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w as u32,
                Height: h as u32,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swap_chain = factory.CreateSwapChainForComposition(&dxgi_dev, &sc_desc, None)?;

            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi_dev)?;
            let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = dcomp.CreateVisual()?;
            visual.SetContent(&swap_chain)?;
            target.SetRoot(&visual)?;
            dcomp.Commit()?;

            Ok(Self {
                hwnd,
                width: w as u32,
                height: h as u32,
                painter: Painter::new(&dxgi_dev, div_icon_path)?,
                d3d,
                dcomp,
                _target: target,
                _visual: visual,
                swap_chain,
            })
        }
    }

    pub fn draw(&mut self, scene: &HudScene) -> anyhow::Result<()> {
        unsafe {
            let target_w = scene.screen.width.max(64) as u32;
            let target_h = scene.screen.height.max(64) as u32;
            if target_w != self.width || target_h != self.height {
                self.painter.release_surface();
                self.swap_chain.ResizeBuffers(
                    2,
                    target_w,
                    target_h,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    Default::default(),
                )?;
                self.width = target_w;
                self.height = target_h;
            }
            ensure_not_minimized(self.hwnd);
            let _ = ShowWindow(self.hwnd, SW_SHOWNA);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                scene.screen.x,
                scene.screen.y,
                target_w as i32,
                target_h as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );

            let ops = layout_scene(
                scene,
                target_w as f32,
                target_h as f32,
                self.painter.icons(),
            );
            let sizes = FontSizes::new(&scene.theme, scene_scale(scene));
            let surface = self.swap_chain.GetBuffer(0)?;
            self.painter.paint(&surface, Some(sizes), &ops)?;
            self.swap_chain.Present(0, Default::default()).ok()?;
            self.dcomp.Commit()?;
            // Re-assert topmost visibility after DComp commit so Windows 11 DWM always
            // promotes the overlay above foreground DirectX 12 borderless flip planes.
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            pump_messages();
            Ok(())
        }
    }

    /// Replace the icons used on cards.
    pub fn set_icon_catalog(&mut self, catalog: poe2_core::icons::IconCatalog) {
        self.painter.set_icon_catalog(catalog);
    }

    /// Temporarily allow/exclude the overlay from screen capture (used for Alt+Shift+F HUD snapshot).
    pub fn set_capture_visible(&self, visible: bool) {
        unsafe {
            let flag = if visible {
                WDA_NONE
            } else {
                WDA_EXCLUDEFROMCAPTURE
            };
            let _ = SetWindowDisplayAffinity(self.hwnd, flag);
        }
    }

    /// Present an all-zero transparent frame before hiding (fixes Windows auto-hide taskbar).
    pub fn clear(&mut self) {
        unsafe {
            if let Ok(surface) = self.swap_chain.GetBuffer(0)
                && self.painter.paint(&surface, None, &[]).is_ok()
            {
                let _ = self.swap_chain.Present(0, Default::default());
                let _ = self.dcomp.Commit();
            }
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for CompositionHud {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{SW_MINIMIZE, SendMessageW};

    #[test]
    fn overlay_refuses_sc_minimize_and_restores_from_iconic_state() {
        unsafe {
            let hinst = GetModuleHandleW(None).expect("module handle");
            let class_name = w!("Poe2LedgerOverlayGuardTest");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(overlay_wndproc),
                hInstance: hinst.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                class_name,
                w!("poe2-ledger-overlay-test"),
                WS_POPUP,
                -20000,
                -20000,
                64,
                64,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .expect("create test overlay hwnd");

            let _ = ShowWindow(hwnd, SW_SHOWNA);
            assert!(
                !IsIconic(hwnd).as_bool(),
                "fresh overlay should not be iconic"
            );

            // 1. WM_SYSCOMMAND SC_MINIMIZE must be ignored by overlay_wndproc
            let _ = SendMessageW(
                hwnd,
                WM_SYSCOMMAND,
                Some(WPARAM(SC_MINIMIZE as usize)),
                Some(LPARAM(0)),
            );
            assert!(
                !IsIconic(hwnd).as_bool(),
                "overlay_wndproc must ignore SC_MINIMIZE"
            );

            // 2. If forced iconic externally (e.g. Win+D / ShowWindow(SW_MINIMIZE)),
            //    ensure_not_minimized must restore it without leaving it stuck minimized.
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
            assert!(
                IsIconic(hwnd).as_bool(),
                "SW_MINIMIZE should make test hwnd iconic"
            );
            ensure_not_minimized(hwnd);
            assert!(
                !IsIconic(hwnd).as_bool(),
                "ensure_not_minimized must restore iconic overlay hwnd"
            );

            let _ = DestroyWindow(hwnd);
        }
    }
}
