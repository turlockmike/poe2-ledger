//! Clipboard reader (for opt-in `Alt+C` rare item valuation / `pob2-core` upgrade checks)
//! and non-invasive rising-edge hotkey / movement-dismiss polling.
//!
//! GGG Developer Policy compliance:
//! - Screen and clipboard reads are strictly manual: only triggered once per rising-edge key press.
//! - Movement keys (`W`/`A`/`S`/`D`, arrows, `Space`), `Esc`, and clicks outside open panels
//!   only clear an already-drawn overlay — they never trigger screen or clipboard reads.

pub fn read_clipboard_text() -> Option<String> {
    let mut cb = arboard::Clipboard::new().ok()?;
    cb.get_text().ok()
}

/// Non-blocking OS clipboard change counter (zero `OpenClipboard` lock contention).
/// Increments every time any application writes to the clipboard, allowing `Ctrl+C` handlers
/// to detect when PoE2 has finished writing the item text within ~3–10ms instead of sleeping 45ms.
pub fn clipboard_sequence_number() -> u32 {
    #[cfg(windows)]
    unsafe {
        windows::Win32::System::DataExchange::GetClipboardSequenceNumber()
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Configurable manual screen-scan hotkey (default `~` / `VK_OEM_3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScanKey {
    #[default]
    Tilde,
    F2,
    F3,
    F4,
    AltS,
    AltE,
}

impl ScanKey {
    pub const ALL: &'static [ScanKey] = &[
        ScanKey::Tilde,
        ScanKey::F2,
        ScanKey::F3,
        ScanKey::F4,
        ScanKey::AltS,
        ScanKey::AltE,
    ];

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "~" | "`" | "tilde" | "grave" | "oem_3" => Self::Tilde,
            "f2" => Self::F2,
            "f3" => Self::F3,
            "f4" => Self::F4,
            "alt+s" => Self::AltS,
            "alt+e" => Self::AltE,
            _ => Self::Tilde,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tilde => "~",
            Self::F2 => "F2",
            Self::F3 => "F3",
            Self::F4 => "F4",
            Self::AltS => "Alt+S",
            Self::AltE => "Alt+E",
        }
    }

    pub fn keycap_parts(self) -> &'static [&'static str] {
        match self {
            Self::Tilde => &["~"],
            Self::F2 => &["F2"],
            Self::F3 => &["F3"],
            Self::F4 => &["F4"],
            Self::AltS => &["Alt", "S"],
            Self::AltE => &["Alt", "E"],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    /// Manual single-frame screen scan (default `~`, configurable).
    ScanScreen,
    /// Hide/show or pause the overlay (`Alt+F`).
    ToggleOverlay,
    /// Save a single-capture diagnostic snapshot (`Alt+Shift+F`).
    Diagnose,
    /// Exact Trade2 check (`Alt+D`).
    ExactPrice,
    /// Read clipboard once for rare valuation / PoB2 upgrade check (`Alt+C`).
    CheckRareClipboard,
    /// Cycle Merchant Tab Reprice Overlay across tabs with cuts (`F6`).
    CycleRepriceOverlay,
    /// Cycle Craft Stash (Wisdom Tabs) Overlay across scanned tabs (`F7`).
    CycleCraftStashOverlay,
    /// Passive Well of Souls Unveil Advisor single-frame OCR scan (`F8`).
    UnveilScan,
    /// Fetch on-demand Live Trade2 Comps for the active `Ctrl+C` HUD item (`F9`).
    FetchLiveComps,
    /// Manual `Ctrl+C` in PoE2 — triggers 1 clipboard read after short settle for instant `pob2-core` upgrade sim.
    CopyItemObserved { x: i32, y: i32 },
    /// Manual `Ctrl+V` in PoE2 — 1 clipboard read; if clipboard holds a valid PoE2 gear item, equips it into active build.
    EquipClipboardItem { x: i32, y: i32 },
    /// `Esc` pressed — immediately clear overlay without reading the screen.
    EscapeObserved,
    /// Character movement key pressed (`WASD`, arrows, `Space`) — immediately clear overlay.
    MovementObserved,
    /// Primary mouse button pressed at screen `(x, y)` — clears overlay if outside open panels.
    LeftClickObserved { x: i32, y: i32 },
}

#[derive(Debug, Clone, Copy, Default)]
pub struct KeyPollSnapshot {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub scan_key_down: bool,
    pub f: bool,
    pub d: bool,
    pub c: bool,
    pub v: bool,
    pub f6: bool,
    pub f7: bool,
    pub f8: bool,
    pub f9: bool,
    pub esc: bool,
    pub move_w: bool,
    pub move_a: bool,
    pub move_s: bool,
    pub move_d: bool,
    pub move_up: bool,
    pub move_down: bool,
    pub move_left: bool,
    pub move_right: bool,
    pub move_space: bool,
    pub lbutton: bool,
    pub cursor_pos: (i32, i32),
}

#[derive(Debug, Clone)]
pub struct KeyEdgeTracker {
    scan_key: ScanKey,
    prev_scan: bool,
    prev_f: bool,
    prev_d: bool,
    prev_c: bool,
    prev_v: bool,
    prev_f6: bool,
    prev_f7: bool,
    prev_f8: bool,
    prev_f9: bool,
    prev_esc: bool,
    prev_move: [bool; 9],
    prev_lbutton: bool,
    #[cfg(windows)]
    global_hotkeys: Option<std::sync::Arc<win::GlobalHotkeyHandle>>,
}

impl Default for KeyEdgeTracker {
    fn default() -> Self {
        Self::new(ScanKey::Tilde)
    }
}

impl KeyEdgeTracker {
    pub fn new(scan_key: ScanKey) -> Self {
        Self {
            scan_key,
            prev_scan: false,
            prev_f: false,
            prev_d: false,
            prev_c: false,
            prev_v: false,
            prev_f6: false,
            prev_f7: false,
            prev_f8: false,
            prev_f9: false,
            prev_esc: false,
            prev_move: [false; 9],
            prev_lbutton: false,
            #[cfg(windows)]
            global_hotkeys: None,
        }
    }

    pub fn scan_key(&self) -> ScanKey {
        self.scan_key
    }

    pub fn set_scan_key(&mut self, scan_key: ScanKey) {
        if self.scan_key != scan_key {
            self.scan_key = scan_key;
            self.prev_scan = false;
        }
    }

    /// Pure rising-edge state transition on raw key presses.
    /// Inspects modifiers strictly at the moment a key transitions `false -> true`,
    /// guaranteeing each physical press fires at most once (never repeats on hold,
    /// and releasing `Shift` before `F` after `Alt+Shift+F` never fires `Alt+F`).
    pub fn step_snapshot(&mut self, snap: KeyPollSnapshot) -> Vec<HotkeyAction> {
        let mut out = Vec::new();

        let scan_mod_ok = match self.scan_key {
            // Accept both plain backtick (`) and Shift+~ on VK_OEM_3, never with Ctrl/Alt.
            ScanKey::Tilde => !snap.ctrl && !snap.alt,
            ScanKey::F2 | ScanKey::F3 | ScanKey::F4 => !snap.ctrl && !snap.alt && !snap.shift,
            ScanKey::AltS | ScanKey::AltE => snap.alt && !snap.ctrl && !snap.shift,
        };
        if snap.scan_key_down && !self.prev_scan && scan_mod_ok {
            out.push(HotkeyAction::ScanScreen);
        }

        if snap.f && !self.prev_f && snap.alt {
            if snap.shift {
                out.push(HotkeyAction::Diagnose);
            } else {
                out.push(HotkeyAction::ToggleOverlay);
            }
        }
        if snap.d && !self.prev_d && snap.alt && !snap.shift {
            out.push(HotkeyAction::ExactPrice);
        }
        if snap.c && !self.prev_c && snap.alt && !snap.shift && !snap.ctrl {
            out.push(HotkeyAction::CheckRareClipboard);
        }
        if snap.f6 && !self.prev_f6 && !snap.ctrl && !snap.alt && !snap.shift {
            out.push(HotkeyAction::CycleRepriceOverlay);
        }
        if snap.f7 && !self.prev_f7 && !snap.ctrl && !snap.alt && !snap.shift {
            out.push(HotkeyAction::CycleCraftStashOverlay);
        }
        if snap.f8 && !self.prev_f8 && !snap.ctrl && !snap.alt && !snap.shift {
            out.push(HotkeyAction::UnveilScan);
        }
        if snap.f9 && !self.prev_f9 && !snap.ctrl && !snap.alt && !snap.shift {
            out.push(HotkeyAction::FetchLiveComps);
        }
        if snap.c && !self.prev_c && snap.ctrl && !snap.shift {
            out.push(HotkeyAction::CopyItemObserved {
                x: snap.cursor_pos.0,
                y: snap.cursor_pos.1,
            });
        }
        if snap.v && !self.prev_v && snap.ctrl && !snap.alt && !snap.shift {
            out.push(HotkeyAction::EquipClipboardItem {
                x: snap.cursor_pos.0,
                y: snap.cursor_pos.1,
            });
        }
        if snap.esc && !self.prev_esc {
            out.push(HotkeyAction::EscapeObserved);
        }

        let cur_move = [
            snap.move_w,
            snap.move_a,
            snap.move_s,
            snap.move_d,
            snap.move_up,
            snap.move_down,
            snap.move_left,
            snap.move_right,
            snap.move_space,
        ];
        let any_move_rising = cur_move
            .iter()
            .zip(self.prev_move.iter())
            .any(|(&now, &prev)| now && !prev);
        if any_move_rising && !snap.ctrl && !snap.alt {
            out.push(HotkeyAction::MovementObserved);
        }

        if snap.lbutton && !self.prev_lbutton {
            out.push(HotkeyAction::LeftClickObserved {
                x: snap.cursor_pos.0,
                y: snap.cursor_pos.1,
            });
        }

        self.prev_scan = snap.scan_key_down;
        self.prev_f = snap.f;
        self.prev_d = snap.d;
        self.prev_c = snap.c;
        self.prev_v = snap.v;
        self.prev_f6 = snap.f6;
        self.prev_f7 = snap.f7;
        self.prev_f8 = snap.f8;
        self.prev_f9 = snap.f9;
        self.prev_esc = snap.esc;
        self.prev_move = cur_move;
        self.prev_lbutton = snap.lbutton;
        out
    }

    /// Backwards-compatible helper for modifier + `F`/`D`/`C`/`Esc` unit tests.
    pub fn step(
        &mut self,
        alt: bool,
        shift: bool,
        f: bool,
        d: bool,
        c: bool,
        esc: bool,
    ) -> Vec<HotkeyAction> {
        self.step_snapshot(KeyPollSnapshot {
            alt,
            shift,
            f,
            d,
            c,
            esc,
            ..Default::default()
        })
    }
}

#[cfg(windows)]
pub mod win {
    pub use super::{KeyEdgeTracker, KeyPollSnapshot, ScanKey};
    use super::HotkeyAction;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread::JoinHandle;
    use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_A, VK_C, VK_CONTROL,
        VK_D, VK_DOWN, VK_E, VK_ESCAPE, VK_F, VK_F2, VK_F3, VK_F4, VK_F6, VK_F7, VK_F8, VK_F9,
        VK_LBUTTON, VK_LEFT, VK_MENU, VK_OEM_3, VK_RIGHT, VK_S, VK_SHIFT, VK_SPACE, VK_UP, VK_V,
        VK_W,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP,
        WM_HOTKEY, WM_QUIT,
    };

    const HOTKEY_ID_F6: i32 = 0x50E2;
    const HOTKEY_ID_F7: i32 = 0x50E3;
    const WM_SYNC_HOTKEYS: u32 = WM_APP + 1;

    struct HotkeyCounters {
        f6_hits: AtomicU32,
        f7_hits: AtomicU32,
        f6_registered: AtomicBool,
        f7_registered: AtomicBool,
    }

    /// Dedicated Win32 `RegisterHotKey` listener thread for `F6` (Reprice Overlay) and `F7`
    /// (Craft Stash Overlay). Intercepting these keys at the OS level prevents PoE2 from ever
    /// receiving them or closing open stash/merchant panels.
    pub struct GlobalHotkeyHandle {
        tid: u32,
        counters: Arc<HotkeyCounters>,
        last_active: AtomicBool,
        join: Mutex<Option<JoinHandle<()>>>,
    }

    impl std::fmt::Debug for GlobalHotkeyHandle {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("GlobalHotkeyHandle")
                .field("tid", &self.tid)
                .field("f6_registered", &self.counters.f6_registered.load(Ordering::Relaxed))
                .field("f7_registered", &self.counters.f7_registered.load(Ordering::Relaxed))
                .finish()
        }
    }

    impl GlobalHotkeyHandle {
        pub fn spawn(initial_active: bool) -> Option<Self> {
            let counters = Arc::new(HotkeyCounters {
                f6_hits: AtomicU32::new(0),
                f7_hits: AtomicU32::new(0),
                f6_registered: AtomicBool::new(false),
                f7_registered: AtomicBool::new(false),
            });
            let bg_counters = Arc::clone(&counters);
            let (ready_tx, ready_rx) = mpsc::sync_channel::<u32>(1);

            let join = std::thread::Builder::new()
                .name("poe2-global-hotkeys".into())
                .spawn(move || unsafe {
                    // Force Windows to allocate a message queue on this thread before publishing tid.
                    let mut init_msg = MSG::default();
                    let _ = PeekMessageW(&mut init_msg, None, 0, 0, PM_NOREMOVE);
                    let tid = GetCurrentThreadId();
                    let _ = ready_tx.send(tid);

                    let mut reg_f6 = false;
                    let mut reg_f7 = false;

                    let sync_registrations = |want: bool, r6: &mut bool, r7: &mut bool| {
                        if want {
                            if !*r6 {
                                match RegisterHotKey(
                                    None,
                                    HOTKEY_ID_F6,
                                    MOD_NOREPEAT,
                                    VK_F6.0 as u32,
                                ) {
                                    Ok(()) => {
                                        *r6 = true;
                                        bg_counters.f6_registered.store(true, Ordering::Release);
                                    }
                                    Err(e) => {
                                        tracing::warn!(
                                            error = %e,
                                            "RegisterHotKey(F6) failed; falling back to passive poll"
                                        );
                                        bg_counters.f6_registered.store(false, Ordering::Release);
                                    }
                                }
                            }
                            if !*r7 {
                                match RegisterHotKey(
                                    None,
                                    HOTKEY_ID_F7,
                                    MOD_NOREPEAT,
                                    VK_F7.0 as u32,
                                ) {
                                    Ok(()) => {
                                        *r7 = true;
                                        bg_counters.f7_registered.store(true, Ordering::Release);
                                    }
                                    Err(e) => {
                                        tracing::warn!(
                                            error = %e,
                                            "RegisterHotKey(F7) failed; falling back to passive poll"
                                        );
                                        bg_counters.f7_registered.store(false, Ordering::Release);
                                    }
                                }
                            }
                        } else {
                            if *r6 {
                                let _ = UnregisterHotKey(None, HOTKEY_ID_F6);
                                *r6 = false;
                                bg_counters.f6_registered.store(false, Ordering::Release);
                            }
                            if *r7 {
                                let _ = UnregisterHotKey(None, HOTKEY_ID_F7);
                                *r7 = false;
                                bg_counters.f7_registered.store(false, Ordering::Release);
                            }
                        }
                    };

                    if initial_active {
                        sync_registrations(true, &mut reg_f6, &mut reg_f7);
                    }

                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        match msg.message {
                            WM_HOTKEY => {
                                let id = msg.wParam.0 as i32;
                                if id == HOTKEY_ID_F6 {
                                    bg_counters.f6_hits.fetch_add(1, Ordering::AcqRel);
                                } else if id == HOTKEY_ID_F7 {
                                    bg_counters.f7_hits.fetch_add(1, Ordering::AcqRel);
                                }
                            }
                            WM_SYNC_HOTKEYS => {
                                sync_registrations(msg.wParam.0 != 0, &mut reg_f6, &mut reg_f7);
                            }
                            _ => {}
                        }
                    }

                    sync_registrations(false, &mut reg_f6, &mut reg_f7);
                })
                .ok()?;

            let tid = ready_rx.recv().ok()?;
            Some(Self {
                tid,
                counters,
                last_active: AtomicBool::new(initial_active),
                join: Mutex::new(Some(join)),
            })
        }

        pub fn set_active(&self, active: bool) {
            let prev = self.last_active.swap(active, Ordering::AcqRel);
            if prev != active {
                unsafe {
                    let _ = PostThreadMessageW(
                        self.tid,
                        WM_SYNC_HOTKEYS,
                        WPARAM(usize::from(active)),
                        LPARAM(0),
                    );
                }
            }
        }

        pub fn f6_registered(&self) -> bool {
            self.counters.f6_registered.load(Ordering::Acquire)
        }

        pub fn f7_registered(&self) -> bool {
            self.counters.f7_registered.load(Ordering::Acquire)
        }

        pub fn take_f6_hits(&self) -> u32 {
            self.counters.f6_hits.swap(0, Ordering::AcqRel)
        }

        pub fn take_f7_hits(&self) -> u32 {
            self.counters.f7_hits.swap(0, Ordering::AcqRel)
        }
    }

    impl Drop for GlobalHotkeyHandle {
        fn drop(&mut self) {
            unsafe {
                let _ = PostThreadMessageW(self.tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            if let Ok(mut guard) = self.join.lock()
                && let Some(h) = guard.take()
            {
                let _ = h.join();
            }
        }
    }

    #[inline]
    unsafe fn is_down(vk: u16) -> bool {
        (unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000) != 0
    }

    fn scan_key_vk(key: ScanKey) -> u16 {
        match key {
            ScanKey::Tilde => VK_OEM_3.0,
            ScanKey::F2 => VK_F2.0,
            ScanKey::F3 => VK_F3.0,
            ScanKey::F4 => VK_F4.0,
            ScanKey::AltS => VK_S.0,
            ScanKey::AltE => VK_E.0,
        }
    }

    pub fn query_cursor_pos() -> (i32, i32) {
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_ok() {
                (pt.x, pt.y)
            } else {
                (0, 0)
            }
        }
    }

    impl KeyEdgeTracker {
        /// Spawn the dedicated Win32 `RegisterHotKey` listener thread for `F6` and `F7`.
        /// Call [`Self::sync_global_hotkeys`] with `poe_in_front && enabled` so `F6`/`F7`
        /// are intercepted while PoE2 is focused (preventing in-game panel dismissal) and
        /// released cleanly whenever the user switches to another application.
        pub fn enable_global_hotkeys(&mut self, initial_active: bool) {
            if self.global_hotkeys.is_none() {
                self.global_hotkeys = GlobalHotkeyHandle::spawn(initial_active).map(Arc::new);
            }
        }

        /// Dynamically enable or suspend `RegisterHotKey` interception for `F6` and `F7`.
        pub fn sync_global_hotkeys(&self, active: bool) {
            if let Some(ref hk) = self.global_hotkeys {
                hk.set_active(active);
            }
        }

        /// Rising-edge key poll combining `RegisterHotKey` interception (`F6`/`F7`) with
        /// passive `GetAsyncKeyState` polling for movement/dismiss and fallback keys.
        pub fn poll(&mut self) -> Vec<HotkeyAction> {
            let scan_vk = scan_key_vk(self.scan_key);
            let mut intercepted = Vec::new();
            let (f6_intercepted, f7_intercepted) = if let Some(ref hk) = self.global_hotkeys {
                let f6_reg = hk.f6_registered();
                let f7_reg = hk.f7_registered();
                for _ in 0..hk.take_f6_hits().min(4) {
                    intercepted.push(HotkeyAction::CycleRepriceOverlay);
                }
                for _ in 0..hk.take_f7_hits().min(4) {
                    intercepted.push(HotkeyAction::CycleCraftStashOverlay);
                }
                (f6_reg, f7_reg)
            } else {
                (false, false)
            };

            let mut out = unsafe {
                let snap = KeyPollSnapshot {
                    ctrl: is_down(VK_CONTROL.0),
                    alt: is_down(VK_MENU.0),
                    shift: is_down(VK_SHIFT.0),
                    scan_key_down: is_down(scan_vk),
                    f: is_down(VK_F.0),
                    d: is_down(VK_D.0),
                    c: is_down(VK_C.0),
                    v: is_down(VK_V.0),
                    f6: if f6_intercepted { false } else { is_down(VK_F6.0) },
                    f7: if f7_intercepted { false } else { is_down(VK_F7.0) },
                    f8: is_down(VK_F8.0),
                    f9: is_down(VK_F9.0),
                    esc: is_down(VK_ESCAPE.0),
                    move_w: is_down(VK_W.0),
                    move_a: is_down(VK_A.0),
                    move_s: is_down(VK_S.0),
                    move_d: is_down(VK_D.0),
                    move_up: is_down(VK_UP.0),
                    move_down: is_down(VK_DOWN.0),
                    move_left: is_down(VK_LEFT.0),
                    move_right: is_down(VK_RIGHT.0),
                    move_space: is_down(VK_SPACE.0),
                    lbutton: is_down(VK_LBUTTON.0),
                    cursor_pos: query_cursor_pos(),
                };
                self.step_snapshot(snap)
            };
            out.extend(intercepted);
            out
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

    #[test]
    fn tilde_scan_fires_strictly_once_per_physical_press_with_or_without_shift() {
        let mut tracker = KeyEdgeTracker::new(ScanKey::Tilde);
        // Plain backtick (`) -> ScanScreen once
        assert_eq!(
            tracker.step_snapshot(KeyPollSnapshot {
                scan_key_down: true,
                ..Default::default()
            }),
            vec![HotkeyAction::ScanScreen]
        );
        // Holding it down -> never repeats!
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    scan_key_down: true,
                    ..Default::default()
                })
                .is_empty()
        );
        // Release
        assert!(tracker.step_snapshot(KeyPollSnapshot::default()).is_empty());
        // Shift+~ -> ScanScreen once
        assert_eq!(
            tracker.step_snapshot(KeyPollSnapshot {
                shift: true,
                scan_key_down: true,
                ..Default::default()
            }),
            vec![HotkeyAction::ScanScreen]
        );
        // Release, then Ctrl+~ must NOT fire
        assert!(tracker.step_snapshot(KeyPollSnapshot::default()).is_empty());
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    ctrl: true,
                    scan_key_down: true,
                    ..Default::default()
                })
                .is_empty()
        );
    }

    #[test]
    fn movement_keys_fire_dismiss_without_triggering_on_alt_or_ctrl_chords() {
        let mut tracker = KeyEdgeTracker::new(ScanKey::AltS);
        // Pressing W fires MovementObserved once
        assert_eq!(
            tracker.step_snapshot(KeyPollSnapshot {
                move_w: true,
                ..Default::default()
            }),
            vec![HotkeyAction::MovementObserved]
        );
        // Holding W does not repeat
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    move_w: true,
                    ..Default::default()
                })
                .is_empty()
        );
        // Release
        assert!(tracker.step_snapshot(KeyPollSnapshot::default()).is_empty());
        // Pressing Alt+S fires ScanScreen ONLY, NOT MovementObserved
        assert_eq!(
            tracker.step_snapshot(KeyPollSnapshot {
                alt: true,
                scan_key_down: true,
                move_s: true,
                ..Default::default()
            }),
            vec![HotkeyAction::ScanScreen]
        );
        // Release, then Ctrl+A must NOT fire MovementObserved
        assert!(tracker.step_snapshot(KeyPollSnapshot::default()).is_empty());
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    ctrl: true,
                    move_a: true,
                    ..Default::default()
                })
                .is_empty()
        );
        // Space (dodge roll) fires MovementObserved
        assert_eq!(
            tracker.step_snapshot(KeyPollSnapshot {
                move_space: true,
                ..Default::default()
            }),
            vec![HotkeyAction::MovementObserved]
        );
    }

    #[test]
    fn left_click_emits_rising_edge_with_cursor_coords() {
        let mut tracker = KeyEdgeTracker::default();
        assert_eq!(
            tracker.step_snapshot(KeyPollSnapshot {
                lbutton: true,
                cursor_pos: (1280, 720),
                ..Default::default()
            }),
            vec![HotkeyAction::LeftClickObserved { x: 1280, y: 720 }]
        );
        // Holding mouse button does not repeat
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    lbutton: true,
                    cursor_pos: (1290, 725),
                    ..Default::default()
                })
                .is_empty()
        );
    }

    #[test]
    fn ctrl_c_emits_copy_item_once_with_cursor_and_never_fires_movement() {
        let mut tracker = KeyEdgeTracker::default();
        assert_eq!(
            tracker.step_snapshot(KeyPollSnapshot {
                ctrl: true,
                c: true,
                cursor_pos: (1440, 620),
                ..Default::default()
            }),
            vec![HotkeyAction::CopyItemObserved { x: 1440, y: 620 }]
        );
        // Holding Ctrl+C does not repeat
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    ctrl: true,
                    c: true,
                    cursor_pos: (1440, 620),
                    ..Default::default()
                })
                .is_empty()
        );
        // Release
        assert!(tracker.step_snapshot(KeyPollSnapshot::default()).is_empty());
        // Alt+Ctrl+C must ALSO emit CopyItemObserved (and NEVER CheckRareClipboard) so Alt-copy works in-game!
        assert_eq!(
            tracker.step_snapshot(KeyPollSnapshot {
                ctrl: true,
                alt: true,
                c: true,
                cursor_pos: (1440, 620),
                ..Default::default()
            }),
            vec![HotkeyAction::CopyItemObserved { x: 1440, y: 620 }]
        );
    }

    #[test]
    fn ctrl_v_emits_equip_clipboard_item_once() {
        let mut tracker = KeyEdgeTracker::default();
        assert_eq!(
            tracker.step_snapshot(KeyPollSnapshot {
                ctrl: true,
                v: true,
                cursor_pos: (1500, 640),
                ..Default::default()
            }),
            vec![HotkeyAction::EquipClipboardItem { x: 1500, y: 640 }]
        );
        // Holding Ctrl+V does not repeat
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    ctrl: true,
                    v: true,
                    cursor_pos: (1500, 640),
                    ..Default::default()
                })
                .is_empty()
        );
        // Release, then plain V must NOT fire
        assert!(tracker.step_snapshot(KeyPollSnapshot::default()).is_empty());
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    v: true,
                    ..Default::default()
                })
                .is_empty()
        );
    }

    #[test]
    fn scan_key_roundtrip_and_fallback() {
        for &k in ScanKey::ALL {
            assert_eq!(ScanKey::parse(k.as_str()), k);
        }
        assert_eq!(ScanKey::parse("`"), ScanKey::Tilde);
        assert_eq!(ScanKey::parse("unknown"), ScanKey::Tilde);
    }

    #[test]
    fn f6_and_f7_cycle_overlays_once_per_press_and_ignore_modifiers() {
        let mut tracker = KeyEdgeTracker::new(ScanKey::Tilde);
        // Plain F6 -> CycleRepriceOverlay once
        assert_eq!(
            tracker.step_snapshot(KeyPollSnapshot {
                f6: true,
                ..Default::default()
            }),
            vec![HotkeyAction::CycleRepriceOverlay]
        );
        // Holding F6 -> no repeat
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    f6: true,
                    ..Default::default()
                })
                .is_empty()
        );
        assert!(tracker.step_snapshot(KeyPollSnapshot::default()).is_empty());

        // Plain F7 -> CycleCraftStashOverlay once
        assert_eq!(
            tracker.step_snapshot(KeyPollSnapshot {
                f7: true,
                ..Default::default()
            }),
            vec![HotkeyAction::CycleCraftStashOverlay]
        );
        // Holding F7 -> no repeat
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    f7: true,
                    ..Default::default()
                })
                .is_empty()
        );
        assert!(tracker.step_snapshot(KeyPollSnapshot::default()).is_empty());

        // Modified F6 / F7 must NOT trigger overlays
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    alt: true,
                    f6: true,
                    ..Default::default()
                })
                .is_empty()
        );
        assert!(tracker.step_snapshot(KeyPollSnapshot::default()).is_empty());
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    ctrl: true,
                    f7: true,
                    ..Default::default()
                })
                .is_empty()
        );
        assert!(tracker.step_snapshot(KeyPollSnapshot::default()).is_empty());
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    shift: true,
                    f7: true,
                    ..Default::default()
                })
                .is_empty()
        );
    }

    #[test]
    fn f9_emits_fetch_live_comps_once_without_modifiers() {
        let mut tracker = KeyEdgeTracker::new(ScanKey::Tilde);
        // Plain F9 -> FetchLiveComps once
        assert_eq!(
            tracker.step_snapshot(KeyPollSnapshot {
                f9: true,
                ..Default::default()
            }),
            vec![HotkeyAction::FetchLiveComps]
        );
        // Holding F9 -> never repeats
        assert!(
            tracker
                .step_snapshot(KeyPollSnapshot {
                    f9: true,
                    ..Default::default()
                })
                .is_empty()
        );
        assert!(tracker.step_snapshot(KeyPollSnapshot::default()).is_empty());

        // Modified F9 (Ctrl/Alt/Shift) must NOT fire FetchLiveComps
        for snap in [
            KeyPollSnapshot {
                ctrl: true,
                f9: true,
                ..Default::default()
            },
            KeyPollSnapshot {
                alt: true,
                f9: true,
                ..Default::default()
            },
            KeyPollSnapshot {
                shift: true,
                f9: true,
                ..Default::default()
            },
        ] {
            assert!(tracker.step_snapshot(snap).is_empty());
            assert!(tracker.step_snapshot(KeyPollSnapshot::default()).is_empty());
        }
    }
}
