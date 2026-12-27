//! Passive DirectComposition HUD worker thread (`poe2-crafting-bench-worker`).
//!
//! Runs independently of the GPUI desktop UI thread so resizing or interacting with the Companion
//! window never stalls the in-game overlay. Enforces GGG Developer Policy strictly:
//! - Zero background screen-capture polling (`~`, `F8`, and `Alt+Shift+F` are 100% manual triggers).
//! - Instant zero-capture HUD dismiss on `Esc`, movement (`WASD`/arrows/`Space`), Alt-Tab, or zone change.
//! - Zero in-map screen captures (only tails `Client.txt` while inside a map).

#![cfg(windows)]

use crate::AtomicFlagGuard;
use crate::web::{CompanionSnapshot, WebCmd};
use anyhow::Result;
use poe2_core::engine::OverlayEngine;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

mod decide;
mod hotkeys;
mod item_copy;
mod overlays;
mod scans;
mod state;
pub(crate) mod surface;
mod sync;
mod worker_events;

use decide::tick_sleep;
use state::{HudWorker, WorkerConfig};

/// `last_snap_sync` value that makes the current tick publish a fresh companion snapshot.
fn resync_now() -> Instant {
    Instant::now() - Duration::from_secs(5)
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_hud_worker(
    mut engine: OverlayEngine,
    data_dir: PathBuf,
    state_dir: PathBuf,
    league: String,
    auto_detect_league: bool,
    available_leagues: Vec<String>,
    pob2_exe: Option<PathBuf>,
    build_xml: Option<PathBuf>,
    web_snap: Arc<Mutex<CompanionSnapshot>>,
    web_rx: mpsc::Receiver<WebCmd>,
    tray_handle: Option<crate::desktop::TrayHandle>,
    shutdown_flag: Arc<AtomicBool>,
    worker_done: Arc<AtomicBool>,
) -> Result<()> {
    use poe2_win::overlay::win::pump_messages;

    let _done_guard = AtomicFlagGuard {
        flag: worker_done,
        value_on_drop: true,
    };

    let mut w = HudWorker::start(
        &mut engine,
        &web_snap,
        WorkerConfig {
            data_dir,
            state_dir,
            league,
            auto_detect_league,
            available_leagues,
            pob2_exe,
            build_xml,
        },
    )?;

    loop {
        if shutdown_flag.load(Ordering::Acquire) {
            tracing::info!("shutting down PoE2 Crafting Bench worker via shutdown flag");
            let _ = w.build_req_tx.send(crate::build_worker::BuildReq::Shutdown);
            let _ = w
                .craft_req_tx
                .send(crate::craft_lab_worker::CraftLabReq::Shutdown);
            w.hud.clear();
            w.hud.release();
            return Ok(());
        }

        pump_messages();

        w.receive_leagues();
        w.apply_price_books();
        w.launch_pending_price_fetch();

        let trigger_diag = match w.drain_commands(&web_rx) {
            crate::worker_commands::DrainOutcome::Continue { trigger_diag } => trigger_diag,
            crate::worker_commands::DrainOutcome::Quit => return Ok(()),
        };

        let mut tick = w.track_window(trigger_diag);

        // Focus-gated hotkeys & zero-capture movement/dismiss observers
        for act in w.keys.poll() {
            w.on_hotkey(act, &mut tick);
        }

        w.check_focus_loss(&mut tick);
        w.poll_client_log(&mut tick);
        w.apply_clear(&tick);

        w.read_copied_item(&tick);

        w.drain_build_events(&tick);

        // Expire stale pending_craft_hud only after 15s so even deep 2-open-affix Ring/Amulet
        // solves never silently drop their Ctrl+C Direct2D HUD popup.
        const PENDING_CRAFT_HUD_TIMEOUT_MS: u64 = 15_000;
        if let Some(ref pending) = w.copy.pending_craft
            && pending.started.elapsed() >= Duration::from_millis(PENDING_CRAFT_HUD_TIMEOUT_MS)
        {
            w.copy.pending_craft = None;
        }

        w.drain_unique_comps(&tick);

        w.drain_craft_events(&tick);

        w.sync_tray(tray_handle.as_ref());

        w.capture_diagnostics(&tick);
        w.refresh_prices_if_due();
        w.refresh_ange_if_due(&tick);

        w.run_unveil_scan(&tick);
        w.run_manual_scan(&tick);
        w.publish_snapshot();
        std::thread::sleep(tick_sleep(
            tick.poe_in_front,
            w.copy.pending_copy.is_some(),
            w.copy.pending_craft.as_ref().map(|p| p.started.elapsed()),
        ));
    }
}

#[cfg(test)]
mod tests;
