//! Native click-through transparent HUD overlay built on Win32 + D3D11 + DXGI SwapChain +
//! DirectComposition + Direct2D + DirectWrite (`WDA_EXCLUDEFROMCAPTURE`, zero-flicker, zero WPF).
//! Implements the #5 Dual-Corner HUD with 3-tier progressive icon + text scaling.

use poe2_core::item_filter::FilterIcon;
use poe2_core::models::{HudScene, PixelBox, PriceTier};
use std::path::Path;

#[cfg(windows)]
pub mod win {
    use super::*;
    use poe2_cv::imread_bgra;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Direct2D::Common::{
        D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
        D2D1_PIXEL_FORMAT,
    };
    use windows::Win32::Graphics::Direct2D::{
        D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
        D2D1_BUFFER_PRECISION_8BPC_UNORM, D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
        D2D1_COLOR_SPACE_SRGB, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
        D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_LINEAR,
        D2D1_PRIMITIVE_BLEND_COPY, D2D1_PRIMITIVE_BLEND_SOURCE_OVER,
        D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap1,
        ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1RadialGradientBrush,
        ID2D1SolidColorBrush,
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
        DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        DWRITE_PARAGRAPH_ALIGNMENT_FAR, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
        DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
        DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
        DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory,
        IDWriteFactory, IDWriteTextFormat,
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
        HWND_TOPMOST, IsIconic, LWA_ALPHA, MSG, PM_REMOVE, PeekMessageW, RegisterClassExW,
        SC_MINIMIZE, SW_HIDE, SW_SHOWNA, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowDisplayAffinity,
        SetWindowPos, ShowWindow, TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_NCHITTEST,
        WM_SYSCOMMAND, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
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
        _d3d: ID3D11Device,
        dcomp: IDCompositionDevice,
        _target: IDCompositionTarget,
        _visual: IDCompositionVisual,
        swap_chain: IDXGISwapChain1,
        _d2d_device: ID2D1Device,
        d2d_ctx: ID2D1DeviceContext,
        dwrite: IDWriteFactory,
        div_bitmap: Option<ID2D1Bitmap1>,
        icon_catalog: Option<poe2_core::icons::IconCatalog>,
        icon_cache: std::collections::HashMap<String, Option<ID2D1Bitmap1>>,
        outline_brush: ID2D1SolidColorBrush,
        unit_brush: ID2D1SolidColorBrush,
        plate_bg_brush: ID2D1SolidColorBrush,
        gold_border_brush: ID2D1SolidColorBrush,
        white_brush: ID2D1SolidColorBrush,
        low_brush: ID2D1SolidColorBrush,
        mid_brush: ID2D1SolidColorBrush,
        high_brush: ID2D1SolidColorBrush,
        dynamic_brush: ID2D1SolidColorBrush,
        clear_brush: ID2D1SolidColorBrush,
        radial_brush: ID2D1RadialGradientBrush,
        cached_theme_sizes: (f32, f32, f32),
        cached_format_key: (f32, f32, f32, f32),
        fmt_small: IDWriteTextFormat,
        fmt_med: IDWriteTextFormat,
        fmt_large: IDWriteTextFormat,
        fmt_unit: IDWriteTextFormat,
        fmt_summary: IDWriteTextFormat,
        fmt_card_title: IDWriteTextFormat,
        fmt_card_meta: IDWriteTextFormat,
        fmt_card_stat: IDWriteTextFormat,
        fmt_card_note: IDWriteTextFormat,
        fmt_hud_hero: IDWriteTextFormat,
        fmt_hud_action: IDWriteTextFormat,
        fmt_hud_action_sm: IDWriteTextFormat,
        fmt_hud_subline: IDWriteTextFormat,
        fmt_hud_mod: IDWriteTextFormat,
        fmt_hud_badge: IDWriteTextFormat,
        fmt_cache: std::collections::HashMap<(u32, bool), IDWriteTextFormat>,
    }

