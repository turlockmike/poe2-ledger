//! The one place this app sends keys to the game: typing `/hideout` in chat when the player
//! presses `F5`.
//!
//! GGG Developer Policy: one physical key press performs one server-side action. There is no timer,
//! no repeat and no other command. `ggg_policy_one_chat_command_per_key_press` in the
//! `poe2-ledger` crate guards that.

/// The only chat command this app can send.
pub const HIDEOUT_COMMAND: &str = "/hideout";

/// One key press and release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stroke {
    Enter,
    /// A key of the current keyboard layout, with `Shift` held when `shift` is set.
    Key { vk: u16, shift: bool },
    /// A character the layout cannot type with at most `Shift`.
    Unicode(u16),
}

/// `Enter` opens chat, then the command, then `Enter` sends it. PoE2 replaces a leftover whisper or
/// channel prefix when the first character typed is `/`. `key_for` looks a character up in the
/// keyboard layout, because `/` is `Shift+7` on a German one.
pub fn command_strokes(command: &str, key_for: impl Fn(u16) -> Option<(u16, bool)>) -> Vec<Stroke> {
    let typed = command.encode_utf16().map(|c| match key_for(c) {
        Some((vk, shift)) => Stroke::Key { vk, shift },
        None => Stroke::Unicode(c),
    });
    std::iter::once(Stroke::Enter)
        .chain(typed)
        .chain(std::iter::once(Stroke::Enter))
        .collect()
}

/// Decode `VkKeyScanExW`: low byte is the key, high byte the modifiers (`1` is `Shift`).
pub fn decode_key_scan(scan: i16) -> Option<(u16, bool)> {
    let [vk, modifiers] = scan.to_le_bytes();
    (scan != -1 && modifiers <= 1).then_some((u16::from(vk), modifiers == 1))
}

#[cfg(windows)]
pub mod win {
    use super::{HIDEOUT_COMMAND, Stroke, command_strokes, decode_key_scan};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyExW, SendInput,
        VIRTUAL_KEY, VK_RETURN, VK_SHIFT, VkKeyScanExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    fn event(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    pub(super) fn events(strokes: &[Stroke], layout: HKL) -> Vec<INPUT> {
        let key = |vk: u16, flags| {
            let scan = unsafe { MapVirtualKeyExW(u32::from(vk), MAPVK_VK_TO_VSC, Some(layout)) };
            event(vk, scan as u16, flags)
        };
        let down = KEYBD_EVENT_FLAGS::default();
        let mut out = Vec::with_capacity(strokes.len() * 2);
        for stroke in strokes {
            match *stroke {
                Stroke::Enter => {
                    out.extend([key(VK_RETURN.0, down), key(VK_RETURN.0, KEYEVENTF_KEYUP)]);
                }
                Stroke::Key { vk, shift } => {
                    if shift {
                        out.push(key(VK_SHIFT.0, down));
                    }
                    out.extend([key(vk, down), key(vk, KEYEVENTF_KEYUP)]);
                    if shift {
                        out.push(key(VK_SHIFT.0, KEYEVENTF_KEYUP));
                    }
                }
                Stroke::Unicode(c) => out.extend([
                    event(0, c, KEYEVENTF_UNICODE),
                    event(0, c, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                ]),
            }
        }
        out
    }

    /// Type [`HIDEOUT_COMMAND`] into window `hwnd`, only if it is the foreground window. One
    /// `SendInput` call, so keys the player is holding cannot land in the middle of the command.
    pub fn send_hideout_command(hwnd: isize) -> anyhow::Result<()> {
        let sent;
        let inputs;
        unsafe {
            let front = GetForegroundWindow();
            anyhow::ensure!(
                hwnd != 0 && front.0 as isize == hwnd,
                "PoE2 is no longer the foreground window"
            );
            let layout = GetKeyboardLayout(GetWindowThreadProcessId(front, None));
            let strokes =
                command_strokes(HIDEOUT_COMMAND, |c| decode_key_scan(VkKeyScanExW(c, layout)));
            inputs = events(&strokes, layout);
            sent = SendInput(&inputs, size_of::<INPUT>() as i32) as usize;
        }
        anyhow::ensure!(
            sent == inputs.len(),
            "Windows accepted {sent} of {} key events: {}",
            inputs.len(),
            std::io::Error::last_os_error()
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `/` with the given key, letters as their own keys.
    fn layout(slash: (u16, bool)) -> impl Fn(u16) -> Option<(u16, bool)> {
        move |c| match u8::try_from(c).unwrap() {
            b'/' => Some(slash),
            c => Some((u16::from(c.to_ascii_uppercase()), false)),
        }
    }

    #[test]
    fn opens_chat_types_the_command_and_sends_it_once() {
        let strokes = command_strokes(HIDEOUT_COMMAND, layout((0xBF, false)));
        let key = |vk: u8| Stroke::Key { vk: u16::from(vk), shift: false };
        let mut want = vec![Stroke::Enter, key(0xBF)];
        want.extend(b"HIDEOUT".map(key));
        want.push(Stroke::Enter);
        assert_eq!(strokes, want);
    }

    #[test]
    fn slash_uses_shift_on_a_german_layout_and_unicode_when_untypable() {
        let german = command_strokes("/h", layout((0x37, true)));
        assert_eq!(german[1], Stroke::Key { vk: 0x37, shift: true });
        assert_eq!(
            command_strokes("/", |_| None),
            [Stroke::Enter, Stroke::Unicode(0x2F), Stroke::Enter]
        );
    }

    #[test]
    fn key_scan_codes_decode() {
        assert_eq!(decode_key_scan(0x00BF), Some((0xBF, false)));
        assert_eq!(decode_key_scan(0x0137), Some((0x37, true)));
        assert_eq!(decode_key_scan(-1), None, "not on this layout");
        assert_eq!(decode_key_scan(0x0651), None, "needs Ctrl+Alt");
    }

    #[cfg(windows)]
    #[test]
    fn every_key_goes_down_then_up_with_shift_around_it() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, KEYEVENTF_KEYUP};
        let strokes = [Stroke::Enter, Stroke::Key { vk: 0x37, shift: true }];
        let seen: Vec<(u16, bool)> = win::events(&strokes, unsafe { GetKeyboardLayout(0) })
            .iter()
            .map(|i| unsafe { (i.Anonymous.ki.wVk.0, i.Anonymous.ki.dwFlags == KEYEVENTF_KEYUP) })
            .collect();
        let (enter, shift, seven) = (0x0D, 0x10, 0x37);
        assert_eq!(
            seen,
            [
                (enter, false),
                (enter, true),
                (shift, false),
                (seven, false),
                (seven, true),
                (shift, true),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn nothing_is_typed_unless_the_game_is_in_front() {
        // 0 is what the worker has when no game window is attached; 1 is never a real window.
        assert!(win::send_hideout_command(0).is_err());
        assert!(win::send_hideout_command(1).is_err());
    }
}
