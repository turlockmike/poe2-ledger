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

#[cfg(windows)]
pub mod win {
    pub use super::KeyEdgeTracker;
    use super::HotkeyAction;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_C, VK_D, VK_ESCAPE, VK_F, VK_MENU, VK_SHIFT,
    };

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
