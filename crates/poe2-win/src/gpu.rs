//! Best-effort D3D11/DXGI VRAM trim helper (`IDXGIDevice3::Trim`) invoked shortly after
//! hiding the GPUI Companion window to the Windows System Tray so transient GPU driver caches
//! are released back to Path of Exile 2.

#[cfg(windows)]
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
#[cfg(windows)]
use windows::Win32::Graphics::Dxgi::IDXGIDevice3;
#[cfg(windows)]
use windows::core::Interface;

/// Flush an existing `ID3D11Device`'s immediate context and invoke `IDXGIDevice3::Trim()`.
/// Returns `true` when `IDXGIDevice3::Trim` was invoked cleanly, or `false` if unavailable.
#[cfg(windows)]
pub fn trim_d3d11_device(device: &ID3D11Device) -> bool {
    unsafe {
        if let Ok(ctx) = device.GetImmediateContext() {
            ctx.ClearState();
            ctx.Flush();
        }
        if let Ok(dxgi3) = device.cast::<IDXGIDevice3>() {
            dxgi3.Trim();
            return true;
        }
    }
    false
}

/// Request a best-effort D3D11/DXGI graphics memory trim (`IDXGIDevice3::Trim`) for the current
/// process. Safe no-op (returns `false`, never panics) when a hardware D3D11 / DXGI 1.3 device
/// is unavailable (e.g. headless CI or non-Windows platforms).
pub fn trim_gpu_memory() -> bool {
    #[cfg(windows)]
    {
        unsafe {
            let mut device = None;
            let mut context = None;
            let hr = D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            );
            if hr.is_err() {
                return false;
            }
            if let Some(ctx) = context {
                ctx.ClearState();
                ctx.Flush();
            }
            if let Some(dev) = device
                && let Ok(dxgi3) = dev.cast::<IDXGIDevice3>()
            {
                dxgi3.Trim();
                return true;
            }
        }
        false
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_gpu_memory_is_safe_and_never_panics() {
        // Must execute cleanly on both desktop GPUs (returns true) and headless adapters (false).
        let _trimmed = trim_gpu_memory();
    }
}
