//! Native click-through transparent HUD overlay built on Win32 + D3D11 + DXGI SwapChain +
//! DirectComposition + Direct2D + DirectWrite (`WDA_EXCLUDEFROMCAPTURE`, zero-flicker, zero WPF).

use poe2_core::models::{HudScene, PixelBox, PriceTier};

#[cfg(windows)]
pub mod win {
    use super::*;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
        D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_ROUNDED_RECT,
        D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
    };
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    };
    use windows::Win32::Graphics::DirectComposition::{
        DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_WEIGHT_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
        DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HTTRANSPARENT,
        HWND_TOPMOST, LWA_ALPHA, MSG, PM_REMOVE, PeekMessageW, RegisterClassExW, SW_HIDE,
        SW_SHOWNA, SWP_NOACTIVATE, SetLayeredWindowAttributes, SetWindowDisplayAffinity,
        SetWindowPos, ShowWindow, TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_NCHITTEST,
        WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows::core::{Interface, PCWSTR, w};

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

    unsafe extern "system" fn overlay_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCHITTEST {
            return LRESULT(HTTRANSPARENT as isize);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub struct CompositionHud {
        hwnd: HWND,
        width: u32,
        height: u32,
        _d3d: ID3D11Device,
        dcomp: IDCompositionDevice,
        _target: IDCompositionTarget,
        _visual: IDCompositionVisual,
        swap_chain: IDXGISwapChain1,
        _d2d_device: ID2D1Device,
        d2d_ctx: ID2D1DeviceContext,
        text_fmt: IDWriteTextFormat,
    }

    impl CompositionHud {
        pub fn create(bounds: PixelBox) -> anyhow::Result<Self> {
            unsafe {
                let hinst = GetModuleHandleW(None)?;
                let class_name = w!("Poe2PricerRustHudOverlay");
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
                    w!("poe2pricer"),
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

                let _ = SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), 255, LWA_ALPHA);
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

                // D3D11 Device (Hardware -> WARP fallback)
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

                let d2d_factory: ID2D1Factory1 =
                    D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
                let d2d_device = d2d_factory.CreateDevice(&dxgi_dev)?;
                let d2d_ctx = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;

                let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
                let text_fmt = dwrite.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    12.5,
                    w!("en-US"),
                )?;
                text_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                text_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;

                Ok(Self {
                    hwnd,
                    width: w as u32,
                    height: h as u32,
                    _d3d: d3d,
                    dcomp,
                    _target: target,
                    _visual: visual,
                    swap_chain,
                    _d2d_device: d2d_device,
                    d2d_ctx,
                    text_fmt,
                })
            }
        }

        pub fn draw(&mut self, scene: &HudScene) -> anyhow::Result<()> {
            unsafe {
                let target_w = scene.screen.width.max(64) as u32;
                let target_h = scene.screen.height.max(64) as u32;
                if target_w != self.width || target_h != self.height {
                    self.d2d_ctx.SetTarget(None);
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
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    scene.screen.x,
                    scene.screen.y,
                    target_w as i32,
                    target_h as i32,
                    SWP_NOACTIVATE,
                );
                let _ = ShowWindow(self.hwnd, SW_SHOWNA);

                let surface: IDXGISurface = self.swap_chain.GetBuffer(0)?;
                let props = D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    ..Default::default()
                };
                let bmp = self.d2d_ctx.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
                self.d2d_ctx.SetTarget(&bmp);
                self.d2d_ctx.BeginDraw();
                self.d2d_ctx.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));

                let plate_bg = self.d2d_ctx.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.06,
                        g: 0.06,
                        b: 0.09,
                        a: 0.88,
                    },
                    None,
                )?;
                let gold_border = self.d2d_ctx.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 1.0,
                        g: 0.80,
                        b: 0.20,
                        a: 0.95,
                    },
                    None,
                )?;

                let s = scene.scale as f32;
                for lbl in &scene.labels {
                    let min_w = (lbl.text.len() as f32 * 7.2 + 10.0) * s;
                    let cell_w = lbl.bounds.width as f32 * s;
                    let bw = cell_w.max(min_w);
                    let bx = lbl.bounds.x as f32 * s - (bw - cell_w) * 0.5;
                    let by = (lbl.bounds.bottom() - 20) as f32 * s;
                    let bh = 20.0 * s;
                    let rect = D2D_RECT_F {
                        left: bx,
                        top: by,
                        right: bx + bw,
                        bottom: by + bh,
                    };
                    let rr = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: 4.0,
                        radiusY: 4.0,
                    };
                    self.d2d_ctx.FillRoundedRectangle(&rr, &plate_bg);
                    if lbl.highlight {
                        self.d2d_ctx.DrawRoundedRectangle(&rr, &gold_border, 2.0, None);
                    }
                    let fg_col = tier_color(lbl.tier);
                    let fg = self.d2d_ctx.CreateSolidColorBrush(&fg_col, None)?;
                    let wide: Vec<u16> = lbl.text.encode_utf16().collect();
                    self.d2d_ctx.DrawText(
                        &wide,
                        &self.text_fmt,
                        &rect,
                        &fg,
                        Default::default(),
                        Default::default(),
                    );
                }

                // Top-center summary bar (stash total + session div/hr)
                if !scene.summary_lines.is_empty() {
                    let bar_w = 560.0 * s;
                    let bar_h = (26.0 * scene.summary_lines.len() as f32 + 8.0) * s;
                    let left = (self.width as f32 - bar_w) * 0.5;
                    let rect = D2D_RECT_F {
                        left,
                        top: 8.0 * s,
                        right: left + bar_w,
                        bottom: 8.0 * s + bar_h,
                    };
                    let rr = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    self.d2d_ctx.FillRoundedRectangle(&rr, &plate_bg);
                    self.d2d_ctx.DrawRoundedRectangle(&rr, &gold_border, 1.0, None);
                    let white = self.d2d_ctx.CreateSolidColorBrush(
                        &D2D1_COLOR_F {
                            r: 0.96,
                            g: 0.95,
                            b: 0.90,
                            a: 1.0,
                        },
                        None,
                    )?;
                    let joined = scene.summary_lines.join("\n");
                    let wide: Vec<u16> = joined.encode_utf16().collect();
                    self.d2d_ctx.DrawText(
                        &wide,
                        &self.text_fmt,
                        &rect,
                        &white,
                        Default::default(),
                        Default::default(),
                    );
                }

                let _ = self.d2d_ctx.EndDraw(None, None);
                self.d2d_ctx.SetTarget(None);
                let _ = self.swap_chain.Present(0, Default::default());
                let _ = self.dcomp.Commit();
                Ok(())
            }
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
                if let Ok(surface) = self.swap_chain.GetBuffer::<IDXGISurface>(0) {
                    let props = D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0,
                        dpiY: 96.0,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                        ..Default::default()
                    };
                    if let Ok(bmp) = self.d2d_ctx.CreateBitmapFromDxgiSurface(&surface, Some(&props))
                    {
                        self.d2d_ctx.SetTarget(&bmp);
                        self.d2d_ctx.BeginDraw();
                        self.d2d_ctx.Clear(Some(&D2D1_COLOR_F {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.0,
                        }));
                        let _ = self.d2d_ctx.EndDraw(None, None);
                        self.d2d_ctx.SetTarget(None);
                        let _ = self.swap_chain.Present(0, Default::default());
                        let _ = self.dcomp.Commit();
                    }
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

    fn tier_color(tier: PriceTier) -> D2D1_COLOR_F {
        match tier {
            // < 1.0d -> grey
            PriceTier::Low | PriceTier::Normal => D2D1_COLOR_F {
                r: 0.68,
                g: 0.68,
                b: 0.72,
                a: 1.0,
            },
            // 1.0d ..= 5.0d -> light yellow
            PriceTier::High => D2D1_COLOR_F {
                r: 1.0,
                g: 0.94,
                b: 0.50,
                a: 1.0,
            },
            // > 5.0d -> bright green
            PriceTier::Divine => D2D1_COLOR_F {
                r: 0.30,
                g: 0.95,
                b: 0.45,
                a: 1.0,
            },
        }
    }

    #[allow(dead_code)]
    fn _keep_pcwstr(_: PCWSTR) {}
}
