//! Background scan of `Client.txt` for whispered trades.

use super::{CmdFlow, WebCmdCtx};
use crate::AtomicFlagGuard;
use std::sync::Arc;
use std::sync::atomic::Ordering;

impl WebCmdCtx<'_> {
    pub(super) fn scan_client_log_trades(&mut self) -> CmdFlow {
        if self
            .tasks
            .trades_scan_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let client_log_path = self
                .engine
                .client_log
                .as_ref()
                .map(|t| t.path().to_path_buf())
                .or_else(poe2_core::trades::discover_client_log_path);
            let Some(log_path) = client_log_path else {
                self.tasks
                    .trades_scan_in_flight
                    .store(false, Ordering::Release);
                if let Ok(mut snap) = self.tasks.web_snap.lock() {
                    snap.trades_scanning = false;
                    snap.trades_status =
                        Some("Client.txt not found — launch PoE2 or set POE2_CLIENT_TXT".into());
                    snap.trades_seq = snap.trades_seq.wrapping_add(1);
                }
                return CmdFlow::SkipResync;
            };
            if let Ok(mut snap) = self.tasks.web_snap.lock() {
                snap.trades_scanning = true;
                snap.trades_status = Some(format!("Scanning {}…", log_path.display()));
            }
            let snap_bg = Arc::clone(&self.tasks.web_snap);
            let flag_bg = Arc::clone(&self.tasks.trades_scan_in_flight);
            let league_bg = self.league.clone();
            let state_dir_bg = self.tasks.state_dir.clone();
            let book_bg = self.engine.price_book.clone();
            let spawn_res = std::thread::Builder::new()
                .name("poe2-trades-scan".into())
                .spawn(move || {
                    let _guard = AtomicFlagGuard {
                        flag: flag_bg,
                        value_on_drop: false,
                    };
                    let result = poe2_core::trades::sync_trades_from_client_log(
                        &log_path,
                        &league_bg,
                        &state_dir_bg,
                        &book_bg,
                    );
                    if let Ok(mut snap) = snap_bg.lock() {
                        snap.trades_scanning = false;
                        snap.trades_seq = snap.trades_seq.wrapping_add(1);
                        match result {
                            Ok(rep) => {
                                let msg = format!(
                                    "Scanned Client.txt: {} matched, +{} new ({} total)",
                                    rep.matched_trades, rep.newly_appended, rep.total_trades
                                );
                                tracing::info!(
                                    scanned_lines = rep.scanned_lines,
                                    matched = rep.matched_trades,
                                    merchant_imported = rep.merchant_imported,
                                    newly_appended = rep.newly_appended,
                                    total = rep.total_trades,
                                    "Client.txt trade sync completed"
                                );
                                snap.trades_status = Some(msg);
                            }
                            Err(e) => {
                                tracing::warn!(
                                    error = %format!("{e:#}"),
                                    "Client.txt trade sync failed"
                                );
                                snap.trades_status = Some(format!("Scan failed: {e:#}"));
                            }
                        }
                    }
                });
            if let Err(e) = spawn_res {
                tracing::warn!(error = %format!("{e:#}"), "failed to spawn trades scan thread");
                self.tasks
                    .trades_scan_in_flight
                    .store(false, Ordering::Release);
                if let Ok(mut snap) = self.tasks.web_snap.lock() {
                    snap.trades_scanning = false;
                    snap.trades_status = Some(format!("Scan thread error: {e:#}"));
                }
            }
        }
        CmdFlow::Resync
    }
}
