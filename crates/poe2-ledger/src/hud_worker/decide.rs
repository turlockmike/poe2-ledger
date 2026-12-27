//! Pure decisions of the HUD worker loop: no Win32, no threads, no locks, no clock reads.

use poe2_core::market::PriceBook;
use poe2_core::models::{GameView, HudScene, PixelBox};
use poe2_core::state::HudTheme;
use poe2_win::input::HotkeyAction;
use std::time::Duration;

/// Longest wait for PoE2 to bump the OS clipboard counter before reading the clipboard anyway.
const CLIPBOARD_FALLBACK: Duration = Duration::from_millis(48);

/// `value` when it is a usable (positive) rate, else `fallback`.
pub(super) fn positive_or(value: f64, fallback: f64) -> f64 {
    if value > 0.0 { value } else { fallback }
}

/// Next request id: monotonic, and never `0` even after wrapping.
pub(super) fn next_req_id(current: u64) -> u64 {
    current.wrapping_add(1).max(1)
}

/// HUD scene covering the PoE2 client area with nothing drawn on it.
pub(super) fn empty_scene(client_box: PixelBox, theme: &HudTheme) -> HudScene {
    let view = GameView::new(client_box.width, client_box.height);
    HudScene {
        screen: client_box,
        scale: view.scale,
        crop_left: view.crop_left,
        labels: Vec::new(),
        summary_lines: Vec::new(),
        summary_anchor: None,
        cutouts: Vec::new(),
        filter_badges: Vec::new(),
        upgrade_card: None,
        unveil_card: None,
        expedition_card: None,
        theme: theme.clone(),
    }
}

/// Scene a `Ctrl+C` card is drawn on: the last scanned scene, or an empty one.
pub(super) fn base_scene(
    last_scene: Option<&HudScene>,
    client_box: PixelBox,
    theme: &HudTheme,
) -> HudScene {
    last_scene
        .cloned()
        .unwrap_or_else(|| empty_scene(client_box, theme))
}

/// poe.ninja Divine price of a Unique: exact name first, then ignoring ASCII case.
pub(super) fn ninja_floor_div(book: &PriceBook, name: &str) -> Option<f64> {
    book.by_name
        .get(name)
        .or_else(|| {
            book.by_name
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v)
        })
        .map(|p| p.divine)
        .filter(|v| v.is_finite() && *v > 0.0)
}

/// Tab index the next `F7` press shows, or `None` to switch the overlay off after the last tab.
/// `tab_count` must be at least 1.
pub(super) fn next_overlay_tab(current: Option<usize>, tab_count: usize) -> Option<usize> {
    match current {
        None => Some(0),
        Some(i) if i + 1 < tab_count => Some(i + 1),
        Some(_) => None,
    }
}

/// Whether the single clipboard read of a `Ctrl+C` press is due: the OS counter moved
/// (`0` means it could not be read), or PoE2 took too long.
pub(super) fn clipboard_ready(seq_before: u32, seq_now: u32, waited: Duration) -> bool {
    (seq_now != 0 && seq_now != seq_before) || waited >= CLIPBOARD_FALLBACK
}

