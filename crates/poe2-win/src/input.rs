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

#[derive(Default, Debug, Clone)]
pub struct KeyEdgeTracker {
    prev_f: bool,
    prev_d: bool,
    prev_c: bool,
    prev_esc: bool,
}

impl KeyEdgeTracker {
    /// Pure rising-edge state transition on raw key presses (`F`/`D`/`C`/`Esc`).
    /// Inspects `Alt`/`Shift` strictly at the moment the key transitions `false -> true`,
    /// so releasing `Shift` before `F` after `Alt+Shift+F` never fires `Alt+F`.
    pub fn step(
        &mut self,
        alt: bool,
        shift: bool,
        f: bool,
        d: bool,
        c: bool,
        esc: bool,
    ) -> Vec<HotkeyAction> {
        let mut out = Vec::new();
        if f && !self.prev_f && alt {
            if shift {
                out.push(HotkeyAction::Diagnose);
            } else {
                out.push(HotkeyAction::ToggleOverlay);
            }
        }
        if d && !self.prev_d && alt && !shift {
            out.push(HotkeyAction::ExactPrice);
        }
        if c && !self.prev_c && alt && !shift {
            out.push(HotkeyAction::CheckRareClipboard);
        }
        if esc && !self.prev_esc {
            out.push(HotkeyAction::EscapeObserved);
        }
        self.prev_f = f;
        self.prev_d = d;
        self.prev_c = c;
        self.prev_esc = esc;
        out
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InputActivity {
    /// True for ~350ms after a discrete mouse click or panel/movement keypress.
    pub action_burst: bool,
    /// True for ~1000ms after any keyboard/mouse input (including mouse movement).
    pub recent_input: bool,
    /// Current Windows cursor position in screen coordinates.
    pub cursor_pos: (i32, i32),
}

#[cfg(windows)]
pub mod win {
    pub use super::{InputActivity, KeyEdgeTracker};
    use super::HotkeyAction;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO, VK_A, VK_B, VK_C, VK_D, VK_DOWN,
        VK_ESCAPE, VK_F, VK_G, VK_I, VK_LBUTTON, VK_LEFT, VK_M, VK_MBUTTON, VK_MENU, VK_RBUTTON,
        VK_RETURN, VK_RIGHT, VK_S, VK_SHIFT, VK_SPACE, VK_TAB, VK_U, VK_UP, VK_W, VK_XBUTTON1,
        VK_XBUTTON2,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    const WATCHED_VKS: &[u16] = &[
        VK_LBUTTON.0,
        VK_RBUTTON.0,
        VK_MBUTTON.0,
        VK_XBUTTON1.0,
        VK_XBUTTON2.0,
        VK_ESCAPE.0,
        VK_SPACE.0,
        VK_TAB.0,
        VK_RETURN.0,
        VK_I.0,
        VK_B.0,
        VK_G.0,
        VK_U.0,
        VK_C.0,
        VK_M.0,
        VK_W.0,
        VK_A.0,
        VK_S.0,
        VK_D.0,
        VK_UP.0,
        VK_DOWN.0,
        VK_LEFT.0,
        VK_RIGHT.0,
    ];

    /// Passive, read-only input activity tracker (`GetLastInputInfo` + watched key state edges).
    /// Drives event-burst scanning so the HUD reacts in ~12ms to clicks/keys while doing
    /// near-zero captures when idle.
    pub struct InputActivityTracker {
        last_dw_time: u32,
        last_cursor: (i32, i32),
        prev_down: [bool; 23],
        last_any_input: Instant,
        last_action: Instant,
    }

    impl Default for InputActivityTracker {
        fn default() -> Self {
            Self::new()
        }
    }

    impl InputActivityTracker {
        pub fn new() -> Self {
            let now = Instant::now();
            Self {
                last_dw_time: query_last_input_time(),
                last_cursor: query_cursor_pos(),
                prev_down: [false; 23],
                last_any_input: now,
                last_action: now,
            }
        }

        pub fn poll(&mut self) -> InputActivity {
            let now = Instant::now();
            let dw = query_last_input_time();
            if dw != self.last_dw_time {
                self.last_dw_time = dw;
                self.last_any_input = now;
            }
            let cur = query_cursor_pos();
            if (cur.0 - self.last_cursor.0).abs() > 2 || (cur.1 - self.last_cursor.1).abs() > 2 {
                self.last_cursor = cur;
                self.last_any_input = now;
            }
            let mut action_edge = false;
            unsafe {
                for (slot, &vk) in self.prev_down.iter_mut().zip(WATCHED_VKS.iter()) {
                    let raw = GetAsyncKeyState(vk as i32) as u16;
                    let down = (raw & 0x8000) != 0;
                    let pressed_since_last = (raw & 0x0001) != 0;
                    if down != *slot || pressed_since_last {
                        *slot = down;
                        action_edge = true;
                    }
                }
            }
            if action_edge {
                self.last_action = now;
                self.last_any_input = now;
            }
            InputActivity {
                action_burst: now.duration_since(self.last_action) <= Duration::from_millis(350),
                recent_input: now.duration_since(self.last_any_input) <= Duration::from_millis(1000),
                cursor_pos: cur,
            }
        }
    }

    fn query_cursor_pos() -> (i32, i32) {
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_ok() {
                (pt.x, pt.y)
            } else {
                (0, 0)
            }
        }
    }

    fn query_last_input_time() -> u32 {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        unsafe {
            if GetLastInputInfo(&mut lii).as_bool() {
                lii.dwTime
            } else {
                0
            }
        }
    }

    impl KeyEdgeTracker {
        /// Non-invasive rising-edge key poll (never intercepts or injects input).
        pub fn poll(&mut self) -> Vec<HotkeyAction> {
            unsafe {
                let alt = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                let shift = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                let f = (GetAsyncKeyState(VK_F.0 as i32) as u16 & 0x8000) != 0;
                let d = (GetAsyncKeyState(VK_D.0 as i32) as u16 & 0x8000) != 0;
                let c = (GetAsyncKeyState(VK_C.0 as i32) as u16 & 0x8000) != 0;
                let esc = (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0;
                self.step(alt, shift, f, d, c, esc)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_shift_f_releasing_shift_first_never_fires_toggle() {
        let mut tracker = KeyEdgeTracker::default();
        // Hold Alt + Shift before pressing F
        assert!(tracker.step(true, true, false, false, false, false).is_empty());
        // Press F -> Diagnose
        assert_eq!(
            tracker.step(true, true, true, false, false, false),
            vec![HotkeyAction::Diagnose]
        );
        // Continue holding Alt+Shift+F -> no repeat
        assert!(tracker.step(true, true, true, false, false, false).is_empty());
        // Release Shift BEFORE F -> must NOT fire ToggleOverlay!
        assert!(tracker.step(true, false, true, false, false, false).is_empty());
        // Release F and Alt
        assert!(tracker.step(false, false, false, false, false, false).is_empty());
        // Now fresh Alt+F -> fires ToggleOverlay once
        assert_eq!(
            tracker.step(true, false, true, false, false, false),
            vec![HotkeyAction::ToggleOverlay]
        );
        assert!(tracker.step(true, false, true, false, false, false).is_empty());
    }

    #[test]
    fn holding_f_then_pressing_alt_does_not_trigger() {
        let mut tracker = KeyEdgeTracker::default();
        assert!(tracker.step(false, false, true, false, false, false).is_empty());
        assert!(tracker.step(true, false, true, false, false, false).is_empty());
    }

    #[test]
    fn alt_c_alt_d_and_esc_rising_edges() {
        let mut tracker = KeyEdgeTracker::default();
        assert_eq!(
            tracker.step(true, false, false, true, false, false),
            vec![HotkeyAction::ExactPrice]
        );
        assert_eq!(
            tracker.step(true, false, false, false, true, false),
            vec![HotkeyAction::CheckRareClipboard]
        );
        assert_eq!(
            tracker.step(false, false, false, false, false, true),
            vec![HotkeyAction::EscapeObserved]
        );
        // Alt+Shift+C should not fire CheckRareClipboard
        assert!(tracker.step(true, true, false, false, false, false).is_empty());
        assert!(tracker.step(true, true, false, false, true, false).is_empty());
    }
}
