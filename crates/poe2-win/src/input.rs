//! Clipboard reader (for opt-in `Alt+C` rare item valuation / `pob2-core` upgrade checks)
//! and passive hotkey / gamepad polling.

pub fn read_clipboard_text() -> Option<String> {
    let mut cb = arboard::Clipboard::new().ok()?;
    cb.get_text().ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    ToggleOverlay,
    Diagnose,
    ExactPrice,
    CheckRareClipboard,
    EscapeObserved,
}

#[cfg(windows)]
pub mod win {
    use super::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_C, VK_D, VK_ESCAPE, VK_F, VK_MENU, VK_SHIFT,
    };

    #[derive(Default)]
    pub struct KeyEdgeTracker {
        prev_alt_f: bool,
        prev_alt_shift_f: bool,
        prev_alt_d: bool,
        prev_alt_c: bool,
        prev_esc: bool,
    }

    impl KeyEdgeTracker {
        /// Non-invasive rising-edge key poll (never intercepts or injects input).
        pub fn poll(&mut self) -> Vec<HotkeyAction> {
            let mut out = Vec::new();
            unsafe {
                let alt = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                let shift = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                let f = (GetAsyncKeyState(VK_F.0 as i32) as u16 & 0x8000) != 0;
                let d = (GetAsyncKeyState(VK_D.0 as i32) as u16 & 0x8000) != 0;
                let c = (GetAsyncKeyState(VK_C.0 as i32) as u16 & 0x8000) != 0;
                let esc = (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0;

                let alt_shift_f = alt && shift && f;
                let alt_f = alt && !shift && f;
                let alt_d = alt && d;
                let alt_c = alt && c;

                if alt_shift_f && !self.prev_alt_shift_f {
                    out.push(HotkeyAction::Diagnose);
                }
                if alt_f && !self.prev_alt_f {
                    out.push(HotkeyAction::ToggleOverlay);
                }
                if alt_d && !self.prev_alt_d {
                    out.push(HotkeyAction::ExactPrice);
                }
                if alt_c && !self.prev_alt_c {
                    out.push(HotkeyAction::CheckRareClipboard);
                }
                if esc && !self.prev_esc {
                    out.push(HotkeyAction::EscapeObserved);
                }

                self.prev_alt_shift_f = alt_shift_f;
                self.prev_alt_f = alt_f;
                self.prev_alt_d = alt_d;
                self.prev_alt_c = alt_c;
                self.prev_esc = esc;
            }
            out
        }
    }
}