/// File name stem for a scanned stash tab's diagnostic files.
pub(super) fn stash_diag_slug(kind: &str) -> String {
    kind.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// Whether a status line is a Trade2 cooldown notice (removed once the cooldown has passed).
pub(super) fn is_cooldown_notice(status: Option<&str>) -> bool {
    status.is_some_and(|s| s.to_ascii_lowercase().contains("cooling down"))
}

/// Sleep at the end of a worker tick. `craft_wait` is the age of a pending `Ctrl+C` craft card.
pub(super) fn tick_sleep(
    poe_in_front: bool,
    copy_pending: bool,
    craft_wait: Option<Duration>,
) -> Duration {
    let ms = if copy_pending || craft_wait.is_some_and(|w| w < Duration::from_millis(500)) {
        2
    } else if poe_in_front || craft_wait.is_some() {
        8
    } else {
        50
    };
    Duration::from_millis(ms)
}

/// Live worker state that decides whether a hotkey press is acted on.
#[derive(Debug, Clone, Copy)]
pub(super) struct HotkeyGate {
    pub(super) poe_attached: bool,
    pub(super) poe_in_front: bool,
    pub(super) enabled: bool,
    pub(super) hud_visible: bool,
    pub(super) scene_active: bool,
    /// A `Ctrl+C` clipboard read or craft card is still pending.
    pub(super) copy_pending: bool,
    pub(super) ctrl_c_sim: bool,
    pub(super) hideout_key: bool,
}

/// What the worker does for one observed hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HotkeyStep {
    ScanScreen,
    UnveilScan,
    FetchLiveComps,
    Diagnose,
    ToggleOverlay,
    CheckRareClipboard,
    GoToHideout,
    CycleRepriceOverlay,
    CycleCraftStashOverlay,
    CopyItem {
        x: i32,
        y: i32,
    },
    EquipClipboardItem {
        x: i32,
        y: i32,
    },
    /// Clear the HUD, with the reason written to the log.
    Clear(&'static str),
    Ignore,
}

/// Focus gate for one hotkey. `click_keeps_hud` tells whether a click at screen `(x, y)` lands on
/// a panel the HUD belongs to; it is only asked for clicks that would otherwise clear the HUD.
pub(super) fn route_hotkey(
    action: HotkeyAction,
    gate: HotkeyGate,
    click_keeps_hud: impl FnOnce(i32, i32) -> bool,
) -> HotkeyStep {
    let front = gate.poe_in_front;
    let live = front && gate.enabled;
    let showing = gate.hud_visible || gate.scene_active;
    let clearable = front && (showing || gate.copy_pending);
    match action {
        HotkeyAction::ScanScreen if live => HotkeyStep::ScanScreen,
        HotkeyAction::UnveilScan if live => HotkeyStep::UnveilScan,
        HotkeyAction::FetchLiveComps if live && gate.hud_visible => HotkeyStep::FetchLiveComps,
        HotkeyAction::Diagnose if front => HotkeyStep::Diagnose,
        HotkeyAction::ToggleOverlay if gate.poe_attached => HotkeyStep::ToggleOverlay,
        HotkeyAction::CheckRareClipboard if front => HotkeyStep::CheckRareClipboard,
        // Works with the overlay switched off: it draws nothing.
        HotkeyAction::GoToHideout if front && gate.hideout_key => HotkeyStep::GoToHideout,
        HotkeyAction::CycleRepriceOverlay if live => HotkeyStep::CycleRepriceOverlay,
        HotkeyAction::CycleCraftStashOverlay if live => HotkeyStep::CycleCraftStashOverlay,
        HotkeyAction::CopyItemObserved { x, y } if front => HotkeyStep::CopyItem { x, y },
        HotkeyAction::EquipClipboardItem { x, y } if live && gate.ctrl_c_sim => {
            HotkeyStep::EquipClipboardItem { x, y }
        }
        HotkeyAction::EscapeObserved if clearable => HotkeyStep::Clear("escape"),
        HotkeyAction::MovementObserved if clearable => HotkeyStep::Clear("movement"),
        HotkeyAction::LeftClickObserved { x, y } if front && showing && !click_keeps_hud(x, y) => {
            HotkeyStep::Clear("click_outside")
        }
        _ => HotkeyStep::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_core::market::Price;

    const BOX: PixelBox = PixelBox {
        x: 10,
        y: 20,
        width: 2560,
        height: 1440,
    };

    #[test]
    fn rates_fall_back_when_missing_negative_or_nan() {
        assert_eq!(positive_or(31.0, 25.0), 31.0);
        for bad in [0.0, -1.0, f64::NAN] {
            assert_eq!(positive_or(bad, 25.0), 25.0);
        }
    }

    #[test]
    fn request_ids_never_become_zero() {
        assert_eq!(next_req_id(0), 1);
        assert_eq!(next_req_id(u64::MAX), 1);
    }

    #[test]
    fn card_scene_reuses_the_last_scan_only_when_there_is_one() {
        let theme = HudTheme::default();
        let empty = empty_scene(BOX, &theme);
        assert_eq!(empty.screen, BOX);
        assert_eq!(empty.scale, 1.0);
        assert!(empty.labels.is_empty() && empty.upgrade_card.is_none());
        assert_eq!(base_scene(None, BOX, &theme), empty);

        let mut last = empty;
        last.summary_lines.push("Stash 12.3 div".into());
        last.screen = PixelBox::new(0, 0, 1920, 1080);
        assert_eq!(base_scene(Some(&last), BOX, &theme), last);
    }

    #[test]
    fn ninja_floor_matches_any_case_and_drops_unusable_prices() {
        let mut book = PriceBook::new("Standard");
        let mut put = |name: &str, divine: f64| {
            book.by_name.insert(
                name.into(),
                Price {
                    divine,
                    ..Default::default()
                },
            );
        };
        put("Headhunter", 9.0);
        put("Zero", 0.0);
        put("Broken", f64::NAN);
        assert_eq!(ninja_floor_div(&book, "Headhunter"), Some(9.0));
        assert_eq!(ninja_floor_div(&book, "HEADHUNTER"), Some(9.0));
        for name in ["Zero", "Broken", "Absent"] {
            assert_eq!(ninja_floor_div(&book, name), None, "{name}");
        }
    }

    #[test]
    fn f7_walks_every_tab_then_switches_off() {
        let mut seen = Vec::new();
        let mut cur = None;
        while let Some(i) = next_overlay_tab(cur, 3) {
            seen.push(i);
            cur = Some(i);
        }
        assert_eq!(seen, [0, 1, 2]);
        // The sheet shrank while a later tab was shown.
        assert_eq!(next_overlay_tab(Some(7), 3), None);
    }

    #[test]
    fn clipboard_is_read_on_a_counter_change_or_after_48ms() {
        let ms = Duration::from_millis;
        assert!(clipboard_ready(5, 6, ms(0)));
        assert!(!clipboard_ready(5, 5, ms(47)));
        assert!(
            !clipboard_ready(5, 0, ms(47)),
            "0 means the counter is unreadable"
        );
        assert!(clipboard_ready(5, 5, ms(48)));
        assert!(clipboard_ready(5, 0, ms(48)));
    }

    #[test]
    fn sleep_is_short_only_while_something_is_pending() {
        let ms = |front, copy, wait: Option<u64>| {
            tick_sleep(front, copy, wait.map(Duration::from_millis)).as_millis()
        };
        assert_eq!(ms(false, false, None), 50);
        assert_eq!(ms(true, false, None), 8);
        assert_eq!(ms(false, true, None), 2);
        assert_eq!(ms(true, false, Some(499)), 2);
        assert_eq!(ms(false, false, Some(500)), 8);
    }

    #[test]
    fn slug_and_cooldown_notice() {
        assert_eq!(stash_diag_slug("Soul Cores/2 é"), "soul_cores_2__");
        assert!(is_cooldown_notice(Some("Trade2 COOLING down (9m 1s)")));
        assert!(!is_cooldown_notice(Some("Refreshed 3 items")));
        assert!(!is_cooldown_notice(None));
    }

    const ALL_ON: HotkeyGate = HotkeyGate {
        poe_attached: true,
        poe_in_front: true,
        enabled: true,
        hud_visible: true,
        scene_active: true,
        copy_pending: true,
        ctrl_c_sim: true,
        hideout_key: true,
    };

    fn route(action: HotkeyAction, gate: HotkeyGate) -> HotkeyStep {
        route_hotkey(action, gate, |_, _| false)
    }

    const ACTIONS: [HotkeyAction; 15] = [
        HotkeyAction::ScanScreen,
        HotkeyAction::ToggleOverlay,
        HotkeyAction::Diagnose,
        HotkeyAction::ExactPrice,
        HotkeyAction::CheckRareClipboard,
        HotkeyAction::GoToHideout,
        HotkeyAction::CycleRepriceOverlay,
        HotkeyAction::CycleCraftStashOverlay,
        HotkeyAction::UnveilScan,
        HotkeyAction::FetchLiveComps,
        HotkeyAction::CopyItemObserved { x: 1, y: 2 },
        HotkeyAction::EquipClipboardItem { x: 1, y: 2 },
        HotkeyAction::EscapeObserved,
        HotkeyAction::MovementObserved,
        HotkeyAction::LeftClickObserved { x: 1, y: 2 },
    ];

    #[test]
    fn every_hotkey_routes_when_poe_is_focused_and_the_overlay_is_on() {
        use HotkeyStep::*;
        assert_eq!(
            ACTIONS.map(|a| route(a, ALL_ON)),
            [
                ScanScreen,
                ToggleOverlay,
                Diagnose,
                Ignore, // Alt+D has no handler in the worker
                CheckRareClipboard,
                GoToHideout,
                CycleRepriceOverlay,
                CycleCraftStashOverlay,
                UnveilScan,
                FetchLiveComps,
                CopyItem { x: 1, y: 2 },
                EquipClipboardItem { x: 1, y: 2 },
                Clear("escape"),
                Clear("movement"),
                Clear("click_outside"),
            ]
        );
    }

    #[test]
    fn only_the_overlay_toggle_works_while_poe_is_not_focused() {
        let gate = HotkeyGate {
            poe_in_front: false,
            ..ALL_ON
        };
        for a in ACTIONS {
            let want = if a == HotkeyAction::ToggleOverlay {
                HotkeyStep::ToggleOverlay
            } else {
                HotkeyStep::Ignore
            };
            assert_eq!(route(a, gate), want, "{a:?}");
        }
        let detached = HotkeyGate {
            poe_attached: false,
            ..gate
        };
        assert_eq!(
            route(HotkeyAction::ToggleOverlay, detached),
            HotkeyStep::Ignore
        );
    }

    #[test]
    fn a_paused_overlay_ignores_drawing_keys_only() {
        let gate = HotkeyGate {
            enabled: false,
            ..ALL_ON
        };
        let ignored: Vec<_> = ACTIONS
            .into_iter()
            .filter(|a| route(*a, gate) == HotkeyStep::Ignore)
            .collect();
        assert_eq!(
            ignored,
            [
                HotkeyAction::ScanScreen,
                HotkeyAction::ExactPrice,
                HotkeyAction::CycleRepriceOverlay,
                HotkeyAction::CycleCraftStashOverlay,
                HotkeyAction::UnveilScan,
                HotkeyAction::FetchLiveComps,
                HotkeyAction::EquipClipboardItem { x: 1, y: 2 },
            ]
        );
    }

    #[test]
    fn dismiss_keys_need_something_to_dismiss() {
        let idle = HotkeyGate {
            hud_visible: false,
            scene_active: false,
            copy_pending: false,
            ..ALL_ON
        };
        let click = HotkeyAction::LeftClickObserved { x: 1, y: 2 };
        for a in [
            HotkeyAction::EscapeObserved,
            HotkeyAction::MovementObserved,
            click,
        ] {
            assert_eq!(route(a, idle), HotkeyStep::Ignore, "{a:?}");
        }
        assert_eq!(
            route(HotkeyAction::FetchLiveComps, idle),
            HotkeyStep::Ignore
        );

        // A pending Ctrl+C is cancelled by Esc and movement, but not by a click.
        let pending = HotkeyGate {
            copy_pending: true,
            ..idle
        };
        assert_eq!(
            route(HotkeyAction::EscapeObserved, pending),
            HotkeyStep::Clear("escape")
        );
        assert_eq!(
            route(HotkeyAction::MovementObserved, pending),
            HotkeyStep::Clear("movement")
        );
        assert_eq!(route(click, pending), HotkeyStep::Ignore);

        // An active scene alone is enough for a click, unless the click lands on a panel.
        let scene = HotkeyGate {
            scene_active: true,
            ..idle
        };
        assert_eq!(route(click, scene), HotkeyStep::Clear("click_outside"));
        assert_eq!(
            route_hotkey(click, scene, |x, y| (x, y) == (1, 2)),
            HotkeyStep::Ignore
        );
    }

    #[test]
    fn the_hideout_key_needs_its_setting() {
        let gate = HotkeyGate {
            hideout_key: false,
            ..ALL_ON
        };
        assert_eq!(route(HotkeyAction::GoToHideout, gate), HotkeyStep::Ignore);
    }

    #[test]
    fn ctrl_v_needs_the_item_sim_setting() {
        let gate = HotkeyGate {
            ctrl_c_sim: false,
            ..ALL_ON
        };
        assert_eq!(
            route(HotkeyAction::EquipClipboardItem { x: 0, y: 0 }, gate),
            HotkeyStep::Ignore
        );
    }
}