    impl CompositionHud {
        /// Flush this overlay's D3D11 context and trim DXGI driver memory caches.
        pub fn trim_gpu_memory(&self) -> bool {
            crate::gpu::trim_d3d11_device(&self._d3d)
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
                let d3d =
                    d3d_dev.ok_or_else(|| anyhow::anyhow!("D3D11CreateDevice returned null"))?;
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

                let div_bitmap = div_icon_path.and_then(|p| load_trimmed_d2d_bitmap(&d2d_ctx, p).ok());
                let icon_catalog = div_icon_path.and_then(|p| {
                    // div_icon_path is typically `<data_dir>/catalog/images/<hash>.webp`
                    let mut cur = p.parent();
                    for _ in 0..4 {
                        let Some(dir) = cur else { break };
                        if let Some(cat) = poe2_core::icons::IconCatalog::load_from_data_dir(dir) {
                            return Some(cat);
                        }
                        cur = dir.parent();
                    }
                    None
                });

                // Pre-create static, theme, and radial vignette brushes once (zero COM churn per draw)
                let outline_brush = d2d_ctx.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.96,
                    },
                    None,
                )?;
                let unit_brush = d2d_ctx.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.76,
                        g: 0.79,
                        b: 0.85,
                        a: 0.85,
                    },
                    None,
                )?;
                let plate_bg_brush = d2d_ctx.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.04,
                        g: 0.05,
                        b: 0.07,
                        a: 0.88,
                    },
                    None,
                )?;
                let gold_border_brush = d2d_ctx.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.95,
                        g: 0.79,
                        b: 0.41,
                        a: 0.55,
                    },
                    None,
                )?;
                let white_brush = d2d_ctx.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.96,
                        g: 0.94,
                        b: 0.89,
                        a: 1.0,
                    },
                    None,
                )?;
                let low_brush = d2d_ctx.CreateSolidColorBrush(
                    &parse_hex_color("#adb0ba", 0.88),
                    None,
                )?;
                let mid_brush = d2d_ctx.CreateSolidColorBrush(
                    &parse_hex_color("#fff078", 1.0),
                    None,
                )?;
                let high_brush = d2d_ctx.CreateSolidColorBrush(
                    &parse_hex_color("#4df273", 1.0),
                    None,
                )?;
                let dynamic_brush = d2d_ctx.CreateSolidColorBrush(
                    &parse_hex_color("#ffffff", 1.0),
                    None,
                )?;
                let grad_stops = [
                    D2D1_GRADIENT_STOP {
                        position: 0.0,
                        color: D2D1_COLOR_F {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.76,
                        },
                    },
                    D2D1_GRADIENT_STOP {
                        position: 0.65,
                        color: D2D1_COLOR_F {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.34,
                        },
                    },
                    D2D1_GRADIENT_STOP {
                        position: 1.0,
                        color: D2D1_COLOR_F {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.0,
                        },
                    },
                ];
                let stop_col = d2d_ctx.CreateGradientStopCollection(
                    &grad_stops,
                    D2D1_COLOR_SPACE_SRGB,
                    D2D1_COLOR_SPACE_SRGB,
                    D2D1_BUFFER_PRECISION_8BPC_UNORM,
                    D2D1_EXTEND_MODE_CLAMP,
                    D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
                )?;
                let init_rprops = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                    radiusX: 42.0,
                    radiusY: 32.0,
                    ..Default::default()
                };
                let radial_brush =
                    d2d_ctx.CreateRadialGradientBrush(&init_rprops, None, &stop_col)?;
                let clear_brush = d2d_ctx.CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.0,
                    },
                    None,
                )?;

                let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
                let mk_fmt = |size: f32,
                              weight,
                              halign,
                              valign|
                 -> anyhow::Result<IDWriteTextFormat> {
                    let f = dwrite.CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("en-US"),
                    )?;
                    f.SetTextAlignment(halign)?;
                    f.SetParagraphAlignment(valign)?;
                    Ok(f)
                };

                // 3-tier progressive scale: small (<1d), medium (1-5d), large (>5d)
                let fmt_small = mk_fmt(
                    10.0,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_FAR,
                )?;
                let fmt_med = mk_fmt(
                    12.0,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_FAR,
                )?;
                let fmt_large = mk_fmt(
                    13.5,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_FAR,
                )?;
                let fmt_unit = mk_fmt(
                    9.5,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                    DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                )?;
                let fmt_summary = mk_fmt(
                    12.0,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                )?;
                let apply_trim = |f: &IDWriteTextFormat| {
                    if let Ok(sign) = dwrite.CreateEllipsisTrimmingSign(f) {
                        let trim = DWRITE_TRIMMING {
                            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                            delimiter: 0,
                            delimiterCount: 0,
                        };
                        let _ = f.SetTrimming(&trim, Some(&sign));
                    }
                };
                let mk_serif = |size: f32,
                                weight,
                                halign,
                                valign|
                 -> anyhow::Result<IDWriteTextFormat> {
                    let f = dwrite.CreateTextFormat(
                        w!("Georgia"),
                        None,
                        weight,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size,
                        w!("en-US"),
                    )?;
                    f.SetTextAlignment(halign)?;
                    f.SetParagraphAlignment(valign)?;
                    let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    apply_trim(&f);
                    Ok(f)
                };
                let fmt_card_title = mk_serif(
                    13.5,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                )?;
                let fmt_card_meta = mk_serif(
                    11.0,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                )?;
                let fmt_card_stat = mk_serif(
                    13.0,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                )?;
                let fmt_card_note = mk_fmt(
                    11.5,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                )?;
                let _ = fmt_card_note.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                apply_trim(&fmt_card_note);
                let fmt_hud_hero = mk_fmt(
                    23.0,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_TEXT_ALIGNMENT_TRAILING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                )?;
                let _ = fmt_hud_hero.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                apply_trim(&fmt_hud_hero);
                let fmt_hud_action = mk_serif(
                    15.0,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                )?;
                let fmt_hud_action_sm = mk_serif(
                    12.5,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                )?;
                let _ = fmt_hud_action_sm.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                let fmt_hud_subline = mk_fmt(
                    10.5,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                )?;
                let _ = fmt_hud_subline.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                apply_trim(&fmt_hud_subline);
                let fmt_hud_mod = mk_fmt(
                    12.5,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                )?;
                let _ = fmt_hud_mod.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                apply_trim(&fmt_hud_mod);
                let fmt_hud_badge = mk_fmt(
                    11.0,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_TEXT_ALIGNMENT_CENTER,
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                )?;
                let _ = fmt_hud_badge.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                apply_trim(&fmt_hud_badge);

                let mut hud = Self {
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
                    dwrite,
                    div_bitmap,
                    icon_catalog,
                    icon_cache: std::collections::HashMap::new(),
                    outline_brush,
                    unit_brush,
                    plate_bg_brush,
                    gold_border_brush,
                    white_brush,
                    low_brush,
                    mid_brush,
                    high_brush,
                    dynamic_brush,
                    clear_brush,
                    radial_brush,
                    cached_theme_sizes: (10.0, 12.0, 13.5),
                    cached_format_key: (10.0, 12.0, 13.5, 1.0),
                    fmt_small,
                    fmt_med,
                    fmt_large,
                    fmt_unit,
                    fmt_summary,
                    fmt_card_title,
                    fmt_card_meta,
                    fmt_card_stat,
                    fmt_card_note,
                    fmt_hud_hero,
                    fmt_hud_action,
                    fmt_hud_action_sm,
                    fmt_hud_subline,
                    fmt_hud_mod,
                    fmt_hud_badge,
                    fmt_cache: std::collections::HashMap::new(),
                };
                hud.prewarm_common_icons();
                Ok(hud)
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

                let s = (scene.scale as f32).clamp(0.25, 4.0);
                let crop_left = scene.crop_left as f32;

                // Rebuild all 5 DirectWrite text formats scaled by `scene.scale` whenever
                // theme font sizes or resolution scale change.
                let want_theme = (
                    scene.theme.low_size.clamp(8.0, 20.0),
                    scene.theme.mid_size.clamp(8.0, 22.0),
                    scene.theme.high_size.clamp(8.0, 24.0),
                );
                let want_key = (want_theme.0 * s, want_theme.1 * s, want_theme.2 * s, s);
                let key_changed = (want_key.0 - self.cached_format_key.0).abs() > 1e-3
                    || (want_key.1 - self.cached_format_key.1).abs() > 1e-3
                    || (want_key.2 - self.cached_format_key.2).abs() > 1e-3
                    || (want_key.3 - self.cached_format_key.3).abs() > 1e-3;
                if key_changed {
                    let mk = |sz: f32,
                              weight,
                              halign,
                              valign|
                     -> anyhow::Result<IDWriteTextFormat> {
                        let f = self.dwrite.CreateTextFormat(
                            w!("Segoe UI"),
                            None,
                            weight,
                            DWRITE_FONT_STYLE_NORMAL,
                            DWRITE_FONT_STRETCH_NORMAL,
                            sz.max(4.0),
                            w!("en-US"),
                        )?;
                        f.SetTextAlignment(halign)?;
                        f.SetParagraphAlignment(valign)?;
                        Ok(f)
                    };
                    if let (Ok(fs), Ok(fm), Ok(fl), Ok(fu), Ok(fsum)) = (
                        mk(
                            want_key.0,
                            DWRITE_FONT_WEIGHT_SEMI_BOLD,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            DWRITE_PARAGRAPH_ALIGNMENT_FAR,
                        ),
                        mk(
                            want_key.1,
                            DWRITE_FONT_WEIGHT_BOLD,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            DWRITE_PARAGRAPH_ALIGNMENT_FAR,
                        ),
                        mk(
                            want_key.2,
                            DWRITE_FONT_WEIGHT_BOLD,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            DWRITE_PARAGRAPH_ALIGNMENT_FAR,
                        ),
                        mk(
                            9.5 * s,
                            DWRITE_FONT_WEIGHT_SEMI_BOLD,
                            DWRITE_TEXT_ALIGNMENT_TRAILING,
                            DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                        ),
                        mk(
                            12.0 * s,
                            DWRITE_FONT_WEIGHT_BOLD,
                            DWRITE_TEXT_ALIGNMENT_LEADING,
                            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                        ),
                    ) {
                        self.fmt_small = fs;
                        self.fmt_med = fm;
                        self.fmt_large = fl;
                        self.fmt_unit = fu;
                        self.fmt_summary = fsum;
                        let apply_trim_s = |f: &IDWriteTextFormat| {
                            if let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(f) {
                                let trim = DWRITE_TRIMMING {
                                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                                    delimiter: 0,
                                    delimiterCount: 0,
                                };
                                let _ = f.SetTrimming(&trim, Some(&sign));
                            }
                        };
                        let mk_serif_s = |sz: f32,
                                          weight,
                                          halign,
                                          valign|
                         -> anyhow::Result<IDWriteTextFormat> {
                            let f = self.dwrite.CreateTextFormat(
                                w!("Georgia"),
                                None,
                                weight,
                                DWRITE_FONT_STYLE_NORMAL,
                                DWRITE_FONT_STRETCH_NORMAL,
                                (sz * s).max(7.0),
                                w!("en-US"),
                            )?;
                            f.SetTextAlignment(halign)?;
                            f.SetParagraphAlignment(valign)?;
                            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                            apply_trim_s(&f);
                            Ok(f)
                        };
                        if let (Ok(fct), Ok(fcm), Ok(fcs), Ok(fcn)) = (
                            mk_serif_s(
                                13.5,
                                DWRITE_FONT_WEIGHT_BOLD,
                                DWRITE_TEXT_ALIGNMENT_LEADING,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            ),
                            mk_serif_s(
                                11.0,
                                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                                DWRITE_TEXT_ALIGNMENT_TRAILING,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            ),
                            mk_serif_s(
                                13.0,
                                DWRITE_FONT_WEIGHT_BOLD,
                                DWRITE_TEXT_ALIGNMENT_CENTER,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            ),
                            mk(
                                (11.5 * s).max(7.0),
                                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                                DWRITE_TEXT_ALIGNMENT_LEADING,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            ),
                        ) {
                            let _ = fcn.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                            apply_trim_s(&fcn);
                            self.fmt_card_title = fct;
                            self.fmt_card_meta = fcm;
                            self.fmt_card_stat = fcs;
                            self.fmt_card_note = fcn;
                        }
                        if let (Ok(fhh), Ok(fha), Ok(fhasm), Ok(fhsub), Ok(fhm), Ok(fhb)) = (
                            mk(
                                (23.0 * s).max(12.0),
                                DWRITE_FONT_WEIGHT_BOLD,
                                DWRITE_TEXT_ALIGNMENT_TRAILING,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            ),
                            mk_serif_s(
                                15.0,
                                DWRITE_FONT_WEIGHT_BOLD,
                                DWRITE_TEXT_ALIGNMENT_CENTER,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            ),
                            mk_serif_s(
                                12.5,
                                DWRITE_FONT_WEIGHT_BOLD,
                                DWRITE_TEXT_ALIGNMENT_CENTER,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            ),
                            mk(
                                (10.5 * s).max(8.0),
                                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                                DWRITE_TEXT_ALIGNMENT_CENTER,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            ),
                            mk(
                                (12.5 * s).max(9.0),
                                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                                DWRITE_TEXT_ALIGNMENT_LEADING,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            ),
                            mk(
                                (11.0 * s).max(8.0),
                                DWRITE_FONT_WEIGHT_BOLD,
                                DWRITE_TEXT_ALIGNMENT_CENTER,
                                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                            ),
                        ) {
                            let _ = fhh.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                            apply_trim_s(&fhh);
                            let _ = fhasm.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                            let _ = fhsub.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                            apply_trim_s(&fhsub);
                            let _ = fhm.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                            apply_trim_s(&fhm);
                            let _ = fhb.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                            apply_trim_s(&fhb);
                            self.fmt_hud_hero = fhh;
                            self.fmt_hud_action = fha;
                            self.fmt_hud_action_sm = fhasm;
                            self.fmt_hud_subline = fhsub;
                            self.fmt_hud_mod = fhm;
                            self.fmt_hud_badge = fhb;
                        }
                        self.cached_theme_sizes = want_theme;
                        self.cached_format_key = want_key;
                    }
                }

                // Update reusable theme brush colors in place
                let low_color = parse_hex_color(&scene.theme.low_color, 0.88);
                let mid_color = parse_hex_color(&scene.theme.mid_color, 1.0);
                let high_color = parse_hex_color(&scene.theme.high_color, 1.0);
                self.low_brush.SetColor(&low_color);
                self.mid_brush.SetColor(&mid_color);
                self.high_brush.SetColor(&high_color);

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

                for lbl in &scene.labels {
                    let x0 = lbl.bounds.x as f32 * s + crop_left;
                    let y0 = lbl.bounds.y as f32 * s;
                    let w = lbl.bounds.width as f32 * s;
                    let h = lbl.bounds.height as f32 * s;

                    // Highlighted cell frame (e.g. Merchant Reprice CUT/RAISE & Craft Stash tiles)
                    if lbl.highlight {
                        let cell_rect = D2D_RECT_F {
                            left: x0 + 1.5 * s,
                            top: y0 + 1.5 * s,
                            right: x0 + w - 1.5 * s,
                            bottom: y0 + h - 1.5 * s,
                        };
                        let cell_rr = D2D1_ROUNDED_RECT {
                            rect: cell_rect,
                            radiusX: 3.0 * s,
                            radiusY: 3.0 * s,
                        };
                        let hex = lbl.color.as_deref().unwrap_or("#FF6B63");
                        let wash = parse_hex_color(hex, 0.11);
                        self.dynamic_brush.SetColor(&wash);
                        self.d2d_ctx
                            .FillRoundedRectangle(&cell_rr, &self.dynamic_brush);
                        let stroke = parse_hex_color(hex, 0.92);
                        self.dynamic_brush.SetColor(&stroke);
                        self.d2d_ctx.DrawRoundedRectangle(
                            &cell_rr,
                            &self.dynamic_brush,
                            1.75 * s,
                            None,
                        );
                    }

                    // Soft feathered bottom-left dark vignette (clipped to cell)
                    let vig_rect = D2D_RECT_F {
                        left: x0 + 2.0 * s,
                        top: y0 + h - 32.0 * s,
                        right: x0 + w - 2.0 * s,
                        bottom: y0 + h - 1.0 * s,
                    };
                    let mut center = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES::default().center;
                    center.X = x0 + 18.0 * s;
                    center.Y = y0 + h - 9.0 * s;
                    self.radial_brush.SetCenter(center);
                    self.radial_brush.SetRadiusX(42.0 * s);
                    self.radial_brush.SetRadiusY(32.0 * s);
                    self.d2d_ctx
                        .PushAxisAlignedClip(&vig_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    self.d2d_ctx.FillRectangle(&vig_rect, &self.radial_brush);
                    self.d2d_ctx.PopAxisAlignedClip();

                    // Dynamic N-tier scaling & color driven by user's custom HudTheme
                    // (falls back to 3-tier legacy mapping if label has no resolved style).
                    let (icon_sz, text_fmt, fg_brush, icon_alpha) = if let (
                        Some(hex),
                        Some(base_sz_raw),
                    ) =
                        (&lbl.color, lbl.font_size)
                    {
                        let base_sz = base_sz_raw.clamp(8.0, 24.0);
                        let scaled_sz = (base_sz * s).max(4.0);
                        let cache_key = ((scaled_sz * 10.0).round() as u32, lbl.dim);
                        if self.fmt_cache.len() >= 64 && !self.fmt_cache.contains_key(&cache_key) {
                            self.fmt_cache.clear();
                        }
                        let fmt = if let Some(existing) = self.fmt_cache.get(&cache_key) {
                            existing.clone()
                        } else {
                            let weight = if lbl.dim {
                                DWRITE_FONT_WEIGHT_SEMI_BOLD
                            } else {
                                DWRITE_FONT_WEIGHT_BOLD
                            };
                            let created = self
                                .dwrite
                                .CreateTextFormat(
                                    w!("Segoe UI"),
                                    None,
                                    weight,
                                    DWRITE_FONT_STYLE_NORMAL,
                                    DWRITE_FONT_STRETCH_NORMAL,
                                    scaled_sz,
                                    w!("en-US"),
                                )
                                .and_then(|f| {
                                    f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
                                    f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_FAR)?;
                                    Ok(f)
                                });
                            match created {
                                Ok(f) => {
                                    self.fmt_cache.insert(cache_key, f.clone());
                                    f
                                }
                                Err(_) => self.fmt_med.clone(),
                            }
                        };
                        let text_alpha = if lbl.dim { 0.88 } else { 1.0 };
                        let col = parse_hex_color(hex, text_alpha);
                        self.dynamic_brush.SetColor(&col);
                        let icon_pad = if !lbl.dim && base_sz >= 13.0 { 1.0 } else { 0.5 };
                        (
                            (base_sz + icon_pad) * s,
                            fmt,
                            &self.dynamic_brush,
                            if lbl.dim { 0.84 } else { 1.0 },
                        )
                    } else {
                        match lbl.tier {
                            PriceTier::Low | PriceTier::Normal => (
                                (self.cached_theme_sizes.0 + 0.5) * s,
                                self.fmt_small.clone(),
                                &self.low_brush,
                                0.84f32,
                            ),
                            PriceTier::High => (
                                (self.cached_theme_sizes.1 + 0.5) * s,
                                self.fmt_med.clone(),
                                &self.mid_brush,
                                1.0f32,
                            ),
                            PriceTier::Divine => (
                                (self.cached_theme_sizes.2 + 1.0) * s,
                                self.fmt_large.clone(),
                                &self.high_brush,
                                1.0f32,
                            ),
                        }
                    };

                    let pad = 4.0 * s;
                    let bottom_y = y0 + h - 2.5 * s;
                    let mut text_left = x0 + pad;

                    if lbl.show_div_icon
                        && let Some(ref div_bmp) = self.div_bitmap
                    {
                        let icon_rect = D2D_RECT_F {
                            left: x0 + pad,
                            top: bottom_y - icon_sz,
                            right: x0 + pad + icon_sz,
                            bottom: bottom_y,
                        };
                        self.d2d_ctx.DrawBitmap(
                            div_bmp,
                            Some(&icon_rect),
                            icon_alpha,
                            D2D1_INTERPOLATION_MODE_LINEAR,
                            None,
                            None,
                        );
                        text_left = x0 + pad + icon_sz + 1.5 * s;
                    }

                    let text_rect = D2D_RECT_F {
                        left: text_left,
                        top: bottom_y - 20.0 * s,
                        right: x0 + w + 24.0 * s,
                        bottom: bottom_y + 1.0 * s,
                    };
                    draw_outlined_text(
                        &self.d2d_ctx,
                        &lbl.text,
                        &text_fmt,
                        &text_rect,
                        fg_brush,
                        &self.outline_brush,
                    );

                    // Top-right unit hint when count > 1 and unit >= 0.25d (free corner!)
                    if let Some(ref unit_txt) = lbl.unit_hint {
                        let unit_rect = D2D_RECT_F {
                            left: x0 + 2.0 * s,
                            top: y0 + 2.5 * s,
                            right: x0 + w - pad,
                            bottom: y0 + 18.0 * s,
                        };
                        draw_outlined_text(
                            &self.d2d_ctx,
                            unit_txt,
                            &self.fmt_unit,
                            &unit_rect,
                            &self.unit_brush,
                            &self.outline_brush,
                        );
                    }
                }

                // Clean summary pill tucked into Stash top-right header (never covers top-center buffs!)
                if !scene.summary_lines.is_empty() {
                    let rect = if let Some(anc) = scene.summary_anchor {
                        let extra_h = ((scene.summary_lines.len().saturating_sub(1)) as f32) * 20.0;
                        D2D_RECT_F {
                            left: anc.x as f32 * s + crop_left,
                            top: anc.y as f32 * s,
                            right: (anc.x + anc.width) as f32 * s + crop_left,
                            bottom: (anc.y + anc.height) as f32 * s + extra_h * s,
                        }
                    } else {
                        let bar_w = 340.0 * s;
                        let bar_h = (26.0 * scene.summary_lines.len() as f32 + 4.0) * s;
                        D2D_RECT_F {
                            left: self.width as f32 - bar_w - 16.0 * s,
                            top: 10.0 * s,
                            right: self.width as f32 - 16.0 * s,
                            bottom: 10.0 * s + bar_h,
                        }
                    };

                    let rr = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: 5.0 * s,
                        radiusY: 5.0 * s,
                    };
                    self.d2d_ctx.FillRoundedRectangle(&rr, &self.plate_bg_brush);
                    self.d2d_ctx
                        .DrawRoundedRectangle(&rr, &self.gold_border_brush, 1.0 * s, None);

                    let mut text_x = rect.left + 10.0 * s;
                    if let Some(ref div_bmp) = self.div_bitmap {
                        let sz = 16.0 * s;
                        let cy = (rect.top + rect.bottom) * 0.5;
                        let ir = D2D_RECT_F {
                            left: rect.left + 8.0 * s,
                            top: cy - sz * 0.5,
                            right: rect.left + 8.0 * s + sz,
                            bottom: cy + sz * 0.5,
                        };
                        self.d2d_ctx.DrawBitmap(
                            div_bmp,
                            Some(&ir),
                            1.0,
                            D2D1_INTERPOLATION_MODE_LINEAR,
                            None,
                            None,
                        );
                        text_x = rect.left + 28.0 * s;
                    }

                    let joined = scene.summary_lines.join("\n");
                    let wide: Vec<u16> = joined.encode_utf16().collect();
                    let trect = D2D_RECT_F {
                        left: text_x,
                        top: rect.top,
                        right: rect.right - 8.0 * s,
                        bottom: rect.bottom,
                    };
                    self.d2d_ctx.DrawText(
                        &wide,
                        &self.fmt_summary,
                        &trect,
                        &self.white_brush,
                        Default::default(),
                        Default::default(),
                    );
                }

                // Punch pixel-exact transparent cutouts over hovered PoE2 tooltip boxes so
                // labels appear cleanly tucked underneath the game's tooltip frame.
                if !scene.cutouts.is_empty() {
                    self.d2d_ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
                    let pad = 2.0 * s;
                    for c in &scene.cutouts {
                        let r = D2D_RECT_F {
                            left: (c.x as f32 * s + crop_left - pad).max(0.0),
                            top: (c.y as f32 * s - pad).max(0.0),
                            right: (c.x + c.width) as f32 * s + crop_left + pad,
                            bottom: (c.y + c.height) as f32 * s + pad,
                        };
                        self.d2d_ctx.FillRectangle(&r, &self.clear_brush);
                    }
                    self.d2d_ctx
                        .SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                }

                // Native PoE2-styled Direct2D Upgrade Card / Option 2 Icon-First Craft HUD Card
                if let Some(ref card) = scene.upgrade_card {
                    if let Some(ref craft_hud) = card.craft_hud {
                        self.draw_craft_hud_card(
                            craft_hud,
                            card.anchor_x,
                            card.anchor_y,
                            scene.screen,
                            s,
                        );
                    } else {
                    let (verdict_label, accent_hex, header_tint_hex) = match card.verdict {
                        poe2_core::models::UpgradeVerdict::Upgrade => {
                            ("UPGRADE", "#84d99a", "#101c14")
                        }
                        poe2_core::models::UpgradeVerdict::Sidegrade => {
                            ("SIDEGRADE", "#e8cf94", "#1b160e")
                        }
                        poe2_core::models::UpgradeVerdict::Downgrade => {
                            ("DOWNGRADE", "#d97c73", "#1d100f")
                        }
                        poe2_core::models::UpgradeVerdict::Equipped => {
                            ("EQUIPPED", "#8fd0e6", "#0e171c")
                        }
                        poe2_core::models::UpgradeVerdict::PriceCheck => {
                            ("PRICE GUIDE", "#f2d488", "#221b0d")
                        }
                    };

                    let price_headline_color = |headline: &str| -> &'static str {
                        if headline.starts_with("LIST:") {
                            "#84d99a"
                        } else if headline.starts_with("FLIP:") || headline.starts_with("5-MOD") {
                            "#f2d488"
                        } else if headline.starts_with("BUY") || headline.starts_with("EST:") {
                            "#8fd0e6"
                        } else {
                            "#d9c39a"
                        }
                    };

                    // Build individually colored stat cells (skipping 0 Life / 0 ES / 0 Spirit)
                    let mut stat_cells: Vec<(String, &'static str)> = Vec::new();
                    let mut note_lines: Vec<(String, &'static str)> = Vec::new();
                    if card.verdict == poe2_core::models::UpgradeVerdict::PriceCheck {
                        let headline = card
                            .price_headline
                            .clone()
                            .unwrap_or_else(|| "NO PRICE RULE MATCH".to_string());
                        let hcol = price_headline_color(&headline);
                        stat_cells.push((headline, hcol));
                        if let Some(ref pd) = card.price_detail
                            && !pd.is_empty()
                        {
                            note_lines.push((pd.clone(), "#d6ccb8"));
                        }
                    } else if card.verdict == poe2_core::models::UpgradeVerdict::Equipped {
                        stat_cells.push(("EQUIPPED IN BUILD".to_string(), "#8fd0e6"));
                        if let Some(ref ph) = card.price_headline {
                            note_lines.push((ph.clone(), price_headline_color(ph)));
                        }
                    } else {
                        let sign_col = |v: f64, eps: f64| -> &'static str {
                            if v >= eps {
                                "#84d99a"
                            } else if v <= -eps {
                                "#d97c73"
                            } else {
                                "#a89f8f"
                            }
                        };
                        stat_cells.push((
                            format!("DPS {:+.1}%", card.dps_pct),
                            sign_col(card.dps_pct, 0.2),
                        ));
                        stat_cells.push((
                            format!("EHP {:+.1}%", card.ehp_pct),
                            sign_col(card.ehp_pct, 0.2),
                        ));
                        if card.life_delta.abs() >= 1.0 {
                            stat_cells.push((
                                format!("Life {:+.0}", card.life_delta),
                                sign_col(card.life_delta, 1.0),
                            ));
                        }
                        if card.es_delta.abs() >= 1.0 {
                            stat_cells.push((
                                format!("ES {:+.0}", card.es_delta),
                                sign_col(card.es_delta, 1.0),
                            ));
                        }
                        if card.spirit_delta.abs() >= 1.0 {
                            stat_cells.push((
                                format!("Sp {:+.0}", card.spirit_delta),
                                if card.spirit_delta > 0.0 { "#7ac7ff" } else { "#d97c73" },
                            ));
                        }
                        if let Some(ref ph) = card.price_headline {
                            note_lines.push((ph.clone(), price_headline_color(ph)));
                        }
                        if let Some(ref pd) = card.price_detail
                            && !pd.is_empty()
                        {
                            note_lines.push((pd.clone(), "#c9bea9"));
                        }
                    }
                    for rf in card.red_flags.iter().take(2) {
                        note_lines.push((rf.clone(), "#cfa760"));
                    }

                    let flags_n = note_lines.len().min(4);
                    let min_cells_w: f32 = match stat_cells.len() {
                        0..=2 => 368.0,
                        3 => 420.0,
                        4 => 476.0,
                        _ => 536.0,
                    };
                    let min_price_w: f32 = if card.price_headline.is_some() { 476.0 } else { 368.0 };
                    let card_w = min_cells_w.max(min_price_w) * s;
                    let header_h = 30.0 * s;
                    let sub_h = 24.0 * s;
                    let stat_h = 30.0 * s;
                    let note_block_h = if flags_n > 0 {
                        (10.0 + (flags_n as f32) * 19.0) * s
                    } else {
                        0.0
                    };
                    let card_h = header_h + sub_h + stat_h + note_block_h + 10.0 * s;

                    let local_x = (card.anchor_x - scene.screen.x) as f32;
                    let local_y = (card.anchor_y - scene.screen.y) as f32;
                    let mut left = local_x + 28.0 * s;
                    if left + card_w + 14.0 * s > self.width as f32 {
                        left = (local_x - card_w - 28.0 * s).max(14.0 * s);
                    }
                    let top = (local_y - card_h * 0.5)
                        .clamp(14.0 * s, (self.height as f32 - card_h - 14.0 * s).max(14.0 * s));

                    let rect = D2D_RECT_F {
                        left,
                        top,
                        right: left + card_w,
                        bottom: top + card_h,
                    };
                    let inner_rect = D2D_RECT_F {
                        left: rect.left + 3.0 * s,
                        top: rect.top + 3.0 * s,
                        right: rect.right - 3.0 * s,
                        bottom: rect.bottom - 3.0 * s,
                    };

                    // Pure PoE2 obsidian-black backdrop + warm header plate
                    self.dynamic_brush.SetColor(&parse_hex_color("#080706", 0.94));
                    self.d2d_ctx.FillRectangle(&rect, &self.dynamic_brush);

                    let hdr_plate = D2D_RECT_F {
                        left: rect.left + 1.0 * s,
                        top: rect.top + 1.0 * s,
                        right: rect.right - 1.0 * s,
                        bottom: rect.top + header_h,
                    };
                    self.dynamic_brush
                        .SetColor(&parse_hex_color(header_tint_hex, 0.96));
                    self.d2d_ctx.FillRectangle(&hdr_plate, &self.dynamic_brush);

                    // Double antique-gold PoE2 tooltip frame + 4 corner gold pips
                    self.dynamic_brush.SetColor(&parse_hex_color("#7a643e", 0.92));
                    self.d2d_ctx
                        .DrawRectangle(&rect, &self.dynamic_brush, 1.25 * s, None);
                    self.dynamic_brush.SetColor(&parse_hex_color("#3a2f1d", 0.85));
                    self.d2d_ctx
                        .DrawRectangle(&inner_rect, &self.dynamic_brush, 0.9 * s, None);

                    let pip = 3.0 * s;
                    self.dynamic_brush.SetColor(&parse_hex_color("#c8aa6e", 0.92));
                    for (px_c, py_c) in [
                        (rect.left, rect.top),
                        (rect.right - pip, rect.top),
                        (rect.left, rect.bottom - pip),
                        (rect.right - pip, rect.bottom - pip),
                    ] {
                        let pr = D2D_RECT_F {
                            left: px_c,
                            top: py_c,
                            right: px_c + pip,
                            bottom: py_c + pip,
                        };
                        self.d2d_ctx.FillRectangle(&pr, &self.dynamic_brush);
                    }

                    // Header bottom gold hairline rule
                    let hdr_rule = D2D_RECT_F {
                        left: rect.left + 4.0 * s,
                        top: rect.top + header_h,
                        right: rect.right - 4.0 * s,
                        bottom: rect.top + header_h + 1.0 * s,
                    };
                    self.dynamic_brush.SetColor(&parse_hex_color("#635030", 0.90));
                    self.d2d_ctx.FillRectangle(&hdr_rule, &self.dynamic_brush);

                    // Header text: ALL-CAPS Georgia serif verdict + slot
                    let hdr = format!(
                        "{verdict_label}  ·  {}",
                        card.slot.to_ascii_uppercase()
                    );
                    let hdr_w: Vec<u16> = hdr.encode_utf16().collect();
                    let hdr_r = D2D_RECT_F {
                        left: rect.left + 14.0 * s,
                        top: rect.top + 2.0 * s,
                        right: rect.right - 14.0 * s,
                        bottom: rect.top + header_h,
                    };
                    self.dynamic_brush.SetColor(&parse_hex_color(accent_hex, 1.0));
                    self.d2d_ctx.DrawText(
                        &hdr_w,
                        &self.fmt_card_title,
                        &hdr_r,
                        &self.dynamic_brush,
                        Default::default(),
                        Default::default(),
                    );

                    // Item & Build subtitle row
                    let sub_y = rect.top + header_h + 3.0 * s;
                    let sub = format!("{}  —  {}", card.item_title, card.build_name);
                    let sub_w: Vec<u16> = sub.encode_utf16().collect();
                    let sub_r = D2D_RECT_F {
                        left: rect.left + 14.0 * s,
                        top: sub_y,
                        right: rect.right - 14.0 * s,
                        bottom: sub_y + sub_h - 3.0 * s,
                    };
                    self.dynamic_brush.SetColor(&parse_hex_color("#a39987", 0.96));
                    self.d2d_ctx.DrawText(
                        &sub_w,
                        &self.fmt_card_note,
                        &sub_r,
                        &self.dynamic_brush,
                        Default::default(),
                        Default::default(),
                    );

                    // Subtle PoE2 inset separator before stats
                    let div1_y = rect.top + header_h + sub_h;
                    let div1 = D2D_RECT_F {
                        left: rect.left + 14.0 * s,
                        top: div1_y,
                        right: rect.right - 14.0 * s,
                        bottom: div1_y + 1.0 * s,
                    };
                    self.dynamic_brush.SetColor(&parse_hex_color("#3d3221", 0.90));
                    self.d2d_ctx.FillRectangle(&div1, &self.dynamic_brush);

                    // Individually colored stat cells across full inner width
                    let stat_y = div1_y + 2.0 * s;
                    let cell_n = stat_cells.len().max(1) as f32;
                    let inner_w = card_w - 24.0 * s;
                    let cell_w = inner_w / cell_n;
                    for (idx, (stxt, scol)) in stat_cells.iter().enumerate() {
                        let cw_txt: Vec<u16> = stxt.encode_utf16().collect();
                        let cr = D2D_RECT_F {
                            left: rect.left + 12.0 * s + (idx as f32) * cell_w,
                            top: stat_y,
                            right: rect.left + 12.0 * s + ((idx + 1) as f32) * cell_w,
                            bottom: stat_y + stat_h - 2.0 * s,
                        };
                        self.dynamic_brush.SetColor(&parse_hex_color(scol, 1.0));
                        self.d2d_ctx.DrawText(
                            &cw_txt,
                            &self.fmt_card_stat,
                            &cr,
                            &self.dynamic_brush,
                            Default::default(),
                            Default::default(),
                        );
                    }

                    // Optional Tradeoff section separated by a thin inset rule
                    if flags_n > 0 {
                        let div2_y = div1_y + stat_h + 1.0 * s;
                        let div2 = D2D_RECT_F {
                            left: rect.left + 14.0 * s,
                            top: div2_y,
                            right: rect.right - 14.0 * s,
                            bottom: div2_y + 1.0 * s,
                        };
                        self.dynamic_brush.SetColor(&parse_hex_color("#3d3221", 0.90));
                        self.d2d_ctx.FillRectangle(&div2, &self.dynamic_brush);

                        let mut cur_y = div2_y + 5.0 * s;
                        for (ntxt, ncol) in note_lines.iter().take(4) {
                            let fw: Vec<u16> = ntxt.encode_utf16().collect();
                            let fr = D2D_RECT_F {
                                left: rect.left + 14.0 * s,
                                top: cur_y,
                                right: rect.right - 14.0 * s,
                                bottom: cur_y + 18.0 * s,
                            };
                            self.dynamic_brush.SetColor(&parse_hex_color(ncol, 1.0));
                            self.d2d_ctx.DrawText(
                                &fw,
                                &self.fmt_card_note,
                                &fr,
                                &self.dynamic_brush,
                                Default::default(),
                                Default::default(),
                            );
                            cur_y += 19.0 * s;
                        }
                    }
                    }
                }

                // Passive Well of Souls Unveil Advisor Overlay Card
                if let Some(ref unveil) = scene.unveil_card {
                    self.draw_unveil_card(unveil, s);
                }

                // Draw customizable Item Filter Overlay badges & slot pins cleanly above cutouts
                for badge in &scene.filter_badges {
                    let x0 = (badge.bounds.x as f32 * s + crop_left).max(4.0);
                    let y0 = (badge.bounds.y as f32 * s).max(4.0);
                    let w = (badge.bounds.width as f32 * s).max(36.0);
                    let h = (badge.bounds.height as f32 * s).max(20.0);
                    let rect = D2D_RECT_F {
                        left: x0,
                        top: y0,
                        right: (x0 + w).min(self.width as f32 - 4.0),
                        bottom: (y0 + h).min(self.height as f32 - 4.0),
                    };
                    let rr = D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: if badge.is_pin { 4.0 * s } else { 6.0 * s },
                        radiusY: if badge.is_pin { 4.0 * s } else { 6.0 * s },
                    };

                    // Dark tinted backdrop + crisp accent border
                    let bg_col = parse_hex_color(&badge.bg_color, if badge.is_pin { 0.88 } else { 0.94 });
                    self.dynamic_brush.SetColor(&bg_col);
                    self.d2d_ctx.FillRoundedRectangle(&rr, &self.dynamic_brush);

                    let accent_col = parse_hex_color(&badge.color, 1.0);
                    self.dynamic_brush.SetColor(&accent_col);
                    self.d2d_ctx.DrawRoundedRectangle(
                        &rr,
                        &self.dynamic_brush,
                        if badge.is_pin { 1.5 * s } else { 2.0 * s },
                        None,
                    );

                    let mut text_x = rect.left + 8.0 * s;
                    if badge.icon == FilterIcon::Divine
                        && let Some(ref div_bmp) = self.div_bitmap
                    {
                        let isz = (badge.font_size.clamp(11.0, 26.0) + 2.0) * s;
                        let cy = (rect.top + rect.bottom) * 0.5;
                        let ir = D2D_RECT_F {
                            left: rect.left + 7.0 * s,
                            top: cy - isz * 0.5,
                            right: rect.left + 7.0 * s + isz,
                            bottom: cy + isz * 0.5,
                        };
                        self.d2d_ctx.DrawBitmap(
                            div_bmp,
                            Some(&ir),
                            1.0,
                            D2D1_INTERPOLATION_MODE_LINEAR,
                            None,
                            None,
                        );
                        text_x = ir.right + 6.0 * s;
                    }

                    let glyph = if badge.icon == FilterIcon::Divine {
                        ""
                    } else {
                        badge.icon.glyph()
                    };
                    let headline = if glyph.is_empty() {
                        badge.label.clone()
                    } else {
                        format!("{glyph} {}", badge.label)
                    };

                    let scaled_sz = (badge.font_size.clamp(10.0, 28.0) * s).max(8.0);
                    let fmt_key = ((scaled_sz * 10.0).round() as u32 + 10_000, false);
                    if self.fmt_cache.len() >= 64 && !self.fmt_cache.contains_key(&fmt_key) {
                        self.fmt_cache.clear();
                    }
                    let title_fmt = if let Some(existing) = self.fmt_cache.get(&fmt_key) {
                        existing.clone()
                    } else {
                        self.dwrite
                            .CreateTextFormat(
                                w!("Segoe UI"),
                                None,
                                DWRITE_FONT_WEIGHT_BOLD,
                                DWRITE_FONT_STYLE_NORMAL,
                                DWRITE_FONT_STRETCH_NORMAL,
                                scaled_sz,
                                w!("en-US"),
                            )
                            .and_then(|f| {
                                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
                                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                                Ok(f)
                            })
                            .inspect(|f| {
                                self.fmt_cache.insert(fmt_key, f.clone());
                            })
                            .unwrap_or_else(|_| self.fmt_summary.clone())
                    };

                    if let Some(ref sub) = badge.subline
                        && !badge.is_pin
                    {
                        let top_rect = D2D_RECT_F {
                            left: text_x,
                            top: rect.top + 3.0 * s,
                            right: rect.right - 8.0 * s,
                            bottom: rect.top + (rect.bottom - rect.top) * 0.56,
                        };
                        draw_outlined_text(
                            &self.d2d_ctx,
                            &headline,
                            &title_fmt,
                            &top_rect,
                            &self.dynamic_brush,
                            &self.outline_brush,
                        );
                        let sub_rect = D2D_RECT_F {
                            left: text_x,
                            top: top_rect.bottom - 1.0 * s,
                            right: rect.right - 8.0 * s,
                            bottom: rect.bottom - 3.0 * s,
                        };
                        draw_outlined_text(
                            &self.d2d_ctx,
                            sub,
                            &self.fmt_summary,
                            &sub_rect,
                            &self.white_brush,
                            &self.outline_brush,
                        );
                    } else {
                        let trect = D2D_RECT_F {
                            left: text_x,
                            top: rect.top,
                            right: rect.right - 6.0 * s,
                            bottom: rect.bottom,
                        };
                        draw_outlined_text(
                            &self.d2d_ctx,
                            &headline,
                            &title_fmt,
                            &trect,
                            &self.dynamic_brush,
                            &self.outline_brush,
                        );
                    }
                }

                let end_res = self.d2d_ctx.EndDraw(None, None);
                self.d2d_ctx.SetTarget(None);
                end_res?;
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

        /// Attach or replace the `IconCatalog` used to decode & cache official PoE2 WebP icons.
        pub fn set_icon_catalog(&mut self, catalog: poe2_core::icons::IconCatalog) {
            self.icon_catalog = Some(catalog);
            self.icon_cache.clear();
            unsafe { self.prewarm_common_icons() };
        }

        /// Pre-decode frequently used Craft Solver currency, omen, bone, and forgemark icons
        /// into `icon_cache` so the first `Ctrl+C` HUD render has 0ms synchronous WebP decode stall.
        unsafe fn prewarm_common_icons(&mut self) {
            if self.icon_catalog.is_none() {
                return;
            }
            const COMMON_ICONS: &[&str] = &[
                "Divine Orb",
                "Chaos Orb",
                "Exalted Orb",
                "Greater Exalted Orb",
                "Perfect Exalted Orb",
                "Greater Chaos Orb",
                "Perfect Chaos Orb",
                "Orb of Annulment",
                "Fracturing Orb",
                "Void Flux",
                "Essence of Horror",
                "Perfect Essence of Battle",
                "Perfect Essence of Alacrity",
                "Perfect Essence of Sorcery",
                "Perfect Essence of Haste",
                "Perfect Essence of the Body",
                "Perfect Essence of Ruin",
                "Perfect Essence of Command",
                "Sovereign Alloy",
                "Expansive Alloy",
                "Prismatic Alloy",
                "Adaptive Alloy",
                "Protective Alloy",
                "Runic Alloy",
                "Omen of Greater Exaltation",
                "Omen of Sinistral Exaltation",
                "Omen of Dextral Exaltation",
                "Omen of Sinistral Necromancy",
                "Omen of Dextral Necromancy",
                "Omen of Abyssal Echoes",
                "Omen of Sinistral Crystallisation",
                "Omen of Dextral Crystallisation",
                "Omen of Sinistral Erasure",
                "Omen of Dextral Erasure",
                "Omen of Sinistral Annulment",
                "Omen of Dextral Annulment",
                "Omen of Catalysing Exaltation",
                "Omen of Light",
                "Omen of Whittling",
                "Omen of the Sovereign",
                "Omen of the Liege",
                "Omen of the Blackblooded",
                "Preserved Rib",
                "Preserved Collarbone",
                "Preserved Jawbone",
                "Preserved Cranium",
                "Ancient Rib",
                "Gnawed Rib",
                "Gnawed Collarbone",
                "Gnawed Jawbone",
                "Incurable Hide",
                "Undying Hide",
                "Scarlet Hide",
                "Sanguine Iron",
                "Sovereign Iron",
                "Crimson Iron",
                "Auric Gold",
                "Eternal Gold",
                "Vermilion Gold",
                "Raw Bloodstone",
                "Sanguar Thread",
                "Sanguar Resin",
                "Sanguar Oil",
                "Blazing Flux",
                "Chilling Flux",
                "Crackling Flux",
                "Bloodvial of Eldra",
                "Bloodvial of Rithva",
                "Bloodvial of Sevira",
                "Bloodvial of Komaki",
                "Essence of the Sanguar",
                "Bloodbound Essence",
            ];
            for &name in COMMON_ICONS {
                let _ = unsafe { self.resolve_icon_bitmap(name) };
            }
        }

        /// Resolve a PoE2 currency/omen/bone icon by normalized name, decoding and caching
        /// its `ID2D1Bitmap1` on first access (0ms per frame thereafter).
        unsafe fn resolve_icon_bitmap(&mut self, name: &str) -> Option<ID2D1Bitmap1> {
            let key = poe2_core::icons::normalize_icon_key(name);
            if key.is_empty() {
                return None;
            }
            if (key == "divine orb" || key == "divine")
                && let Some(ref bmp) = self.div_bitmap
            {
                return Some(bmp.clone());
            }
            if let Some(cached) = self.icon_cache.get(&key) {
                return cached.clone();
            }
            let loaded = self
                .icon_catalog
                .as_ref()
                .and_then(|cat| cat.resolve(name))
                .and_then(|path| unsafe { load_trimmed_d2d_bitmap(&self.d2d_ctx, &path).ok() });
            self.icon_cache.insert(key, loaded.clone());
            loaded
        }

        /// Draw the Option C ("Mod-Linked Split Panel") icon-first Craft Price Guide HUD card
        /// with real shipped PoE2 WebP currency/omen icons, larger typography, and a live P1-S3
        /// mod target map — preserving the exact existing cursor/item overlay anchor location.
        unsafe fn draw_craft_hud_card(
            &mut self,
            ch: &poe2_core::models::HudCraftCard,
            anchor_x: i32,
            anchor_y: i32,
            screen: PixelBox,
            s: f32,
        ) {
            let show_odds = should_show_hud_hit_miss(ch);
            let snipe_banner = format_hud_snipe_banner(ch);
            let fast_sale_caption = format_hud_fast_sale_caption(ch);
            let has_cliff = ch.cliff_tip.as_deref().is_some_and(|l| !l.trim().is_empty());
            let has_footer = ch.runner_up_name.is_some() || ch.warning_short.is_some();
            let is_locked = ch.lock_reason.is_some();
            let is_normal = ch.rarity.eq_ignore_ascii_case("normal") && ch.mod_rows.is_empty();
            let is_magic = ch.rarity.eq_ignore_ascii_case("magic");
            let prefixes: Vec<&poe2_core::models::HudCraftModRow> =
                ch.mod_rows.iter().filter(|r| r.is_prefix).take(3).collect();
            let suffixes: Vec<&poe2_core::models::HudCraftModRow> =
                ch.mod_rows.iter().filter(|r| !r.is_prefix).take(3).collect();
            let has_mod_map = !prefixes.is_empty() || !suffixes.is_empty();

            // Pre-resolve real shipped PoE2 WebP bitmaps before drawing (supports up to 2 stacked omens)
            let omen_names: Vec<&str> = if !ch.omen_icon_names.is_empty() {
                ch.omen_icon_names.iter().map(String::as_str).take(2).collect()
            } else if let Some(ref o) = ch.omen_icon_name {
                vec![o.as_str()]
            } else {
                Vec::new()
            };
            let omen_bmps: Vec<Option<ID2D1Bitmap1>> = omen_names
                .iter()
                .map(|n| unsafe { self.resolve_icon_bitmap(n) })
                .collect();
            let omen_badge_txt = format_hud_omen_short_badge_for_card(ch, &omen_names);
            let unveil_pick_banner = ch
                .unveil_pick_hint
                .as_deref()
                .map(sanitize_hud_single_line)
                .filter(|t| !t.is_empty());
            let curr_bmp = ch
                .currency_icon_name
                .as_deref()
                .and_then(|n| unsafe { self.resolve_icon_bitmap(n) });
            let div_bmp = unsafe { self.resolve_icon_bitmap("Divine Orb") };
            let chaos_bmp = unsafe { self.resolve_icon_bitmap("Chaos Orb") };
            let runner_bmp = ch
                .runner_up_icon_name
                .as_deref()
                .and_then(|n| unsafe { self.resolve_icon_bitmap(n) });

            let act_txt = if let Some(ref reason) = ch.lock_reason {
                format!("{reason} · LOCKED")
            } else if ch.is_stop {
                if ch.vendor_for_gold {
                    "VENDOR FOR GOLD".to_string()
                } else {
                    "SELL AS-IS".to_string()
                }
            } else {
                ch.move_name.to_ascii_uppercase()
            };
            let long_action = act_txt.chars().count() > 20;

            // Optional concise subline under Action Name (Min-net skipped note, Echo YES/NO, 2x Forgemark target, or Normal/Magic base cue)
            let (subline_txt, subline_col) =
                resolve_hud_craft_subline(ch, is_normal, is_magic, has_mod_map);

            let left_w = if has_mod_map { 224.0 * s } else { 260.0 * s };
            let right_w = if has_mod_map { 304.0 * s } else { 0.0 };
            let card_w = left_w + right_w;
            let hdr_h = 34.0 * s;
            let snipe_h = if snipe_banner.is_some() { 26.0 * s } else { 0.0 };
            let pick_h = if unveil_pick_banner.is_some() {
                if has_mod_map { 26.0 * s } else { 36.0 * s }
            } else {
                0.0
            };
            let mod_row_h = 26.0 * s;
            let mod_gap = 4.0 * s;
            let div_h = 18.0 * s;
            let n_p = prefixes.len().max(1);
            let n_s = suffixes.len().max(1);
            let right_content_h = if has_mod_map {
                10.0 * s
                    + (n_p as f32) * mod_row_h
                    + ((n_p.saturating_sub(1)) as f32) * mod_gap
                    + div_h
                    + (n_s as f32) * mod_row_h
                    + ((n_s.saturating_sub(1)) as f32) * mod_gap
                    + 10.0 * s
            } else {
                0.0
            };

            let pedestal_h = compute_hud_pedestal_layout(
                0.0,
                left_w,
                0.0,
                omen_names.len(),
                omen_badge_txt.is_some(),
                s,
            )
            .total_height;
            let act_h = if long_action { 30.0 * s } else { 20.0 * s };
            let sub_h = if subline_txt.is_some() { 16.0 * s } else { 0.0 };
            let hero_h = 30.0 * s;
            let strip_extra = if ch.is_stop {
                if fast_sale_caption.is_some() {
                    18.0 * s
                } else {
                    0.0
                }
            } else {
                34.0 * s
            };
            let cliff_extra = if has_cliff { 20.0 * s } else { 0.0 };
            let left_min_h = 8.0 * s
                + pedestal_h
                + 5.0 * s
                + act_h
                + sub_h
                + 3.0 * s
                + hero_h
                + strip_extra
                + cliff_extra
                + 10.0 * s;
            let body_h = right_content_h.max(left_min_h);
            let odds_h = if show_odds { 24.0 * s } else { 0.0 };
            let footer_h = if has_footer { 32.0 * s } else { 0.0 };
            let card_h = hdr_h + snipe_h + pick_h + body_h + odds_h + footer_h;

            // Keep exact existing overlay anchor/position logic
            let local_x = (anchor_x - screen.x) as f32;
            let local_y = (anchor_y - screen.y) as f32;
            let mut left = local_x + 28.0 * s;
            if left + card_w + 14.0 * s > self.width as f32 {
                left = (local_x - card_w - 28.0 * s).max(14.0 * s);
            }
            let top = (local_y - card_h * 0.5)
                .clamp(14.0 * s, (self.height as f32 - card_h - 14.0 * s).max(14.0 * s));

            let rect = D2D_RECT_F {
                left,
                top,
                right: left + card_w,
                bottom: top + card_h,
            };

            unsafe {
                // Subtle molten-gold outer glow halo for high-value Jackpot items
                if ch.is_jackpot && !is_locked {
                    let halo = D2D_RECT_F {
                        left: rect.left - 2.5 * s,
                        top: rect.top - 2.5 * s,
                        right: rect.right + 2.5 * s,
                        bottom: rect.bottom + 2.5 * s,
                    };
                    self.dynamic_brush.SetColor(&parse_hex_color("#ffd466", 0.34));
                    self.d2d_ctx
                        .DrawRectangle(&halo, &self.dynamic_brush, 3.0 * s, None);
                }

                // Obsidian body + crimson (Locked) / molten-gold (Jackpot) / antique-gold frame
                self.dynamic_brush.SetColor(&parse_hex_color("#0a090d", 0.97));
                self.d2d_ctx.FillRectangle(&rect, &self.dynamic_brush);

                // Header bar plate
                let hdr_bg = if is_locked {
                    "#261012"
                } else if ch.is_jackpot {
                    "#241a0b"
                } else {
                    "#14110f"
                };
                self.dynamic_brush.SetColor(&parse_hex_color(hdr_bg, 0.98));
                self.d2d_ctx.FillRectangle(
                    &D2D_RECT_F {
                        left: rect.left + 1.0 * s,
                        top: rect.top + 1.0 * s,
                        right: rect.right - 1.0 * s,
                        bottom: rect.top + hdr_h,
                    },
                    &self.dynamic_brush,
                );

                // Outer & inner borders
                let (outer_bdr, inner_bdr, pip_col, hdr_rule_col) = if is_locked {
                    ("#d94b4b", "#662024", "#ff7b7b", "#8a2b2b")
                } else if ch.is_jackpot {
                    ("#ffd466", "#c99a32", "#ffe48a", "#d9ae4a")
                } else {
                    ("#b39150", "#3a2f1d", "#e8c55a", "#6b522c")
                };
                self.dynamic_brush.SetColor(&parse_hex_color(
                    outer_bdr,
                    if ch.is_jackpot || is_locked { 1.0 } else { 0.92 },
                ));
                self.d2d_ctx.DrawRectangle(
                    &rect,
                    &self.dynamic_brush,
                    if ch.is_jackpot || is_locked { 2.0 * s } else { 1.4 * s },
                    None,
                );
                self.dynamic_brush.SetColor(&parse_hex_color(
                    inner_bdr,
                    if ch.is_jackpot || is_locked { 0.85 } else { 0.80 },
                ));
                self.d2d_ctx.DrawRectangle(
                    &D2D_RECT_F {
                        left: rect.left + 3.0 * s,
                        top: rect.top + 3.0 * s,
                        right: rect.right - 3.0 * s,
                        bottom: rect.bottom - 3.0 * s,
                    },
                    &self.dynamic_brush,
                    0.85 * s,
                    None,
                );

                let pip = if ch.is_jackpot { 4.5 * s } else { 3.5 * s };
                self.dynamic_brush.SetColor(&parse_hex_color(pip_col, 0.98));
                for (px_c, py_c) in [
                    (rect.left, rect.top),
                    (rect.right - pip, rect.top),
                    (rect.left, rect.bottom - pip),
                    (rect.right - pip, rect.bottom - pip),
                ] {
                    self.d2d_ctx.FillRectangle(
                        &D2D_RECT_F {
                            left: px_c,
                            top: py_c,
                            right: px_c + pip,
                            bottom: py_c + pip,
                        },
                        &self.dynamic_brush,
                    );
                }

                // Header hairline
                self.dynamic_brush.SetColor(&parse_hex_color(
                    hdr_rule_col,
                    if ch.is_jackpot || is_locked { 0.92 } else { 0.85 },
                ));
                self.d2d_ctx.FillRectangle(
                    &D2D_RECT_F {
                        left: rect.left + 4.0 * s,
                        top: rect.top + hdr_h,
                        right: rect.right - 4.0 * s,
                        bottom: rect.top + hdr_h + 1.0 * s,
                    },
                    &self.dynamic_brush,
                );

                // Compact Market Confidence Badge (`5 live` / `7h old` / `Est. only`) + golden `★` title prefix
                let (conf_lbl, conf_col) = format_hud_market_badge(ch);
                let conf_reserve = 92.0 * s;
                let raw_title = if ch.item_name.is_empty() {
                    ch.base_type.to_ascii_uppercase()
                } else {
                    ch.item_name.to_ascii_uppercase()
                };
                let title_txt = if ch.is_jackpot && !is_locked {
                    format!("★ {raw_title}")
                } else {
                    raw_title
                };
                let title_w: Vec<u16> = title_txt.encode_utf16().collect();
                self.dynamic_brush.SetColor(&parse_hex_color(
                    if is_locked {
                        "#ffb4b4"
                    } else if ch.is_jackpot {
                        "#ffe8a3"
                    } else {
                        "#f2d596"
                    },
                    1.0,
                ));
                self.d2d_ctx.DrawText(
                    &title_w,
                    &self.fmt_card_title,
                    &D2D_RECT_F {
                        left: rect.left + 12.0 * s,
                        top: rect.top + 1.0 * s,
                        right: (rect.right - conf_reserve - 4.0 * s).max(rect.left + 90.0 * s),
                        bottom: rect.top + hdr_h,
                    },
                    &self.dynamic_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    Default::default(),
                );

                let conf_w: Vec<u16> = conf_lbl.encode_utf16().collect();
                self.dynamic_brush.SetColor(&parse_hex_color(conf_col, 0.98));
                self.d2d_ctx.DrawText(
                    &conf_w,
                    &self.fmt_card_meta,
                    &D2D_RECT_F {
                        left: rect.right - conf_reserve,
                        top: rect.top + 1.0 * s,
                        right: rect.right - 22.0 * s,
                        bottom: rect.top + hdr_h,
                    },
                    &self.dynamic_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    Default::default(),
                );
                let dot_sz = 7.0 * s;
                self.d2d_ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: rect.right - 16.0 * s,
                            top: rect.top + (hdr_h - dot_sz) * 0.5,
                            right: rect.right - 16.0 * s + dot_sz,
                            bottom: rect.top + (hdr_h + dot_sz) * 0.5,
                        },
                        radiusX: dot_sz * 0.5,
                        radiusY: dot_sz * 0.5,
                    },
                    &self.dynamic_brush,
                );

                // Promoted Top Hideout Snipe Banner (`BUY · asks 5d, worth 24d` / `PASS · asks 25d, worth 14d`)
                if let Some((ref sb_txt, bg_hex, bdr_hex, txt_hex)) = snipe_banner {
                    let sb_top = rect.top + hdr_h + 1.0 * s;
                    let sb_rect = D2D_RECT_F {
                        left: rect.left + 4.0 * s,
                        top: sb_top,
                        right: rect.right - 4.0 * s,
                        bottom: sb_top + snipe_h - 1.0 * s,
                    };
                    self.dynamic_brush.SetColor(&parse_hex_color(bg_hex, 0.98));
                    self.d2d_ctx.FillRectangle(&sb_rect, &self.dynamic_brush);
                    self.dynamic_brush.SetColor(&parse_hex_color(bdr_hex, 0.90));
                    self.d2d_ctx.FillRectangle(
                        &D2D_RECT_F {
                            left: sb_rect.left,
                            top: sb_rect.bottom,
                            right: sb_rect.right,
                            bottom: sb_rect.bottom + 1.0 * s,
                        },
                        &self.dynamic_brush,
                    );
                    let sw: Vec<u16> = sb_txt.encode_utf16().collect();
                    self.dynamic_brush.SetColor(&parse_hex_color(txt_hex, 1.0));
                    self.d2d_ctx.DrawText(
                        &sw,
                        &self.fmt_hud_badge,
                        &D2D_RECT_F {
                            left: sb_rect.left + 8.0 * s,
                            top: sb_rect.top,
                            right: sb_rect.right - 8.0 * s,
                            bottom: sb_rect.bottom,
                        },
                        &self.dynamic_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        Default::default(),
                    );
                }

                // Promoted Unveil / Reveal Target Pick Banner (`PICK: Flat ES (~31d) > %ES (~22d) · Reroll if miss`)
                if let Some(ref pick_txt) = unveil_pick_banner {
                    let pk_top = rect.top + hdr_h + 1.0 * s + snipe_h;
                    let pk_rect = D2D_RECT_F {
                        left: rect.left + 4.0 * s,
                        top: pk_top,
                        right: rect.right - 4.0 * s,
                        bottom: pk_top + pick_h - 1.0 * s,
                    };
                    self.dynamic_brush.SetColor(&parse_hex_color("#0a291d", 0.98));
                    self.d2d_ctx.FillRectangle(&pk_rect, &self.dynamic_brush);
                    // Left gold accent pip + emerald bottom hairline
                    self.dynamic_brush.SetColor(&parse_hex_color("#f0c76e", 0.96));
                    self.d2d_ctx.FillRectangle(
                        &D2D_RECT_F {
                            left: pk_rect.left,
                            top: pk_rect.top,
                            right: pk_rect.left + 3.0 * s,
                            bottom: pk_rect.bottom,
                        },
                        &self.dynamic_brush,
                    );
                    self.dynamic_brush.SetColor(&parse_hex_color("#34d399", 0.92));
                    self.d2d_ctx.FillRectangle(
                        &D2D_RECT_F {
                            left: pk_rect.left,
                            top: pk_rect.bottom,
                            right: pk_rect.right,
                            bottom: pk_rect.bottom + 1.0 * s,
                        },
                        &self.dynamic_brush,
                    );
                    let pw: Vec<u16> = pick_txt.encode_utf16().collect();
                    self.dynamic_brush.SetColor(&parse_hex_color("#c6ffdf", 1.0));
                    let pk_fmt = if has_mod_map {
                        &self.fmt_hud_badge
                    } else {
                        &self.fmt_hud_action_sm
                    };
                    self.d2d_ctx.DrawText(
                        &pw,
                        pk_fmt,
                        &D2D_RECT_F {
                            left: pk_rect.left + 8.0 * s,
                            top: pk_rect.top,
                            right: pk_rect.right - 8.0 * s,
                            bottom: pk_rect.bottom,
                        },
                        &self.dynamic_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        Default::default(),
                    );
                }

                // BODY SPLIT: Left Action Pedestal | Right Visual Mod Target Map
                let body_top = rect.top + hdr_h + 1.0 * s + snipe_h + pick_h;
                let body_bot = body_top + body_h;
                let col_div_x = rect.left + left_w;

                // Subtle darker recess for Left Action Column
                self.dynamic_brush.SetColor(&parse_hex_color("#0f0d12", 0.96));
                self.d2d_ctx.FillRectangle(
                    &D2D_RECT_F {
                        left: rect.left + 4.0 * s,
                        top: body_top,
                        right: col_div_x,
                        bottom: body_bot,
                    },
                    &self.dynamic_brush,
                );
                if has_mod_map {
                    self.dynamic_brush.SetColor(&parse_hex_color("#4a3b24", 0.85));
                    self.d2d_ctx.FillRectangle(
                        &D2D_RECT_F {
                            left: col_div_x,
                            top: body_top + 6.0 * s,
                            right: col_div_x + 1.0 * s,
                            bottom: body_bot - 6.0 * s,
                        },
                        &self.dynamic_brush,
                    );
                }

                // LEFT COLUMN: Side-by-side Omen + Primary Hero Pedestal (large unmistakable Omen WebPs!)
                let ped_top = body_top + 8.0 * s;
                let pedestal = compute_hud_pedestal_layout(
                    rect.left,
                    left_w,
                    ped_top,
                    omen_names.len(),
                    omen_badge_txt.is_some(),
                    s,
                );
                let sock_bdr = resolve_hud_craft_socket_border(ch);

                // Draw enlarged Omen socket(s) with vivid amethyst-gold frame
                let omen_rad = if pedestal.omen_sockets.len() >= 2 { 6.0 * s } else { 7.0 * s };
                for (i, &osock) in pedestal.omen_sockets.iter().enumerate() {
                    let orect = osock.to_d2d();
                    self.dynamic_brush.SetColor(&parse_hex_color("#1b1026", 0.98));
                    self.d2d_ctx.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: orect,
                            radiusX: omen_rad,
                            radiusY: omen_rad,
                        },
                        &self.dynamic_brush,
                    );
                    self.dynamic_brush.SetColor(&parse_hex_color("#d49bff", 0.98));
                    self.d2d_ctx.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: orect,
                            radiusX: omen_rad,
                            radiusY: omen_rad,
                        },
                        &self.dynamic_brush,
                        1.75 * s,
                        None,
                    );
                    if let Some(Some(bmp)) = omen_bmps.get(i) {
                        let irect = pedestal.omen_icons[i].to_d2d();
                        self.d2d_ctx.DrawBitmap(
                            bmp,
                            Some(&irect),
                            1.0,
                            D2D1_INTERPOLATION_MODE_LINEAR,
                            None,
                            None,
                        );
                    }
                }

                // Draw antique-gold `+` connector(s) between Omen and Primary sockets
                let plus_w: Vec<u16> = "+".encode_utf16().collect();
                let plus_fmt = if pedestal.omen_sockets.len() >= 2 {
                    &self.fmt_hud_badge
                } else {
                    &self.fmt_hud_action
                };
                self.dynamic_brush.SetColor(&parse_hex_color("#f0c76e", 0.98));
                for &pr in &pedestal.plus_rects {
                    let pr_d2d = pr.to_d2d();
                    self.d2d_ctx.DrawText(
                        &plus_w,
                        plus_fmt,
                        &pr_d2d,
                        &self.dynamic_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        Default::default(),
                    );
                }

                // Draw primary Currency / Bone / Essence socket
                let sock_rect = pedestal.primary_socket.to_d2d();
                self.dynamic_brush.SetColor(&parse_hex_color("#17130f", 0.98));
                self.d2d_ctx.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: sock_rect,
                        radiusX: 7.0 * s,
                        radiusY: 7.0 * s,
                    },
                    &self.dynamic_brush,
                );
                self.dynamic_brush.SetColor(&parse_hex_color(sock_bdr, 0.92));
                self.d2d_ctx.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: sock_rect,
                        radiusX: 7.0 * s,
                        radiusY: 7.0 * s,
                    },
                    &self.dynamic_brush,
                    1.6 * s,
                    None,
                );
                if let Some(ref bmp) = curr_bmp {
                    let irect = pedestal.primary_icon.to_d2d();
                    self.d2d_ctx.DrawBitmap(
                        bmp,
                        Some(&irect),
                        1.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    );
                }

                // Crisp Omen short-name badge pill directly below the pedestal (`+ SINISTRAL NECRO`)
                if let (Some(badge_r), Some(badge_txt)) =
                    (pedestal.omen_badge_rect, omen_badge_txt.as_deref())
                {
                    let br = badge_r.to_d2d();
                    let brr = D2D1_ROUNDED_RECT {
                        rect: br,
                        radiusX: 4.0 * s,
                        radiusY: 4.0 * s,
                    };
                    self.dynamic_brush.SetColor(&parse_hex_color("#1d122b", 0.98));
                    self.d2d_ctx.FillRoundedRectangle(&brr, &self.dynamic_brush);
                    self.dynamic_brush.SetColor(&parse_hex_color("#b478f0", 0.92));
                    self.d2d_ctx
                        .DrawRoundedRectangle(&brr, &self.dynamic_brush, 1.1 * s, None);
                    let bw: Vec<u16> = badge_txt.encode_utf16().collect();
                    self.dynamic_brush.SetColor(&parse_hex_color("#ecd1ff", 1.0));
                    self.d2d_ctx.DrawText(
                        &bw,
                        &self.fmt_hud_subline,
                        &D2D_RECT_F {
                            left: br.left + 4.0 * s,
                            top: br.top,
                            right: br.right - 4.0 * s,
                            bottom: br.bottom,
                        },
                        &self.dynamic_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        Default::default(),
                    );
                }

                // Action Name (auto-steps down to 12.5px 2-line wrapped font when > 20 chars; strictly clipped)
                let act_y = ped_top + pedestal.total_height + 5.0 * s;
                let act_w: Vec<u16> = act_txt.encode_utf16().collect();
                self.dynamic_brush.SetColor(&parse_hex_color(
                    if is_locked {
                        "#ff8f8f"
                    } else if ch.is_stop && ch.vendor_for_gold {
                        "#f0b94a"
                    } else {
                        "#f5deb0"
                    },
                    1.0,
                ));
                let act_fmt = if long_action {
                    &self.fmt_hud_action_sm
                } else {
                    &self.fmt_hud_action
                };
                self.d2d_ctx.DrawText(
                    &act_w,
                    act_fmt,
                    &D2D_RECT_F {
                        left: rect.left + 8.0 * s,
                        top: act_y,
                        right: col_div_x - 8.0 * s,
                        bottom: act_y + act_h,
                    },
                    &self.dynamic_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    Default::default(),
                );

                // Optional subline (Echo YES/NO, 2x Forgemark target, multi-omen stack, or Normal base cue)
                if let Some(ref sub_str) = subline_txt {
                    let sub_y = act_y + act_h + 1.0 * s;
                    let sub_w: Vec<u16> = sub_str.encode_utf16().collect();
                    self.dynamic_brush.SetColor(&parse_hex_color(subline_col, 0.98));
                    self.d2d_ctx.DrawText(
                        &sub_w,
                        &self.fmt_hud_subline,
                        &D2D_RECT_F {
                            left: rect.left + 8.0 * s,
                            top: sub_y,
                            right: col_div_x - 8.0 * s,
                            bottom: sub_y + sub_h,
                        },
                        &self.dynamic_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        Default::default(),
                    );
                }

                // Giant Hero Value (+15.7d [Divine Orb] or 28d [Divine Orb]) — cleanly centered
                let hero_y = act_y + act_h + sub_h + 3.0 * s;
                let hero_col = if is_locked {
                    "#f2d596"
                } else if ch.is_stop {
                    if ch.vendor_for_gold { "#f0b94a" } else { "#f2d596" }
                } else if ch.net_positive {
                    "#5ce8ab"
                } else {
                    "#ff7b7b"
                };
                let hero_val = if ch.is_stop {
                    ch.list_price.clone()
                } else {
                    ch.net_str.clone()
                };
                let hero_orb = if (ch.is_stop && ch.list_is_div) || (!ch.is_stop && ch.net_is_div) {
                    div_bmp.as_ref()
                } else {
                    chaos_bmp.as_ref()
                };
                let horb_sz = 24.0 * s;
                let (hero_text_right, orb_left_opt) = compute_centered_hero_x(
                    rect.left,
                    left_w,
                    hero_val.chars().count(),
                    hero_orb.is_some(),
                    s,
                );
                let hv_w: Vec<u16> = hero_val.encode_utf16().collect();
                self.dynamic_brush.SetColor(&parse_hex_color(hero_col, 1.0));
                self.d2d_ctx.DrawText(
                    &hv_w,
                    &self.fmt_hud_hero,
                    &D2D_RECT_F {
                        left: rect.left + 8.0 * s,
                        top: hero_y,
                        right: hero_text_right,
                        bottom: hero_y + hero_h,
                    },
                    &self.dynamic_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    Default::default(),
                );
                if let (Some(orb), Some(ox)) = (hero_orb, orb_left_opt) {
                    let oy = hero_y + (hero_h - horb_sz) * 0.5;
                    self.d2d_ctx.DrawBitmap(
                        orb,
                        Some(&D2D_RECT_F {
                            left: ox,
                            top: oy,
                            right: ox + horb_sz,
                            bottom: oy + horb_sz,
                        }),
                        1.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    );
                }

                let mut next_extra_y = hero_y + hero_h;
                if ch.is_stop {
                    // Never repeat the exact sell price in a second pill; only show fast-sale hint if distinct.
                    if let Some(ref fast_txt) = fast_sale_caption {
                        let fy = next_extra_y + 2.0 * s;
                        let fw: Vec<u16> = fast_txt.encode_utf16().collect();
                        self.dynamic_brush.SetColor(&parse_hex_color("#a39987", 0.96));
                        self.d2d_ctx.DrawText(
                            &fw,
                            &self.fmt_hud_subline,
                            &D2D_RECT_F {
                                left: rect.left + 8.0 * s,
                                top: fy,
                                right: col_div_x - 8.0 * s,
                                bottom: fy + 16.0 * s,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                        next_extra_y = fy + 16.0 * s;
                    }
                } else {
                    // Single clean split stat strip: `EV 24.7d (-18c) | Sell 9.0d`
                    let strip_y = next_extra_y + 8.0 * s;
                    let strip_h = 26.0 * s;
                    let strip_x = rect.left + 10.0 * s;
                    let strip_w = left_w - 20.0 * s;
                    let strip_rect = D2D_RECT_F {
                        left: strip_x,
                        top: strip_y,
                        right: strip_x + strip_w,
                        bottom: strip_y + strip_h,
                    };
                    let strip_rr = D2D1_ROUNDED_RECT {
                        rect: strip_rect,
                        radiusX: 4.5 * s,
                        radiusY: 4.5 * s,
                    };
                    self.dynamic_brush.SetColor(&parse_hex_color("#15131a", 0.96));
                    self.d2d_ctx
                        .FillRoundedRectangle(&strip_rr, &self.dynamic_brush);
                    self.dynamic_brush.SetColor(&parse_hex_color("#4a3c27", 0.82));
                    self.d2d_ctx
                        .DrawRoundedRectangle(&strip_rr, &self.dynamic_brush, 1.0 * s, None);

                    let split_x = strip_x + strip_w * 0.60;
                    self.dynamic_brush.SetColor(&parse_hex_color("#3f3526", 0.90));
                    self.d2d_ctx.FillRectangle(
                        &D2D_RECT_F {
                            left: split_x,
                            top: strip_y + 4.0 * s,
                            right: split_x + 1.0 * s,
                            bottom: strip_y + strip_h - 4.0 * s,
                        },
                        &self.dynamic_brush,
                    );

                    let (ev_txt, sell_txt) = format_hud_split_strip(ch);
                    let ev_w: Vec<u16> = ev_txt.encode_utf16().collect();
                    self.dynamic_brush.SetColor(&parse_hex_color("#ede4d3", 0.98));
                    self.d2d_ctx.DrawText(
                        &ev_w,
                        &self.fmt_hud_subline,
                        &D2D_RECT_F {
                            left: strip_x + 4.0 * s,
                            top: strip_y,
                            right: split_x - 3.0 * s,
                            bottom: strip_y + strip_h,
                        },
                        &self.dynamic_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        Default::default(),
                    );
                    let sell_w: Vec<u16> = sell_txt.encode_utf16().collect();
                    self.dynamic_brush.SetColor(&parse_hex_color("#f2d596", 0.98));
                    self.d2d_ctx.DrawText(
                        &sell_w,
                        &self.fmt_hud_subline,
                        &D2D_RECT_F {
                            left: split_x + 3.0 * s,
                            top: strip_y,
                            right: strip_x + strip_w - 4.0 * s,
                            bottom: strip_y + strip_h,
                        },
                        &self.dynamic_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        Default::default(),
                    );
                    next_extra_y = strip_y + strip_h;
                }

                // Clean 1-line cyan ES cliff caption (no extra rounded pill box)
                if let Some(ref tip) = ch.cliff_tip
                    && !tip.trim().is_empty()
                {
                    let cy = next_extra_y + 4.0 * s;
                    let cw: Vec<u16> = format!("▲ {}", tip.trim()).encode_utf16().collect();
                    self.dynamic_brush.SetColor(&parse_hex_color("#6ce8ff", 0.98));
                    self.d2d_ctx.DrawText(
                        &cw,
                        &self.fmt_hud_subline,
                        &D2D_RECT_F {
                            left: rect.left + 8.0 * s,
                            top: cy,
                            right: col_div_x - 8.0 * s,
                            bottom: cy + 16.0 * s,
                        },
                        &self.dynamic_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        Default::default(),
                    );
                }

                // RIGHT COLUMN: Live P1-P3 / S1-S3 Visual Mod Target Map (de-boxed passive rows!)
                if has_mod_map {
                    let rx = col_div_x + 14.0 * s;
                    let rw = right_w - 22.0 * s;
                    let mut ry = body_top + 10.0 * s;

                    let draw_mod_pill = |ctx: &ID2D1DeviceContext,
                                         brush: &ID2D1SolidColorBrush,
                                         fmt_mod: &IDWriteTextFormat,
                                         fmt_tag: &IDWriteTextFormat,
                                         fmt_meta: &IDWriteTextFormat,
                                         y: f32,
                                         row: &poe2_core::models::HudCraftModRow| {
                        let rr = D2D_RECT_F {
                            left: rx,
                            top: y,
                            right: rx + rw,
                            bottom: y + mod_row_h,
                        };
                        let is_active = row.is_target || row.is_random_candidate;
                        let (bg_col, bg_a, bdr_col, bdr_w, txt_col) = if row.is_target && row.is_unveil {
                            ("#0c2b1e", 0.98, "#45e69e", 1.75 * s, "#b8ffd9")
                        } else if row.is_target && row.is_fill {
                            ("#0e2e36", 0.96, "#38d9c0", 1.75 * s, "#aef7ec")
                        } else if row.is_target {
                            ("#3a1218", 0.98, "#ff4f5e", 1.75 * s, "#ffd0d4")
                        } else if row.is_random_candidate {
                            ("#261614", 0.95, "#c46b4b", 1.25 * s, "#f2c6b8")
                        } else if row.empty {
                            ("#0d0c11", 0.45, "#29231d", 0.0, "#6c6458")
                        } else if row.crafted {
                            ("#101b29", 0.58, "#3b6ea5", 0.0, "#9ecaff")
                        } else if row.desecrated {
                            ("#0e1f18", 0.58, "#2f7a58", 0.0, "#8be3b5")
                        } else if row.fractured {
                            ("#1c170e", 0.58, "#a6853c", 0.0, "#e8cb82")
                        } else {
                            ("#151319", 0.52, "#342c22", 0.0, "#d8d1c5")
                        };

                        // Pointer arrow strictly on TARGET / RANDOM candidate rows
                        if is_active {
                            let arr_w: Vec<u16> = if row.is_target { "▶" } else { "•" }
                                .encode_utf16()
                                .collect();
                            brush.SetColor(&parse_hex_color(bdr_col, 1.0));
                            ctx.DrawText(
                                &arr_w,
                                fmt_tag,
                                &D2D_RECT_F {
                                    left: col_div_x + 2.0 * s,
                                    top: y,
                                    right: rx,
                                    bottom: y + mod_row_h,
                                },
                                brush,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                Default::default(),
                            );
                        }

                        let row_rr = D2D1_ROUNDED_RECT {
                            rect: rr,
                            radiusX: 4.0 * s,
                            radiusY: 4.0 * s,
                        };
                        brush.SetColor(&parse_hex_color(bg_col, bg_a));
                        ctx.FillRoundedRectangle(&row_rr, brush);
                        // De-box passive mods: draw border strokes strictly for active targets/candidates
                        if is_active {
                            brush.SetColor(&parse_hex_color(bdr_col, 0.95));
                            ctx.DrawRoundedRectangle(&row_rr, brush, bdr_w, None);
                        }

                        // Left slot badge (P1..S3)
                        let tag_r = D2D_RECT_F {
                            left: rx + 4.0 * s,
                            top: y + 3.0 * s,
                            right: rx + 28.0 * s,
                            bottom: y + mod_row_h - 3.0 * s,
                        };
                        brush.SetColor(&parse_hex_color(
                            if row.is_target { bdr_col } else { "#241e18" },
                            if row.is_target { 0.28 } else { 0.82 },
                        ));
                        ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: tag_r,
                                radiusX: 3.0 * s,
                                radiusY: 3.0 * s,
                            },
                            brush,
                        );
                        let tw: Vec<u16> = row.slot_tag.encode_utf16().collect();
                        brush.SetColor(&parse_hex_color(
                            if row.is_target { "#ffffff" } else { "#a89778" },
                            0.98,
                        ));
                        ctx.DrawText(
                            &tw,
                            fmt_tag,
                            &tag_r,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );

                        // Right-side compact status / tier chip (F, D, C, T1)
                        let mut badge_parts: Vec<&str> = Vec::new();
                        if row.fractured {
                            badge_parts.push("F");
                        }
                        if row.desecrated {
                            badge_parts.push("D");
                        }
                        if row.crafted {
                            badge_parts.push("C");
                        }
                        if !row.tier.is_empty() && !row.empty {
                            badge_parts.push(row.tier.as_str());
                        }
                        let badge_txt = badge_parts.join(" ");
                        let badge_reserve = if badge_txt.is_empty() { 6.0 * s } else { 46.0 * s };
                        if !badge_txt.is_empty() {
                            let bcol = if row.tier == "T1" || row.fractured {
                                "#f0c76e"
                            } else if row.desecrated {
                                "#5ce8ab"
                            } else if row.crafted {
                                "#7cb8ff"
                            } else {
                                "#948a7a"
                            };
                            let bw: Vec<u16> = badge_txt.encode_utf16().collect();
                            brush.SetColor(&parse_hex_color(bcol, 0.96));
                            ctx.DrawText(
                                &bw,
                                fmt_meta,
                                &D2D_RECT_F {
                                    left: rx + rw - 48.0 * s,
                                    top: y,
                                    right: rx + rw - 6.0 * s,
                                    bottom: y + mod_row_h,
                                },
                                brush,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                Default::default(),
                            );
                        }

                        // Clean single-line mod text without redundant prefixes or embedded newlines
                        let clean_mod = sanitize_hud_single_line(&row.text);
                        let mw: Vec<u16> = clean_mod.encode_utf16().collect();
                        brush.SetColor(&parse_hex_color(txt_col, 0.98));
                        ctx.DrawText(
                            &mw,
                            fmt_mod,
                            &D2D_RECT_F {
                                left: rx + 33.0 * s,
                                top: y,
                                right: rx + rw - badge_reserve,
                                bottom: y + mod_row_h,
                            },
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                    };

                    for p in &prefixes {
                        draw_mod_pill(
                            &self.d2d_ctx,
                            &self.dynamic_brush,
                            &self.fmt_hud_mod,
                            &self.fmt_hud_badge,
                            &self.fmt_card_meta,
                            ry,
                            p,
                        );
                        ry += mod_row_h + mod_gap;
                    }

                    // Gold centered PREFIXES / SUFFIXES hairline divider
                    let div_mid = ry - mod_gap * 0.5 + div_h * 0.5;
                    self.dynamic_brush.SetColor(&parse_hex_color("#5e4b2b", 0.85));
                    self.d2d_ctx.FillRectangle(
                        &D2D_RECT_F {
                            left: rx + 4.0 * s,
                            top: div_mid,
                            right: rx + rw * 0.27,
                            bottom: div_mid + 1.0 * s,
                        },
                        &self.dynamic_brush,
                    );
                    self.d2d_ctx.FillRectangle(
                        &D2D_RECT_F {
                            left: rx + rw * 0.73,
                            top: div_mid,
                            right: rx + rw - 4.0 * s,
                            bottom: div_mid + 1.0 * s,
                        },
                        &self.dynamic_brush,
                    );
                    let div_txt = if is_magic {
                        "MAGIC · 1P / 1S"
                    } else {
                        "PREFIXES / SUFFIXES"
                    };
                    let div_lbl: Vec<u16> = div_txt.encode_utf16().collect();
                    self.dynamic_brush.SetColor(&parse_hex_color("#9c8760", 0.92));
                    self.d2d_ctx.DrawText(
                        &div_lbl,
                        &self.fmt_hud_subline,
                        &D2D_RECT_F {
                            left: rx + rw * 0.24,
                            top: div_mid - 9.0 * s,
                            right: rx + rw * 0.76,
                            bottom: div_mid + 9.0 * s,
                        },
                        &self.dynamic_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        Default::default(),
                    );
                    ry = ry - mod_gap + div_h;

                    for sf in &suffixes {
                        draw_mod_pill(
                            &self.d2d_ctx,
                            &self.dynamic_brush,
                            &self.fmt_hud_mod,
                            &self.fmt_hud_badge,
                            &self.fmt_card_meta,
                            ry,
                            sf,
                        );
                        ry += mod_row_h + mod_gap;
                    }
                }

                // HIT / MISS ODDS SUB-BAND (probabilistic moves; amber HIGH VAR tint when hit < 35%)
                let odds_top = body_bot;
                if show_odds
                    && let Some(ref odds) = ch.hit_miss_line
                    && let Some(parts) = parse_hud_hit_miss_parts(odds)
                {
                    let odds_bot = odds_top + odds_h;
                    let high_var = ch.is_high_variance || parts.is_high_variance();
                    let band_bg = if high_var { "#1a140d" } else { "#10131a" };
                    let band_rule = if high_var { "#8a6824" } else { "#3d3324" };
                    self.dynamic_brush.SetColor(&parse_hex_color(band_bg, 0.98));
                    self.d2d_ctx.FillRectangle(
                        &D2D_RECT_F {
                            left: rect.left + 4.0 * s,
                            top: odds_top,
                            right: rect.right - 4.0 * s,
                            bottom: odds_bot,
                        },
                        &self.dynamic_brush,
                    );
                    self.dynamic_brush.SetColor(&parse_hex_color(band_rule, 0.90));
                    self.d2d_ctx.FillRectangle(
                        &D2D_RECT_F {
                            left: rect.left + 4.0 * s,
                            top: odds_top,
                            right: rect.right - 4.0 * s,
                            bottom: odds_top + 1.0 * s,
                        },
                        &self.dynamic_brush,
                    );

                    // Optional compact amber `HIGH VAR` pill on the left edge when hit < 35%
                    let mut left_edge = rect.left + 10.0 * s;
                    if high_var {
                        let hv_w_px = 68.0 * s;
                        let hv_r = D2D_RECT_F {
                            left: left_edge,
                            top: odds_top + 3.5 * s,
                            right: left_edge + hv_w_px,
                            bottom: odds_bot - 3.5 * s,
                        };
                        let hv_rr = D2D1_ROUNDED_RECT {
                            rect: hv_r,
                            radiusX: 3.5 * s,
                            radiusY: 3.5 * s,
                        };
                        self.dynamic_brush.SetColor(&parse_hex_color("#33220d", 0.98));
                        self.d2d_ctx.FillRoundedRectangle(&hv_rr, &self.dynamic_brush);
                        self.dynamic_brush.SetColor(&parse_hex_color("#f0b94a", 0.92));
                        self.d2d_ctx
                            .DrawRoundedRectangle(&hv_rr, &self.dynamic_brush, 1.0 * s, None);
                        let hvw: Vec<u16> = "HIGH VAR".encode_utf16().collect();
                        self.d2d_ctx.DrawText(
                            &hvw,
                            &self.fmt_hud_subline,
                            &hv_r,
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                        left_edge += hv_w_px + 6.0 * s;
                    }

                    let hit_col = if high_var { "#f0b94a" } else { "#5ce8ab" };
                    if let Some(ref right_part) = parts.right {
                        let avail_mid = left_edge + (rect.right - 10.0 * s - left_edge) * 0.5;
                        let lw: Vec<u16> = parts.left.encode_utf16().collect();
                        self.dynamic_brush.SetColor(&parse_hex_color(hit_col, 1.0));
                        self.d2d_ctx.DrawText(
                            &lw,
                            &self.fmt_card_meta,
                            &D2D_RECT_F {
                                left: left_edge,
                                top: odds_top + 1.0 * s,
                                right: avail_mid - 10.0 * s,
                                bottom: odds_bot,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );

                        let sep_w: Vec<u16> = "·".encode_utf16().collect();
                        self.dynamic_brush.SetColor(&parse_hex_color("#8f826c", 0.95));
                        self.d2d_ctx.DrawText(
                            &sep_w,
                            &self.fmt_hud_badge,
                            &D2D_RECT_F {
                                left: avail_mid - 9.0 * s,
                                top: odds_top + 1.0 * s,
                                right: avail_mid + 9.0 * s,
                                bottom: odds_bot,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );

                        let rw: Vec<u16> = right_part.encode_utf16().collect();
                        self.dynamic_brush.SetColor(&parse_hex_color("#ffae6b", 1.0));
                        self.d2d_ctx.DrawText(
                            &rw,
                            &self.fmt_card_note,
                            &D2D_RECT_F {
                                left: avail_mid + 10.0 * s,
                                top: odds_top + 1.0 * s,
                                right: rect.right - 10.0 * s,
                                bottom: odds_bot,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                    } else {
                        // Resilient single-line fallback when delimiter is absent
                        let lw: Vec<u16> = parts.left.encode_utf16().collect();
                        self.dynamic_brush.SetColor(&parse_hex_color(hit_col, 1.0));
                        self.d2d_ctx.DrawText(
                            &lw,
                            &self.fmt_hud_subline,
                            &D2D_RECT_F {
                                left: left_edge,
                                top: odds_top + 1.0 * s,
                                right: rect.right - 10.0 * s,
                                bottom: odds_bot,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                    }
                }

                // FOOTER: ONLY #2 Runner-Up Chip + Optional Warning Badge (no #3 clutter)
                if has_footer {
                    let f_top = odds_top + odds_h;
                    self.dynamic_brush.SetColor(&parse_hex_color("#0c0b10", 0.98));
                    self.d2d_ctx.FillRectangle(
                        &D2D_RECT_F {
                            left: rect.left + 4.0 * s,
                            top: f_top,
                            right: rect.right - 4.0 * s,
                            bottom: rect.bottom - 4.0 * s,
                        },
                        &self.dynamic_brush,
                    );
                    self.dynamic_brush.SetColor(&parse_hex_color("#4a3b24", 0.85));
                    self.d2d_ctx.FillRectangle(
                        &D2D_RECT_F {
                            left: rect.left + 4.0 * s,
                            top: f_top,
                            right: rect.right - 4.0 * s,
                            bottom: f_top + 1.0 * s,
                        },
                        &self.dynamic_brush,
                    );

                    let has_warn = ch.warning_short.is_some();
                    let warn_reserve = if has_warn { 174.0 * s } else { 0.0 };
                    let chips_left = rect.left + 10.0 * s;
                    let chips_avail = (card_w - 20.0 * s - warn_reserve).max(120.0 * s);

                    if let Some(ref r2_name) = ch.runner_up_name {
                        let cr = D2D_RECT_F {
                            left: chips_left,
                            top: f_top + 4.0 * s,
                            right: chips_left + chips_avail,
                            bottom: rect.bottom - 4.0 * s,
                        };
                        self.dynamic_brush.SetColor(&parse_hex_color("#15131b", 0.96));
                        self.d2d_ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: cr,
                                radiusX: 4.0 * s,
                                radiusY: 4.0 * s,
                            },
                            &self.dynamic_brush,
                        );
                        self.dynamic_brush.SetColor(&parse_hex_color("#3a3023", 0.88));
                        self.d2d_ctx.DrawRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: cr,
                                radiusX: 4.0 * s,
                                radiusY: 4.0 * s,
                            },
                            &self.dynamic_brush,
                            0.9 * s,
                            None,
                        );

                        let mut cx = cr.left + 5.0 * s;
                        let rtag: Vec<u16> = "#2".encode_utf16().collect();
                        self.dynamic_brush.SetColor(&parse_hex_color("#a18b64", 0.96));
                        self.d2d_ctx.DrawText(
                            &rtag,
                            &self.fmt_hud_badge,
                            &D2D_RECT_F {
                                left: cx,
                                top: cr.top,
                                right: cx + 20.0 * s,
                                bottom: cr.bottom,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                        cx += 21.0 * s;

                        if let Some(ref icon) = runner_bmp {
                            let isz = 16.0 * s;
                            let iy = cr.top + ((cr.bottom - cr.top) - isz) * 0.5;
                            self.d2d_ctx.DrawBitmap(
                                icon,
                                Some(&D2D_RECT_F {
                                    left: cx,
                                    top: iy,
                                    right: cx + isz,
                                    bottom: iy + isz,
                                }),
                                1.0,
                                D2D1_INTERPOLATION_MODE_LINEAR,
                                None,
                                None,
                            );
                            cx += isz + 5.0 * s;
                        }

                        let net = ch.runner_up_net.as_deref();
                        let txt = if let Some(n) = net {
                            format!("{r2_name} {n}")
                        } else {
                            r2_name.to_string()
                        };
                        let tw: Vec<u16> = txt.encode_utf16().collect();
                        let tcol = if net.is_some_and(|n| n.starts_with('+')) {
                            "#8ee6c2"
                        } else {
                            "#cfc5b2"
                        };
                        self.dynamic_brush.SetColor(&parse_hex_color(tcol, 0.96));
                        self.d2d_ctx.DrawText(
                            &tw,
                            &self.fmt_card_note,
                            &D2D_RECT_F {
                                left: cx,
                                top: cr.top,
                                right: cr.right - 5.0 * s,
                                bottom: cr.bottom,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                    }

                    if let Some(ref warn) = ch.warning_short {
                        let ww: Vec<u16> = format!("⚠ {warn}").encode_utf16().collect();
                        self.dynamic_brush.SetColor(&parse_hex_color("#ff9b9b", 0.98));
                        self.d2d_ctx.DrawText(
                            &ww,
                            &self.fmt_card_meta,
                            &D2D_RECT_F {
                                left: if ch.runner_up_name.is_some() {
                                    rect.right - warn_reserve - 6.0 * s
                                } else {
                                    rect.left + 12.0 * s
                                },
                                top: f_top + 2.0 * s,
                                right: rect.right - 10.0 * s,
                                bottom: rect.bottom - 2.0 * s,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                    }
                }
            }
        }

        /// Draw the passive Well of Souls / Reforging Bench Unveil Advisor overlay card
        /// (dark obsidian & emerald/amber/gold) anchored cleanly beside the right edge of the
        /// center modal (or top-center fallback on narrow displays) so it never obscures the 3
        /// click boxes, `CONFIRM`, or the Echoes Reroll (`⟳`) button.
        unsafe fn draw_unveil_card(
            &mut self,
            unveil: &poe2_core::models::HudUnveilCard,
            s: f32,
        ) {
            let n = unveil.choices.len().clamp(1, 3);
            let card_w = 516.0 * s;
            let hdr_h = 40.0 * s;
            let has_banner = !unveil.verdict_banner.is_empty();
            let banner_h = if has_banner { 32.0 * s } else { 0.0 };
            let row_h = 46.0 * s;
            let pad = 10.0 * s;
            let card_h = hdr_h
                + (if has_banner { banner_h + 8.0 * s } else { 0.0 })
                + (n as f32) * (row_h + 6.0 * s)
                + pad * 1.4;

            // Place snugly to the RIGHT of the detected Well of Souls / Reforging Bench modal
            // (works whether Inventory is open and pushes the modal left, or closed/centered!),
            // aligning vertically with the 3 in-game choice boxes. Falls back to top-center on
            // narrow displays.
            let right_of_modal = unveil
                .modal_right_x
                .map(|rx| (rx as f32) + 18.0 * s)
                .unwrap_or_else(|| (self.width as f32) * 0.5 + 360.0 * s);
            let desired_top = if let Some(&first_choice_y) = unveil.choice_y_centers.first() {
                let rows_offset = hdr_h + (if has_banner { banner_h + 14.0 * s } else { 7.0 * s });
                ((first_choice_y as f32) - rows_offset - row_h * 0.5).max(32.0 * s)
            } else {
                ((self.height as f32) * 0.36).max(48.0 * s)
            };
            let clamped_top = desired_top.min(((self.height as f32) - card_h - 16.0 * s).max(20.0 * s));
            let (left, top) = if right_of_modal + card_w + 16.0 * s <= self.width as f32 {
                (right_of_modal.max(16.0 * s), clamped_top)
            } else {
                (((self.width as f32) - card_w) * 0.5, 24.0 * s)
            };

            let rect = D2D_RECT_F {
                left,
                top,
                right: left + card_w,
                bottom: top + card_h,
            };

            let rib_bmp = unsafe { self.resolve_icon_bitmap("Preserved Rib") };
            let modal_label = if unveil.modal_title.is_empty() {
                "WELL OF SOULS"
            } else {
                unveil.modal_title.as_str()
            };

            unsafe {
                // Dark stone obsidian frame + gold/amber/emerald border
                self.dynamic_brush.SetColor(&parse_hex_color("#0c0b10", 0.97));
                self.d2d_ctx.FillRectangle(&rect, &self.dynamic_brush);
                let frame_col = if unveil.recommend_reroll {
                    "#d99b38"
                } else {
                    "#9e7f42"
                };
                self.dynamic_brush.SetColor(&parse_hex_color(frame_col, 0.94));
                self.d2d_ctx
                    .DrawRectangle(&rect, &self.dynamic_brush, 1.5 * s, None);

                // Header bar with Preserved Rib icon + Modal Title + Item Name + F8 Rescan hint
                let mut hx = rect.left + 10.0 * s;
                if let Some(ref bmp) = rib_bmp {
                    let isz = 24.0 * s;
                    let iy = rect.top + (hdr_h - isz) * 0.5;
                    self.d2d_ctx.DrawBitmap(
                        bmp,
                        Some(&D2D_RECT_F {
                            left: hx,
                            top: iy,
                            right: hx + isz,
                            bottom: iy + isz,
                        }),
                        1.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    );
                    hx += isz + 8.0 * s;
                }
                let item_disp = if unveil.item_name.is_empty() {
                    unveil.base_type.to_ascii_uppercase()
                } else {
                    unveil.item_name.to_ascii_uppercase()
                };
                let title = format!("{modal_label} · {item_disp}");
                let title_w: Vec<u16> = title.encode_utf16().collect();
                self.dynamic_brush.SetColor(&parse_hex_color("#f0d394", 1.0));
                self.d2d_ctx.DrawText(
                    &title_w,
                    &self.fmt_card_title,
                    &D2D_RECT_F {
                        left: hx,
                        top: rect.top + 8.0 * s,
                        right: rect.right - 92.0 * s,
                        bottom: rect.top + hdr_h,
                    },
                    &self.dynamic_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    Default::default(),
                );

                // Subtle F8 Rescan hint pill on top-right
                let hint_rect = D2D_RECT_F {
                    left: rect.right - 88.0 * s,
                    top: rect.top + 9.0 * s,
                    right: rect.right - 10.0 * s,
                    bottom: rect.top + hdr_h - 9.0 * s,
                };
                self.dynamic_brush.SetColor(&parse_hex_color("#18161d", 0.95));
                self.d2d_ctx.FillRectangle(&hint_rect, &self.dynamic_brush);
                self.dynamic_brush.SetColor(&parse_hex_color("#4a3e28", 0.85));
                self.d2d_ctx
                    .DrawRectangle(&hint_rect, &self.dynamic_brush, 0.9 * s, None);
                let hint_w: Vec<u16> = "F8 Rescan".encode_utf16().collect();
                self.dynamic_brush.SetColor(&parse_hex_color("#b8aa90", 0.95));
                self.d2d_ctx.DrawText(
                    &hint_w,
                    &self.fmt_card_meta,
                    &D2D_RECT_F {
                        left: hint_rect.left + 6.0 * s,
                        top: hint_rect.top + 2.0 * s,
                        right: hint_rect.right - 4.0 * s,
                        bottom: hint_rect.bottom,
                    },
                    &self.dynamic_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    Default::default(),
                );

                // Hairline gold rule
                self.dynamic_brush.SetColor(&parse_hex_color("#6b522c", 0.85));
                self.d2d_ctx.FillRectangle(
                    &D2D_RECT_F {
                        left: rect.left + 10.0 * s,
                        top: rect.top + hdr_h,
                        right: rect.right - 10.0 * s,
                        bottom: rect.top + hdr_h + 1.0 * s,
                    },
                    &self.dynamic_brush,
                );

                let mut cur_y = rect.top + hdr_h + 7.0 * s;

                // Prominent PICK #N (emerald) or REROLL w/ ECHOES (amber) verdict banner
                if has_banner {
                    let brect = D2D_RECT_F {
                        left: rect.left + pad,
                        top: cur_y,
                        right: rect.right - pad,
                        bottom: cur_y + banner_h,
                    };
                    let (b_bg, b_border, b_txt) = if unveil.recommend_reroll {
                        ("#281d0b", "#f0b94a", "#ffd97d")
                    } else {
                        ("#0d281e", "#34d399", "#6ef2ba")
                    };
                    self.dynamic_brush.SetColor(&parse_hex_color(b_bg, 0.97));
                    self.d2d_ctx.FillRectangle(&brect, &self.dynamic_brush);
                    self.dynamic_brush.SetColor(&parse_hex_color(b_border, 0.94));
                    self.d2d_ctx
                        .DrawRectangle(&brect, &self.dynamic_brush, 1.3 * s, None);
                    let bw: Vec<u16> = unveil.verdict_banner.encode_utf16().collect();
                    self.dynamic_brush.SetColor(&parse_hex_color(b_txt, 1.0));
                    self.d2d_ctx.DrawText(
                        &bw,
                        &self.fmt_card_stat,
                        &D2D_RECT_F {
                            left: brect.left + 10.0 * s,
                            top: brect.top + 5.0 * s,
                            right: brect.right - 10.0 * s,
                            bottom: brect.bottom - 3.0 * s,
                        },
                        &self.dynamic_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        Default::default(),
                    );
                    cur_y += banner_h + 7.0 * s;
                }

                // 3 Choice rows in exact top-to-bottom order (#1, #2, #3 matching in-game boxes!)
                for (row_i, c) in unveil.choices.iter().take(3).enumerate() {
                    let box_num = if c.box_index > 0 { c.box_index } else { row_i + 1 };
                    let rrect = D2D_RECT_F {
                        left: rect.left + pad,
                        top: cur_y,
                        right: rect.right - pad,
                        bottom: cur_y + row_h,
                    };
                    if c.is_best {
                        let (bg, brd) = if unveil.recommend_reroll {
                            ("#1f1a10", "#c8aa6e")
                        } else {
                            ("#10261d", "#34d399")
                        };
                        self.dynamic_brush.SetColor(&parse_hex_color(bg, 0.96));
                        self.d2d_ctx.FillRectangle(&rrect, &self.dynamic_brush);
                        self.dynamic_brush.SetColor(&parse_hex_color(brd, 0.94));
                        self.d2d_ctx
                            .DrawRectangle(&rrect, &self.dynamic_brush, 1.4 * s, None);
                    } else {
                        self.dynamic_brush.SetColor(&parse_hex_color("#121116", 0.92));
                        self.d2d_ctx.FillRectangle(&rrect, &self.dynamic_brush);
                        self.dynamic_brush.SetColor(&parse_hex_color("#3a3228", 0.78));
                        self.d2d_ctx
                            .DrawRectangle(&rrect, &self.dynamic_brush, 0.9 * s, None);
                    }

                    // Box number `#1` / `#2` / `#3`
                    let mut lx = rrect.left + 8.0 * s;
                    let idx_s = format!("#{box_num}");
                    let idx_w: Vec<u16> = idx_s.encode_utf16().collect();
                    let idx_col = if c.is_best { "#f0d394" } else { "#7d7466" };
                    self.dynamic_brush.SetColor(&parse_hex_color(idx_col, 1.0));
                    self.d2d_ctx.DrawText(
                        &idx_w,
                        &self.fmt_card_stat,
                        &D2D_RECT_F {
                            left: lx,
                            top: rrect.top + 11.0 * s,
                            right: lx + 26.0 * s,
                            bottom: rrect.bottom - 4.0 * s,
                        },
                        &self.dynamic_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        Default::default(),
                    );
                    lx += 26.0 * s;

                    // Tier Pill (`T1`, `T2`, ..., `T9`, `D`, `F`)
                    if !c.tier_label.is_empty() {
                        let pill_w = 28.0 * s;
                        let pill_h = 20.0 * s;
                        let py = rrect.top + (row_h - pill_h) * 0.5;
                        let pill_rect = D2D_RECT_F {
                            left: lx,
                            top: py,
                            right: lx + pill_w,
                            bottom: py + pill_h,
                        };
                        let (p_bg, p_brd, p_fg) = match c.tier_label.as_str() {
                            "T1" => ("#153324", "#34d399", "#6ef2ba"),
                            "T2" | "T3" => ("#132638", "#60a5fa", "#93c5fd"),
                            "D" => ("#122e24", "#5ce8ab", "#7de2a3"),
                            "F" => ("#301818", "#f87171", "#fca5a5"),
                            _ => ("#1e1c22", "#574f44", "#a89f91"),
                        };
                        self.dynamic_brush.SetColor(&parse_hex_color(p_bg, 0.96));
                        self.d2d_ctx.FillRectangle(&pill_rect, &self.dynamic_brush);
                        self.dynamic_brush.SetColor(&parse_hex_color(p_brd, 0.90));
                        self.d2d_ctx
                            .DrawRectangle(&pill_rect, &self.dynamic_brush, 1.0 * s, None);
                        let tw: Vec<u16> = c.tier_label.encode_utf16().collect();
                        self.dynamic_brush.SetColor(&parse_hex_color(p_fg, 1.0));
                        self.d2d_ctx.DrawText(
                            &tw,
                            &self.fmt_card_meta,
                            &D2D_RECT_F {
                                left: pill_rect.left + 4.0 * s,
                                top: pill_rect.top + 2.0 * s,
                                right: pill_rect.right - 2.0 * s,
                                bottom: pill_rect.bottom,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                        lx += pill_w + 7.0 * s;
                    }

                    // Clean mod text (renders 2-line hybrids AND long single-line mods across 2
                    // compact lines so verbose mods like "40% increased Energy Shield from Equipped
                    // Body Armour" never clip mid-word!)
                    let mod_right = rrect.right - 134.0 * s;
                    let mod_col = if c.is_best { "#f7f3e8" } else { "#a9a091" };
                    let explicit_lines: Vec<&str> = c.mod_text.lines().collect();
                    let (line1, line2): (String, Option<String>) = if explicit_lines.len() >= 2 {
                        (explicit_lines[0].to_string(), Some(explicit_lines[1].to_string()))
                    } else if c.mod_text.chars().count() > 34 {
                        split_unveil_mod_two_lines(&c.mod_text, 34)
                    } else {
                        (c.mod_text.clone(), None)
                    };
                    if let Some(l2) = line2 {
                        let l1_w: Vec<u16> = line1.encode_utf16().collect();
                        let l2_w: Vec<u16> = l2.encode_utf16().collect();
                        self.dynamic_brush.SetColor(&parse_hex_color(mod_col, 1.0));
                        self.d2d_ctx.DrawText(
                            &l1_w,
                            &self.fmt_card_note,
                            &D2D_RECT_F {
                                left: lx,
                                top: rrect.top + 4.0 * s,
                                right: mod_right,
                                bottom: rrect.top + 23.0 * s,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                        self.d2d_ctx.DrawText(
                            &l2_w,
                            &self.fmt_card_note,
                            &D2D_RECT_F {
                                left: lx,
                                top: rrect.top + 23.0 * s,
                                right: mod_right,
                                bottom: rrect.bottom - 3.0 * s,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                    } else {
                        let mod_w: Vec<u16> = line1.encode_utf16().collect();
                        self.dynamic_brush.SetColor(&parse_hex_color(mod_col, 1.0));
                        self.d2d_ctx.DrawText(
                            &mod_w,
                            &self.fmt_card_note,
                            &D2D_RECT_F {
                                left: lx,
                                top: rrect.top + 12.0 * s,
                                right: mod_right,
                                bottom: rrect.bottom - 4.0 * s,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                    }

                    // Right value column: Primary value + delta (and MDP EV subtitle if crafting adds value!)
                    let rhs_top = if c.is_best {
                        format!("★ {} ({})", c.list_price, c.delta_label)
                    } else {
                        format!("{} ({})", c.list_price, c.delta_label)
                    };
                    let rhs_col = if c.is_best {
                        if unveil.recommend_reroll {
                            "#f0d394"
                        } else {
                            "#5ce8ab"
                        }
                    } else {
                        "#8f8576"
                    };
                    let has_mdp_upside = c.mdp_ev_div > c.sell_div + 0.05;
                    let rhs_w: Vec<u16> = rhs_top.encode_utf16().collect();
                    self.dynamic_brush.SetColor(&parse_hex_color(rhs_col, 1.0));
                    self.d2d_ctx.DrawText(
                        &rhs_w,
                        &self.fmt_card_meta,
                        &D2D_RECT_F {
                            left: rrect.right - 130.0 * s,
                            top: rrect.top + (if has_mdp_upside { 6.0 } else { 13.0 }) * s,
                            right: rrect.right - 8.0 * s,
                            bottom: rrect.top + (if has_mdp_upside { 24.0 } else { row_h - 4.0 }) * s,
                        },
                        &self.dynamic_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        Default::default(),
                    );
                    if has_mdp_upside {
                        let mdp_s = format!("MDP {:.2}d", c.mdp_ev_div);
                        let mdp_w: Vec<u16> = mdp_s.encode_utf16().collect();
                        self.dynamic_brush.SetColor(&parse_hex_color("#6be4ff", 0.92));
                        self.d2d_ctx.DrawText(
                            &mdp_w,
                            &self.fmt_card_meta,
                            &D2D_RECT_F {
                                left: rrect.right - 130.0 * s,
                                top: rrect.top + 24.0 * s,
                                right: rrect.right - 8.0 * s,
                                bottom: rrect.bottom - 3.0 * s,
                            },
                            &self.dynamic_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            Default::default(),
                        );
                    }

                    cur_y += row_h + 6.0 * s;
                }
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

    unsafe fn draw_outlined_text(
        ctx: &ID2D1DeviceContext,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: &D2D_RECT_F,
        fg: &ID2D1SolidColorBrush,
        outline: &ID2D1SolidColorBrush,
    ) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        for (dx, dy) in [
            (-1.0f32, -1.0f32),
            (0.0, -1.0),
            (1.0, -1.0),
            (-1.0, 0.0),
            (1.0, 0.0),
            (-1.0, 1.0),
            (0.0, 1.0),
            (1.0, 1.0),
        ] {
            let r = D2D_RECT_F {
                left: rect.left + dx,
                top: rect.top + dy,
                right: rect.right + dx,
                bottom: rect.bottom + dy,
            };
            unsafe {
                ctx.DrawText(&wide, fmt, &r, outline, Default::default(), Default::default());
            }
        }
        unsafe {
            ctx.DrawText(&wide, fmt, rect, fg, Default::default(), Default::default());
        }
    }

    unsafe fn load_trimmed_d2d_bitmap(
        ctx: &ID2D1DeviceContext,
        path: &Path,
    ) -> anyhow::Result<ID2D1Bitmap1> {
        let (bgra, _) = imread_bgra(path)?;
        // Trim transparent border so the Divine Orb fills the micro-icon cleanly
        let mut min_x = bgra.width;
        let mut min_y = bgra.height;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        for y in 0..bgra.height {
            for x in 0..bgra.width {
                if bgra.get(x, y)[3] > 20 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        anyhow::ensure!(max_x >= min_x && max_y >= min_y, "empty icon");
        let w = max_x - min_x + 1;
        let h = max_y - min_y + 1;
        let mut premul = Vec::with_capacity(w * h * 4);
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                let p = bgra.get(x, y);
                let a = p[3] as f32 / 255.0;
                premul.push((p[0] as f32 * a).round() as u8);
                premul.push((p[1] as f32 * a).round() as u8);
                premul.push((p[2] as f32 * a).round() as u8);
                premul.push(p[3]);
            }
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            ..Default::default()
        };
        let bmp = unsafe {
            ctx.CreateBitmap(
                D2D_SIZE_U {
                    width: w as u32,
                    height: h as u32,
                },
                Some(premul.as_ptr() as *const _),
                (w * 4) as u32,
                &props,
            )?
        };
        Ok(bmp)
    }

    const HUD_SURFACE_STALE_SECS: u64 = 21_600;

    /// Resolve the concise subline text and hex color displayed under the HUD action title.
    /// Prioritizes muted amber styling when a craft was demoted below `min_craft_net_div`.
    pub fn resolve_hud_craft_subline(
        ch: &poe2_core::models::HudCraftCard,
        is_normal: bool,
        is_magic: bool,
        has_mod_map: bool,
    ) -> (Option<String>, &'static str) {
        let is_min_net_skipped = ch
            .min_net_note
            .as_deref()
            .is_some_and(|n| !n.trim().is_empty());
        if is_min_net_skipped {
            let sub = ch
                .move_subline
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or(ch.min_net_note.as_deref())
                .map(sanitize_hud_single_line);
            return (sub, "#e6a84c");
        }
        if let Some(ref echo) = ch.echo_callout
            && !echo.trim().is_empty()
        {
            let col = if ch.echo_recommended == Some(true) {
                "#5ce8ab"
            } else {
                "#f0b94a"
            };
            (Some(echo.clone()), col)
        } else if let Some(ref sub) = ch.move_subline
            && !sub.trim().is_empty()
        {
            (Some(sub.clone()), "#f0c76e")
        } else if is_normal {
            (Some("NORMAL BASE · TRANSMUTE / ALCH".to_string()), "#8fd0e6")
        } else if is_magic && !has_mod_map {
            (Some("MAGIC · AUG / REGAL / G.ESS".to_string()), "#88b8ff")
        } else {
            (None, "#c9bea9")
        }
    }

    /// Resolve the primary currency socket frame color on the Direct2D HUD card.
    /// Uses muted amber (`#d49b42`) — never emerald green — when below `min_craft_net_div`.
    pub fn resolve_hud_craft_socket_border(ch: &poe2_core::models::HudCraftCard) -> &'static str {
        if ch.lock_reason.is_some() {
            "#d94b4b"
        } else if ch
            .min_net_note
            .as_deref()
            .is_some_and(|n| !n.trim().is_empty())
        {
            "#d49b42"
        } else if ch.is_stop {
            if ch.vendor_for_gold {
                "#f0b94a"
            } else {
                "#68d89b"
            }
        } else {
            "#c8a156"
        }
    }

    /// Returns `true` only when the HUD valuation is backed by a fresh (`<= 6h`) Live Trade2
    /// surface with at least 1 matched comparable.
    pub fn is_hud_market_live_fresh(ch: &poe2_core::models::HudCraftCard) -> bool {
        ch.valuation_source == "LiveSurface"
            && ch.live_comps_count > 0
            && ch
                .surface_age_secs
                .is_none_or(|age| age <= HUD_SURFACE_STALE_SECS)
    }

    /// Format an honest, compact market confidence badge `(label, hex_color)` for the HUD header.
    /// NEVER says `5c` for comparables (avoids confusion with 5 Chaos) and NEVER renders green on
    /// stale (`>6h`) or estimate-only (`GbdtFallback` / 0 live comps) valuations.
    pub fn format_hud_market_badge(ch: &poe2_core::models::HudCraftCard) -> (String, &'static str) {
        if ch.valuation_source == "LiveSurface" {
            if let Some(age) = ch.surface_age_secs
                && age > HUD_SURFACE_STALE_SECS
            {
                let hrs = (age as f64 / 3600.0).round().max(6.0) as u64;
                return (format!("{hrs}h old"), "#ff7b7b");
            }
            if ch.live_comps_count == 0 {
                return ("Est. only".to_string(), "#f0b94a");
            }
            return (format!("{} live", ch.live_comps_count), "#34d399");
        }
        ("Est. only".to_string(), "#f0b94a")
    }

    /// Format the promoted top Hideout Snipe banner `(text, bg_hex, bdr_hex, txt_hex)`.
    /// Color-honest: only renders green for `BUY` when `is_hud_market_live_fresh(ch)` is `true`;
    /// stale or estimate-only cards render in neutral amber/slate so estimates never pose as
    /// guaranteed snipes.
    pub fn format_hud_snipe_banner(
        ch: &poe2_core::models::HudCraftCard,
    ) -> Option<(String, &'static str, &'static str, &'static str)> {
        let raw = ch.snipe_badge.as_deref()?.trim();
        if raw.is_empty() {
            return None;
        }
        let is_live_fresh = is_hud_market_live_fresh(ch);
        let tier = ch.snipe_tier.unwrap_or_else(|| {
            if raw.starts_with("BUY") {
                1
            } else if raw.starts_with("PASS") {
                -1
            } else {
                0
            }
        });
        let verdict = match tier {
            1 => "BUY",
            0 => "EVEN",
            _ => "PASS",
        };
        let ask_lbl: Option<String> = raw
            .split_once("(Ask ")
            .and_then(|(_, rest)| rest.strip_suffix(')'))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                ch.listed_ask_div.filter(|v| v.is_finite() && *v > 0.0).map(|v| {
                    if v >= 10.0 || (v - v.round()).abs() < 0.05 {
                        format!("{:.0}d", v)
                    } else {
                        format!("{:.1}d", v)
                    }
                })
            });
        let worth = if !ch.ev_str.trim().is_empty() {
            ch.ev_str.trim()
        } else {
            ch.list_price.trim()
        };
        let text = if let Some(ask) = ask_lbl
            && !worth.is_empty()
        {
            if is_live_fresh {
                format!("{verdict} · asks {ask}, worth {worth}")
            } else {
                format!("{verdict} · asks {ask}, est. {worth}")
            }
        } else {
            raw.to_string()
        };
        let (bg, bdr, txt) = match (tier, is_live_fresh) {
            (1, true) => ("#0c3322", "#3ee89b", "#9effd2"),
            (1, false) => ("#242118", "#c8a454", "#f0d694"),
            (0, true) => ("#33270d", "#e0a938", "#ffe08a"),
            (0, false) => ("#1e1d22", "#8a8070", "#cfc5b2"),
            (_, true) => ("#2b1316", "#b84b55", "#f29ca4"),
            (_, false) => ("#1e1a1e", "#8f6b70", "#d4b2b6"),
        };
        Some((text, bg, bdr, txt))
    }

    /// Format the single merged split stat strip `(ev_cell, sell_cell)` for active crafting moves.
    pub fn format_hud_split_strip(ch: &poe2_core::models::HudCraftCard) -> (String, String) {
        let has_cost = !ch.cost_str.is_empty() && ch.cost_str != "0c" && ch.cost_str != "0.0c";
        let ev_cell = if has_cost {
            format!("EV {} (-{})", ch.ev_str, ch.cost_str)
        } else {
            format!("EV {}", ch.ev_str)
        };
        let sell_cell = format!("Sell {}", ch.list_price);
        (ev_cell, sell_cell)
    }

    /// Format a subtle fast-sale caption (`Fast 24d`) on `Sell As-Is` cards ONLY when live comps
    /// supply a distinct lower floor price than `list_price` (never repeats `list_price`).
    pub fn format_hud_fast_sale_caption(ch: &poe2_core::models::HudCraftCard) -> Option<String> {
        if !ch.is_stop || ch.vendor_for_gold {
            return None;
        }
        let min_d = ch.live_comps_min_d?;
        if !min_d.is_finite() || min_d < 0.5 {
            return None;
        }
        let list_num_d = ch
            .list_price
            .trim()
            .strip_suffix('d')
            .and_then(|s| s.parse::<f64>().ok());
        if let Some(ld) = list_num_d
            && min_d >= ld - 0.05
        {
            return None;
        }
        let fast_str = if min_d >= 10.0 || (min_d - min_d.round()).abs() < 0.05 {
            format!("{:.0}d", min_d)
        } else {
            format!("{:.1}d", min_d)
        };
        if fast_str == ch.list_price.trim() {
            return None;
        }
        Some(format!("Fast {fast_str}"))
    }

    /// Parsed HIT/MISS odds sub-band with resilient delimiter parsing & `< 35%` high-variance check.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct HudHitMissParts {
        pub left: String,
        pub right: Option<String>,
        pub hit_pct: Option<u8>,
    }

    impl HudHitMissParts {
        pub fn is_high_variance(&self) -> bool {
            self.hit_pct.is_some_and(|p| p < 35)
        }
    }

    /// Collapse embedded newlines/control whitespace in single-line HUD mod labels so odd
    /// clipboard strings never misalign or clip mid-line in Direct2D.
    pub fn sanitize_hud_single_line(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        let mut prev_space = false;
        for ch in raw.chars() {
            if ch == '\r' || ch == '\n' || ch == '\t' {
                if !prev_space && !out.is_empty() {
                    out.push(' ');
                    prev_space = true;
                }
            } else if !ch.is_control() {
                prev_space = ch == ' ';
                out.push(ch);
            }
        }
        out.trim().to_string()
    }

    /// Parse a `hit_miss_line` cleanly regardless of whether it uses `·`, `|`, or no delimiter,
    /// extracting the leading hit percentage (`0..=100`) for `< 35%` amber high-variance tinting.
    pub fn parse_hud_hit_miss_parts(raw: &str) -> Option<HudHitMissParts> {
        let cleaned = sanitize_hud_single_line(raw);
        if cleaned.is_empty() {
            return None;
        }
        let (left_raw, right_opt) = if let Some((l, r)) = cleaned.split_once('·') {
            (l.trim(), Some(r.trim()))
        } else if let Some((l, r)) = cleaned.split_once('|') {
            (l.trim(), Some(r.trim()))
        } else {
            (cleaned.as_str(), None)
        };
        if left_raw.is_empty() {
            return None;
        }
        let hit_pct = left_raw.split('%').next().and_then(|prefix| {
            let num_str: String = prefix
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            let trimmed = num_str.trim_matches('.');
            if trimmed.is_empty() {
                None
            } else {
                trimmed
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .map(|v| v.round().clamp(0.0, 100.0) as u8)
            }
        });
        Some(HudHitMissParts {
            left: left_raw.to_string(),
            right: right_opt.filter(|r| !r.is_empty()).map(str::to_string),
            hit_pct,
        })
    }

    /// Compute a visually centered `(text_right_x, orb_left_x)` pair for the hero value + currency
    /// icon inside the left action pedestal, clamping cleanly for both short (`5d`) and wide
    /// (`+124.5d`) values.
    pub fn compute_centered_hero_x(
        col_left: f32,
        col_w: f32,
        text_chars: usize,
        has_orb: bool,
        s: f32,
    ) -> (f32, Option<f32>) {
        let horb_sz = 24.0 * s;
        let orb_gap = 5.0 * s;
        let est_text_w = ((text_chars.clamp(1, 10) as f32) * 12.2 * s).min(col_w - 46.0 * s);
        if has_orb {
            let group_w = est_text_w + orb_gap + horb_sz;
            let group_left = col_left + ((col_w - group_w) * 0.5).max(8.0 * s);
            let max_text_right = col_left + col_w - 8.0 * s - horb_sz - orb_gap;
            let text_right = (group_left + est_text_w).clamp(col_left + 44.0 * s, max_text_right);
            (text_right, Some(text_right + orb_gap))
        } else {
            let text_right = (col_left + (col_w + est_text_w) * 0.5)
                .clamp(col_left + 44.0 * s, col_left + col_w - 8.0 * s);
            (text_right, None)
        }
    }

    /// Pure rectangle geometry shared between Direct2D drawing and unit layout tests.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct HudRect {
        pub left: f32,
        pub top: f32,
        pub right: f32,
        pub bottom: f32,
    }

    impl HudRect {
        #[inline]
        pub fn width(self) -> f32 {
            self.right - self.left
        }

        #[inline]
        pub fn height(self) -> f32 {
            self.bottom - self.top
        }

        #[inline]
        fn to_d2d(self) -> D2D_RECT_F {
            D2D_RECT_F {
                left: self.left,
                top: self.top,
                right: self.right,
                bottom: self.bottom,
            }
        }
    }

    /// Resolved side-by-side Omen + Primary socket pedestal geometry inside the left HUD column.
    #[derive(Debug, Clone, PartialEq)]
    pub struct HudPedestalLayout {
        pub omen_sockets: Vec<HudRect>,
        pub omen_icons: Vec<HudRect>,
        pub plus_rects: Vec<HudRect>,
        pub primary_socket: HudRect,
        pub primary_icon: HudRect,
        pub omen_badge_rect: Option<HudRect>,
        pub total_height: f32,
    }

    /// Format a crisp, unmistakable Omen short-name badge for 1 or 2 omens
    /// (e.g. `["Omen of Sinistral Necromancy"]` -> `Some("+ SINISTRAL NECRO")`).
    pub fn format_hud_omen_short_badge(omen_names: &[&str]) -> Option<String> {
        if omen_names.is_empty() {
            return None;
        }
        let shorten = |raw: &str| -> String {
            let low = raw.trim().to_ascii_lowercase();
            match low.as_str() {
                "omen of sinistral necromancy" => "SINISTRAL NECRO".to_string(),
                "omen of dextral necromancy" => "DEXTRAL NECRO".to_string(),
                "omen of sinistral crystallisation" => "SINISTRAL CRYST".to_string(),
                "omen of dextral crystallisation" => "DEXTRAL CRYST".to_string(),
                "omen of sinistral exaltation" => "SINISTRAL EXALT".to_string(),
                "omen of dextral exaltation" => "DEXTRAL EXALT".to_string(),
                "omen of greater exaltation" => "GREATER EXALT".to_string(),
                "omen of catalysing exaltation" => "CATALYSING".to_string(),
                "omen of sinistral erasure" => "SINISTRAL ERASURE".to_string(),
                "omen of dextral erasure" => "DEXTRAL ERASURE".to_string(),
                "omen of sinistral annulment" => "SINISTRAL ANNUL".to_string(),
                "omen of dextral annulment" => "DEXTRAL ANNUL".to_string(),
                "omen of abyssal echoes" => "ABYSSAL ECHOES".to_string(),
                "omen of whittling" => "WHITTLING".to_string(),
                "omen of light" => "OMEN OF LIGHT".to_string(),
                "omen of the sovereign" => "ULAMAN".to_string(),
                "omen of the liege" => "AMANAMU".to_string(),
                "omen of the blackblooded" => "KURGAL".to_string(),
                _ => raw
                    .trim()
                    .replace("Omen of the ", "")
                    .replace("Omen of ", "")
                    .to_ascii_uppercase(),
            }
        };
        let parts: Vec<String> = omen_names
            .iter()
            .take(2)
            .map(|n| shorten(n))
            .filter(|s| !s.is_empty())
            .collect();
        if parts.is_empty() {
            None
        } else if parts.len() == 1 {
            Some(format!("+ {}", parts[0]))
        } else {
            Some(format!("+ {}", parts.join(" + ")))
        }
    }

    /// Card-aware Omen short badge: enriches `Omen of Catalysing Exaltation` with the exact
    /// Catalyst short name from `ch.move_subline` or `ch.move_name` (e.g. `+ CATALYSING · 20× FLESH`).
    pub fn format_hud_omen_short_badge_for_card(
        ch: &poe2_core::models::HudCraftCard,
        omen_names: &[&str],
    ) -> Option<String> {
        let base = format_hud_omen_short_badge(omen_names)?;
        let has_catalysing = omen_names
            .iter()
            .any(|n| n.trim().eq_ignore_ascii_case("omen of catalysing exaltation"));
        if !has_catalysing {
            return Some(base);
        }
        let cat_short = extract_hud_catalyst_short_name(ch)?;
        Some(base.replace(
            "CATALYSING",
            &format!("CATALYSING · 20× {}", cat_short.to_ascii_uppercase()),
        ))
    }

    fn extract_hud_catalyst_short_name(ch: &poe2_core::models::HudCraftCard) -> Option<String> {
        if let Some(sub) = ch.move_subline.as_deref() {
            for marker in ["20× ", "20x ", "20X "] {
                if let Some((_, rest)) = sub.split_once(marker) {
                    let head = rest.split("->").next().unwrap_or(rest).trim();
                    let short = head
                        .strip_suffix(" Catalyst")
                        .or_else(|| head.strip_suffix(" catalyst"))
                        .unwrap_or(head)
                        .trim();
                    if !short.is_empty() {
                        return Some(short.to_string());
                    }
                }
            }
        }
        let mv = ch.move_name.trim();
        let low = mv.to_ascii_lowercase();
        if let Some(pos) = low.find(" catalysing") {
            let prefix = mv[..pos].trim();
            if !prefix.is_empty() {
                return Some(prefix.to_string());
            }
        }
        if let Some((_, after)) = mv.split_once('(')
            && let Some((inside, _)) = after.split_once(')')
        {
            let short = inside
                .trim()
                .strip_suffix(" Catalyst")
                .or_else(|| inside.trim().strip_suffix(" catalyst"))
                .unwrap_or(inside.trim())
                .trim();
            if !short.is_empty() {
                return Some(short.to_string());
            }
        }
        None
    }

    /// Compute the left-column hero pedestal geometry for 0, 1, or 2 stacked Omens paired with
    /// a primary currency/bone/essence icon:
    /// - `0` Omens: single `64px` socket (`50px` icon) centered.
    /// - `1` Omen: side-by-side dual pedestal — `54px` Omen socket (`42px` icon, `>= 34px`) + `+`
    ///   + `60px` primary socket (`48px` icon), plus optional `+ OMEN` pill underneath.
    /// - `2` Omens: side-by-side triple pedestal — two `46px` Omen sockets (`36px` icons, `>= 30px`)
    ///   + two `+` connectors + `50px` primary socket (`38px` icon), strictly inside `left_w`.
    pub fn compute_hud_pedestal_layout(
        col_left: f32,
        col_w: f32,
        top_y: f32,
        omen_count: usize,
        has_omen_badge: bool,
        s: f32,
    ) -> HudPedestalLayout {
        let clamped_omens = omen_count.min(2);
        let mk_icon = |sock: HudRect, isz: f32| -> HudRect {
            let px = (sock.width() - isz) * 0.5;
            let py = (sock.height() - isz) * 0.5;
            HudRect {
                left: sock.left + px,
                top: sock.top + py,
                right: sock.left + px + isz,
                bottom: sock.top + py + isz,
            }
        };

        let mut omen_sockets = Vec::with_capacity(clamped_omens);
        let mut omen_icons = Vec::with_capacity(clamped_omens);
        let mut plus_rects = Vec::with_capacity(clamped_omens);

        let (primary_socket, primary_icon, row_h) = match clamped_omens {
            0 => {
                let sock_sz = 64.0 * s;
                let icon_sz = 50.0 * s;
                let sx = col_left + (col_w - sock_sz) * 0.5;
                let ps = HudRect {
                    left: sx,
                    top: top_y,
                    right: sx + sock_sz,
                    bottom: top_y + sock_sz,
                };
                (ps, mk_icon(ps, icon_sz), sock_sz)
            }
            1 => {
                let osock_sz = 54.0 * s;
                let oicon_sz = 42.0 * s;
                let plus_w = 18.0 * s;
                let psock_sz = 60.0 * s;
                let picon_sz = 48.0 * s;
                let total_w = osock_sz + plus_w + psock_sz;
                let start_x = col_left + ((col_w - total_w) * 0.5).max(8.0 * s);
                let oy = top_y + (psock_sz - osock_sz) * 0.5;
                let os = HudRect {
                    left: start_x,
                    top: oy,
                    right: start_x + osock_sz,
                    bottom: oy + osock_sz,
                };
                omen_sockets.push(os);
                omen_icons.push(mk_icon(os, oicon_sz));

                let px0 = os.right;
                plus_rects.push(HudRect {
                    left: px0,
                    top: top_y,
                    right: px0 + plus_w,
                    bottom: top_y + psock_sz,
                });

                let ps_x = px0 + plus_w;
                let ps = HudRect {
                    left: ps_x,
                    top: top_y,
                    right: ps_x + psock_sz,
                    bottom: top_y + psock_sz,
                };
                (ps, mk_icon(ps, picon_sz), psock_sz)
            }
            _ => {
                let osock_sz = 46.0 * s;
                let oicon_sz = 36.0 * s;
                let plus_w = 13.0 * s;
                let psock_sz = 50.0 * s;
                let picon_sz = 38.0 * s;
                let total_w = osock_sz * 2.0 + plus_w * 2.0 + psock_sz;
                let start_x = col_left + ((col_w - total_w) * 0.5).max(8.0 * s);
                let oy = top_y + (psock_sz - osock_sz) * 0.5;

                let mut x = start_x;
                for _ in 0..2 {
                    let os = HudRect {
                        left: x,
                        top: oy,
                        right: x + osock_sz,
                        bottom: oy + osock_sz,
                    };
                    omen_sockets.push(os);
                    omen_icons.push(mk_icon(os, oicon_sz));
                    x += osock_sz;
                    plus_rects.push(HudRect {
                        left: x,
                        top: top_y,
                        right: x + plus_w,
                        bottom: top_y + psock_sz,
                    });
                    x += plus_w;
                }
                let ps = HudRect {
                    left: x,
                    top: top_y,
                    right: x + psock_sz,
                    bottom: top_y + psock_sz,
                };
                (ps, mk_icon(ps, picon_sz), psock_sz)
            }
        };

        let (omen_badge_rect, total_height) = if clamped_omens > 0 && has_omen_badge {
            let badge_h = 17.0 * s;
            let badge_top = top_y + row_h + 4.0 * s;
            (
                Some(HudRect {
                    left: col_left + 10.0 * s,
                    top: badge_top,
                    right: col_left + col_w - 10.0 * s,
                    bottom: badge_top + badge_h,
                }),
                row_h + 4.0 * s + badge_h,
            )
        } else {
            (None, row_h)
        };

        HudPedestalLayout {
            omen_sockets,
            omen_icons,
            plus_rects,
            primary_socket,
            primary_icon,
            omen_badge_rect,
            total_height,
        }
    }

    /// Suppress the `HIT / MISS` strip on `Sell As-Is`, locked, or deterministic moves.
    pub fn should_show_hud_hit_miss(ch: &poe2_core::models::HudCraftCard) -> bool {
        if ch.is_stop || ch.lock_reason.is_some() {
            return false;
        }
        let Some(raw) = ch.hit_miss_line.as_deref() else {
            return false;
        };
        let t = raw.trim();
        if t.is_empty() || (!t.contains('·') && !t.contains('|')) {
            return false;
        }
        if t.starts_with("100%") || t.contains("0% MISS") || t.contains("0% FLOOR") {
            return false;
        }
        true
    }

    /// Split a long single-line unveiled mod string cleanly at a word boundary into at most
    /// 2 lines so verbose mods like `"40% increased Energy Shield from Equipped Body Armour"`
    /// render fully inside the 2-line Direct2D unveil row without clipping mid-word.
    fn split_unveil_mod_two_lines(text: &str, max_first_line: usize) -> (String, Option<String>) {
        let trimmed = text.trim();
        if trimmed.chars().count() <= max_first_line {
            return (trimmed.to_string(), None);
        }
        let mut split_byte = None;
        let mut char_count = 0usize;
        for (byte_idx, ch) in trimmed.char_indices() {
            if ch.is_whitespace() && char_count <= max_first_line && char_count >= 12 {
                split_byte = Some(byte_idx);
            }
            char_count += 1;
            if char_count > max_first_line && split_byte.is_some() {
                break;
            }
        }
        if let Some(idx) = split_byte {
            let l1 = trimmed[..idx].trim_end().to_string();
            let l2 = trimmed[idx..].trim_start().to_string();
            if !l1.is_empty() && !l2.is_empty() {
                return (l1, Some(l2));
            }
        }
        (trimmed.to_string(), None)
    }

    fn parse_hex_color(hex: &str, alpha: f32) -> D2D1_COLOR_F {
        let h = hex.trim().trim_start_matches('#');
        if h.len() == 6
            && h.is_ascii()
            && let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&h[0..2], 16),
                u8::from_str_radix(&h[2..4], 16),
                u8::from_str_radix(&h[4..6], 16),
            )
        {
            return D2D1_COLOR_F {
                r: r as f32 / 255.0,
                g: g as f32 / 255.0,
                b: b as f32 / 255.0,
                a: alpha,
            };
        }
        D2D1_COLOR_F {
            r: 0.70,
            g: 0.70,
            b: 0.74,
            a: alpha,
        }
    }

    #[allow(dead_code)]
    fn _keep_pcwstr(_: PCWSTR) {}

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::UI::WindowsAndMessaging::{SW_MINIMIZE, SendMessageW};

        #[test]
        fn format_hud_market_badge_never_green_on_stale_or_gbdt() {
            let base: poe2_core::models::HudCraftCard = serde_json::from_value(serde_json::json!({
                "item_name": "Test",
                "base_type": "Sekhema Sandals",
                "slot_key": "Boots (INT)",
                "p_filled": 3, "p_max": 3, "s_filled": 2, "s_max": 3,
                "comp_confidence": "HIGH", "local_k_comps": 20,
                "move_name": "Exalt", "net_str": "+2d", "net_is_div": true, "net_positive": true,
                "ev_str": "12d", "ev_is_div": true, "cost_str": "1c", "cost_is_div": false,
                "list_price": "10d", "list_is_div": true, "is_stop": false, "vendor_for_gold": false
            }))
            .unwrap();

            // Fresh Live Surface with matches -> GREEN and says `5 live`, NEVER `5c`
            let mut fresh = base.clone();
            fresh.valuation_source = "LiveSurface".into();
            fresh.surface_age_secs = Some(600);
            fresh.live_comps_count = 5;
            fresh.live_comps_min_d = Some(8.0);
            fresh.live_comps_max_d = Some(15.0);
            let (lbl, col) = format_hud_market_badge(&fresh);
            assert_eq!(lbl, "5 live");
            assert!(!lbl.contains("5c"), "must never confuse comps with chaos: {lbl}");
            assert_eq!(col, "#34d399");
            assert!(is_hud_market_live_fresh(&fresh));

            // Live Surface with 0 matches -> AMBER `Est. only`
            let mut extrap = fresh.clone();
            extrap.live_comps_count = 0;
            let (lbl, col) = format_hud_market_badge(&extrap);
            assert_eq!(lbl, "Est. only");
            assert_eq!(col, "#f0b94a");
            assert!(!is_hud_market_live_fresh(&extrap));

            // Stale Live Surface (>6h) -> RED/AMBER `7h old` (never green, never `5c`)
            let mut stale = fresh.clone();
            stale.surface_age_secs = Some(25_200);
            let (lbl, col) = format_hud_market_badge(&stale);
            assert_eq!(lbl, "7h old");
            assert!(!lbl.contains("5c"));
            assert_ne!(col, "#34d399");
            assert!(!is_hud_market_live_fresh(&stale));

            // GBDT fallback -> AMBER `Est. only` (never green)
            let mut gbdt = base;
            gbdt.valuation_source = "GbdtFallback".into();
            let (lbl, col) = format_hud_market_badge(&gbdt);
            assert_eq!(lbl, "Est. only");
            assert_ne!(col, "#34d399");
            assert!(!is_hud_market_live_fresh(&gbdt));
        }

        #[test]
        fn snipe_banner_color_honesty_and_strip_helpers() {
            let mut card: poe2_core::models::HudCraftCard = serde_json::from_value(serde_json::json!({
                "item_name": "Woe Stride",
                "base_type": "Sekhema Sandals",
                "slot_key": "Boots (INT)",
                "p_filled": 3, "p_max": 3, "s_filled": 2, "s_max": 3,
                "comp_confidence": "HIGH", "local_k_comps": 12,
                "move_name": "Exalt", "net_str": "+15.7d", "net_is_div": true, "net_positive": true,
                "ev_str": "24.7d", "ev_is_div": true, "cost_str": "18c", "cost_is_div": false,
                "list_price": "9.0d", "list_is_div": true, "is_stop": false, "vendor_for_gold": false,
                "valuation_source": "LiveSurface", "surface_age_secs": 300, "live_comps_count": 6,
                "snipe_badge": "BUY +19.7d (Ask 5d)", "snipe_tier": 1,
                "hit_miss_line": "52% HIT -> 40d · 48% MISS -> 10d"
            }))
            .unwrap();

            // Live fresh BUY -> green banner with readable asks/worth copy
            let (txt, bg, bdr, _) = format_hud_snipe_banner(&card).expect("live buy banner");
            assert_eq!(txt, "BUY · asks 5d, worth 24.7d");
            assert_eq!(bg, "#0c3322");
            assert_eq!(bdr, "#3ee89b");

            // Stale or GBDT BUY -> NEVER green, honestly labeled `est.`
            let mut est_card = card.clone();
            est_card.valuation_source = "GbdtFallback".into();
            let (txt, bg, bdr, _) = format_hud_snipe_banner(&est_card).expect("est buy banner");
            assert_eq!(txt, "BUY · asks 5d, est. 24.7d");
            assert_ne!(bg, "#0c3322");
            assert_ne!(bdr, "#3ee89b");

            // Split stat strip merges EV (-cost) and Sell price
            let (ev_cell, sell_cell) = format_hud_split_strip(&card);
            assert_eq!(ev_cell, "EV 24.7d (-18c)");
            assert_eq!(sell_cell, "Sell 9.0d");

            // Probabilistic gamble shows HIT/MISS; deterministic / Sell As-Is suppresses it
            assert!(should_show_hud_hit_miss(&card));
            card.hit_miss_line = Some("100% HIT -> 24d · 0% MISS -> 24d".into());
            assert!(!should_show_hud_hit_miss(&card));
            card.hit_miss_line = Some("52% HIT -> 40d · 48% MISS -> 10d".into());
            card.is_stop = true;
            card.list_price = "28d".into();
            card.live_comps_min_d = Some(24.0);
            assert!(!should_show_hud_hit_miss(&card));
            assert_eq!(format_hud_fast_sale_caption(&card).as_deref(), Some("Fast 24d"));

            // Never repeats list_price when fast floor equals list_price
            card.live_comps_min_d = Some(28.0);
            assert_eq!(format_hud_fast_sale_caption(&card), None);

            // Below min_craft_net_div: crisp amber subline, non-green socket border
            card.min_net_note = Some("Best craft +0.15d < 1.0d min (2x Incurable Hide)".into());
            card.move_subline = Some("Best craft +0.15d < 1.0d min".into());
            let (sub, col) = resolve_hud_craft_subline(&card, false, false, true);
            assert_eq!(sub.as_deref(), Some("Best craft +0.15d < 1.0d min"));
            assert_eq!(col, "#e6a84c");
            assert_eq!(resolve_hud_craft_socket_border(&card), "#d49b42");
        }

        #[test]
        fn hud_hit_miss_parser_handles_delimiters_high_variance_and_hero_centering() {
            let p_hi = parse_hud_hit_miss_parts("24% HIT -> 18d · 76% MISS -> 2.1d")
                .expect("high variance parse");
            assert_eq!(p_hi.hit_pct, Some(24));
            assert!(p_hi.is_high_variance(), "< 35% must flag high variance amber");
            assert_eq!(p_hi.left, "24% HIT -> 18d");
            assert_eq!(p_hi.right.as_deref(), Some("76% MISS -> 2.1d"));

            let p_safe = parse_hud_hit_miss_parts("67% HIT -> 14.7d | 33% MISS -> 4.2d")
                .expect("pipe delimiter parse");
            assert_eq!(p_safe.hit_pct, Some(67));
            assert!(!p_safe.is_high_variance());
            assert_eq!(p_safe.right.as_deref(), Some("33% MISS -> 4.2d"));

            // Fix 10: decimal percentage ("67.8% HIT") must parse as 68%, NEVER 8%
            let p_dec = parse_hud_hit_miss_parts("67.8% HIT -> 14.7d · 32.2% MISS -> 4.2d")
                .expect("decimal percentage parse");
            assert_eq!(p_dec.hit_pct, Some(68));
            assert!(!p_dec.is_high_variance());

            let p_dec_low = parse_hud_hit_miss_parts("24.4% HIT -> 18d · 75.6% MISS -> 2.1d")
                .expect("low decimal percentage parse");
            assert_eq!(p_dec_low.hit_pct, Some(24));
            assert!(p_dec_low.is_high_variance());

            let p_single = parse_hud_hit_miss_parts("Hit 18%\nlong shot")
                .expect("single-line resilient fallback");
            assert_eq!(p_single.hit_pct, Some(18));
            assert!(p_single.is_high_variance());
            assert!(p_single.right.is_none());
            assert!(!p_single.left.contains('\n'));

            // Short and wide hero values both stay strictly inside [col_left + 8, col_left + col_w - 8]
            let (tr_short, orb_short) = compute_centered_hero_x(100.0, 224.0, 2, true, 1.0);
            let (tr_wide, orb_wide) = compute_centered_hero_x(100.0, 224.0, 7, true, 1.0);
            assert!(tr_short < tr_wide, "wider hero text should shift right edge cleanly");
            assert!(orb_short.unwrap() + 24.0 <= 316.0);
            assert!(orb_wide.unwrap() + 24.0 <= 316.0);
        }

        #[test]
        fn hud_pedestal_layout_enlarges_omens_without_overlap_or_clipping() {
            let rects_overlap = |a: HudRect, b: HudRect| -> bool {
                a.left < b.right - 1e-3
                    && a.right > b.left + 1e-3
                    && a.top < b.bottom - 1e-3
                    && a.bottom > b.top + 1e-3
            };

            let col_left = 100.0f32;
            let left_w = 224.0f32;
            let top_y = 60.0f32;

            // 1. Single Omen + Primary (e.g. Omen of Sinistral Necromancy + Ancient Rib)
            for s in [0.75f32, 1.0, 1.5, 2.0] {
                let lay = compute_hud_pedestal_layout(
                    col_left,
                    left_w * s,
                    top_y,
                    1,
                    true,
                    s,
                );
                assert_eq!(lay.omen_sockets.len(), 1);
                assert_eq!(lay.omen_icons.len(), 1);
                assert_eq!(lay.plus_rects.len(), 1);
                assert!(
                    lay.omen_icons[0].width() >= 34.0 * s - 1e-3,
                    "single-omen icon must be >= 34px*s (got {})",
                    lay.omen_icons[0].width()
                );
                assert!(
                    lay.primary_icon.width() >= 44.0 * s - 1e-3,
                    "primary icon must be >= 44px*s (got {})",
                    lay.primary_icon.width()
                );
                // Strictly inside left pedestal bounds (no overlap with right mod column)
                assert!(lay.omen_sockets[0].left >= col_left + 8.0 * s - 1e-3);
                assert!(lay.primary_socket.right <= col_left + left_w * s - 8.0 * s + 1e-3);
                // Zero overlap between omen socket, '+', and primary socket
                assert!(!rects_overlap(lay.omen_sockets[0], lay.plus_rects[0]));
                assert!(!rects_overlap(lay.plus_rects[0], lay.primary_socket));
                assert!(!rects_overlap(lay.omen_sockets[0], lay.primary_socket));
                let badge = lay.omen_badge_rect.expect("single-omen badge rect");
                assert!(badge.top >= lay.primary_socket.bottom + 3.0 * s - 1e-3);
                assert!(badge.left >= col_left + 8.0 * s - 1e-3);
                assert!(badge.right <= col_left + left_w * s - 8.0 * s + 1e-3);
                assert!((badge.bottom - top_y - lay.total_height).abs() < 1e-2);
            }

            // 2. Two stacked Omens + Primary (e.g. Whittling + Sinistral Erasure + Chaos Orb)
            let lay2 = compute_hud_pedestal_layout(col_left, left_w, top_y, 2, true, 1.0);
            assert_eq!(lay2.omen_sockets.len(), 2);
            assert_eq!(lay2.omen_icons.len(), 2);
            assert_eq!(lay2.plus_rects.len(), 2);
            for (i, &ic) in lay2.omen_icons.iter().enumerate() {
                assert!(
                    ic.width() >= 30.0 - 1e-3 && ic.height() >= 30.0 - 1e-3,
                    "stacked omen #{i} icon must be >= 30px at s=1.0 (got {}x{})",
                    ic.width(),
                    ic.height()
                );
            }
            assert!(lay2.omen_sockets[0].left >= col_left + 8.0 - 1e-3);
            assert!(lay2.primary_socket.right <= col_left + left_w - 8.0 + 1e-3);
            assert!(!rects_overlap(lay2.omen_sockets[0], lay2.omen_sockets[1]));
            assert!(!rects_overlap(lay2.omen_sockets[0], lay2.plus_rects[0]));
            assert!(!rects_overlap(lay2.plus_rects[0], lay2.omen_sockets[1]));
            assert!(!rects_overlap(lay2.omen_sockets[1], lay2.plus_rects[1]));
            assert!(!rects_overlap(lay2.plus_rects[1], lay2.primary_socket));

            // 3. Omen short-name badge formatting
            assert_eq!(
                format_hud_omen_short_badge(&["Omen of Sinistral Necromancy"]).as_deref(),
                Some("+ SINISTRAL NECRO")
            );
            assert_eq!(
                format_hud_omen_short_badge(&["Omen of Abyssal Echoes"]).as_deref(),
                Some("+ ABYSSAL ECHOES")
            );
            assert_eq!(
                format_hud_omen_short_badge(&[
                    "Omen of Whittling",
                    "Omen of Sinistral Erasure",
                ])
                .as_deref(),
                Some("+ WHITTLING + SINISTRAL ERASURE")
            );
            assert_eq!(format_hud_omen_short_badge(&[]), None);

            // 4. Card-aware Catalysing Exalt badge includes exact Catalyst name
            let base_cat: poe2_core::models::HudCraftCard = serde_json::from_str(
                r#"{
                "item_name": "Carrion Band",
                "base_type": "Ruby Ring",
                "slot_key": "Ring",
                "p_filled": 2, "p_max": 3, "s_filled": 3, "s_max": 3,
                "comp_confidence": "HIGH", "local_k_comps": 10,
                "move_name": "Flesh Catalysing Exalt",
                "move_subline": "Apply 20× Flesh Catalyst -> Omen + Exalt",
                "net_str": "+2d", "net_is_div": true, "net_positive": true,
                "ev_str": "2.1d", "ev_is_div": true, "cost_str": "16c", "cost_is_div": false,
                "list_price": "1c", "list_is_div": false, "is_stop": false, "vendor_for_gold": false
            }"#,
            )
            .expect("parse catalysing card");
            assert_eq!(
                format_hud_omen_short_badge_for_card(
                    &base_cat,
                    &["Omen of Catalysing Exaltation"],
                )
                .as_deref(),
                Some("+ CATALYSING · 20× FLESH")
            );
            let mut cat_card_stacked = base_cat;
            cat_card_stacked.move_name = "Neural Catalysing Exalt".into();
            cat_card_stacked.move_subline = None;
            assert_eq!(
                format_hud_omen_short_badge_for_card(
                    &cat_card_stacked,
                    &["Omen of Sinistral Exaltation", "Omen of Catalysing Exaltation"],
                )
                .as_deref(),
                Some("+ SINISTRAL EXALT + CATALYSING · 20× NEURAL")
            );
        }

        #[test]
        fn split_unveil_mod_two_lines_wraps_long_equipped_body_armour_mod() {
            let (l1, l2) = split_unveil_mod_two_lines(
                "40% increased Energy Shield from Equipped Body Armour",
                34,
            );
            assert_eq!(l1, "40% increased Energy Shield from");
            assert_eq!(l2.as_deref(), Some("Equipped Body Armour"));

            let (s1, s2) = split_unveil_mod_two_lines("+131 to maximum Life", 34);
            assert_eq!(s1, "+131 to maximum Life");
            assert!(s2.is_none());
        }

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
                assert!(!IsIconic(hwnd).as_bool(), "fresh overlay should not be iconic");

                // 1. WM_SYSCOMMAND SC_MINIMIZE must be ignored by overlay_wndproc
                let _ = SendMessageW(hwnd, WM_SYSCOMMAND, Some(WPARAM(SC_MINIMIZE as usize)), Some(LPARAM(0)));
                assert!(
                    !IsIconic(hwnd).as_bool(),
                    "overlay_wndproc must ignore SC_MINIMIZE"
                );

                // 2. If forced iconic externally (e.g. Win+D / ShowWindow(SW_MINIMIZE)),
                //    ensure_not_minimized must restore it without leaving it stuck minimized.
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
                assert!(IsIconic(hwnd).as_bool(), "SW_MINIMIZE should make test hwnd iconic");
                ensure_not_minimized(hwnd);
                assert!(
                    !IsIconic(hwnd).as_bool(),
                    "ensure_not_minimized must restore iconic overlay hwnd"
                );

                let _ = DestroyWindow(hwnd);
            }
        }
    }
}
