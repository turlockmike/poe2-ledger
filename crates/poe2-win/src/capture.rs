//! Game window discovery (`PathOfExile*`), `Client.txt` path resolution, foreground check,
//! cursor tracking, and screen/window capture (GDI BitBlt + Win11 D3D11/WGC hook).

use poe2_core::models::PixelBox;
use poe2_cv::{ImageBgr, cvt_bgra_to_bgr};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct GameWindowInfo {
    pub hwnd: isize,
    pub pid: u32,
    pub client_box: PixelBox,
    pub exe_dir: Option<PathBuf>,
    pub in_front: bool,
    /// True when PoE2 is foreground OR the foreground window is on another monitor (not covering PoE2).
    pub visible_unobstructed: bool,
}

impl GameWindowInfo {
    pub fn client_txt_path(&self) -> Option<PathBuf> {
        let dir = self.exe_dir.as_ref()?;
        let p = dir.join("logs").join("Client.txt");
        if p.exists() { Some(p) } else { None }
    }
}

#[cfg(windows)]
pub mod win {
    use super::*;
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows::core::BOOL;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
        ClientToScreen,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClientRect, GetCursorPos, GetForegroundWindow, GetWindowRect,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    };
    use windows::core::PWSTR;

    pub fn find_poe2_window() -> Option<GameWindowInfo> {
        let poe_pids = find_poe_pids();
        if poe_pids.is_empty() {
            return None;
        }
        struct Search {
            pids: Vec<u32>,
            found: Option<(HWND, u32)>,
        }
        unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let s = unsafe { &mut *(lparam.0 as *mut Search) };
            unsafe {
                if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                    return BOOL(1);
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if s.pids.contains(&pid) {
                    let mut rc = RECT::default();
                    if GetClientRect(hwnd, &mut rc).is_ok()
                        && (rc.right - rc.left) >= 640
                        && (rc.bottom - rc.top) >= 480
                    {
                        s.found = Some((hwnd, pid));
                        return BOOL(0);
                    }
                }
            }
            BOOL(1)
        }

        let mut search = Search {
            pids: poe_pids,
            found: None,
        };
        unsafe {
            let _ = EnumWindows(Some(enum_cb), LPARAM(&mut search as *mut Search as isize));
        }
        let (hwnd, pid) = search.found?;
        let client_box = client_screen_rect(hwnd)?;
        let fg_hwnd = unsafe { GetForegroundWindow() };
        let mut fg_pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(fg_hwnd, Some(&mut fg_pid));
        }
        let in_front = fg_pid == pid;
        let visible_unobstructed = if in_front {
            true
        } else {
            let mut fg_rc = RECT::default();
            let fg_covers = unsafe { GetWindowRect(fg_hwnd, &mut fg_rc).is_ok() } && {
                let fg_box = PixelBox::new(
                    fg_rc.left,
                    fg_rc.top,
                    fg_rc.right - fg_rc.left,
                    fg_rc.bottom - fg_rc.top,
                );
                client_box.overlaps(fg_box, 50)
            };
            !fg_covers
        };
        let exe_dir = process_exe_dir(pid);
        Some(GameWindowInfo {
            hwnd: hwnd.0 as isize,
            pid,
            client_box,
            exe_dir,
            in_front,
            visible_unobstructed,
        })
    }

    pub fn cursor_position() -> Option<(i32, i32)> {
        let mut pt = POINT::default();
        unsafe {
            GetCursorPos(&mut pt).ok()?;
        }
        Some((pt.x, pt.y))
    }

    pub fn capture_region_gdi(region: PixelBox) -> anyhow::Result<ImageBgr> {
        anyhow::ensure!(
            region.width > 0 && region.height > 0,
            "invalid capture region {:?}",
            region
        );
        let w = region.width as usize;
        let h = region.height as usize;

        unsafe {
            let screen_dc = GetDC(None);
            anyhow::ensure!(!screen_dc.is_invalid(), "GetDC failed");
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.is_invalid() {
                ReleaseDC(None, screen_dc);
                anyhow::bail!("CreateCompatibleDC failed");
            }
            let bmp = CreateCompatibleBitmap(screen_dc, region.width, region.height);
            if bmp.is_invalid() {
                let _ = DeleteDC(mem_dc);
                ReleaseDC(None, screen_dc);
                anyhow::bail!("CreateCompatibleBitmap failed");
            }
            let old = SelectObject(mem_dc, bmp.into());
            let blt_ok = BitBlt(
                mem_dc,
                0,
                0,
                region.width,
                region.height,
                Some(screen_dc),
                region.x,
                region.y,
                SRCCOPY,
            );
            let mut bgra = vec![0u8; w * h * 4];
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: region.width,
                    biHeight: -region.height, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let rows = GetDIBits(
                mem_dc,
                bmp,
                0,
                region.height as u32,
                Some(bgra.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            SelectObject(mem_dc, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem_dc);
            ReleaseDC(None, screen_dc);

            blt_ok?;
            anyhow::ensure!(rows > 0, "GetDIBits returned 0 rows");
            Ok(cvt_bgra_to_bgr(w, h, &bgra))
        }
    }

    fn client_screen_rect(hwnd: HWND) -> Option<PixelBox> {
        unsafe {
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc).ok()?;
            let mut tl = POINT {
                x: rc.left,
                y: rc.top,
            };
            let _ = ClientToScreen(hwnd, &mut tl);
            Some(PixelBox::new(tl.x, tl.y, rc.right - rc.left, rc.bottom - rc.top))
        }
    }

    fn find_poe_pids() -> Vec<u32> {
        let mut pids = Vec::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return pids;
            };
            let mut pe = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut pe).is_ok() {
                loop {
                    let len = pe
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(pe.szExeFile.len());
                    let name = String::from_utf16_lossy(&pe.szExeFile[..len]);
                    if name.starts_with("PathOfExile") {
                        pids.push(pe.th32ProcessID);
                    }
                    if Process32NextW(snap, &mut pe).is_err() {
                        break;
                    }
                }
            }
            let _ = windows::Win32::Foundation::CloseHandle(snap);
        }
        pids
    }

    fn process_exe_dir(pid: u32) -> Option<PathBuf> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                h,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok();
            let _ = windows::Win32::Foundation::CloseHandle(h);
            if !ok {
                return None;
            }
            let path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
            path.parent().map(|p| p.to_path_buf())
        }
    }
}
