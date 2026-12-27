//! Ange session sign-in, sign-out and sales-history refresh.

use super::{AsyncSyncTasks, WebCmdCtx};
use crate::AtomicFlagGuard;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

impl AsyncSyncTasks {
    /// Background Ange sales history sync with automatic isolated `login_profile` session recovery.
    pub(crate) fn spawn_ange_refresh(
        &self,
        target_league: String,
        ex_per_div: f64,
        chaos_per_div: f64,
        force: bool,
    ) {
        let initial_sid = poe2_win::credential::read_poe_session();
        let manual_out = self.ange_manually_signed_out.load(Ordering::Acquire);
        let has_saved_profile = !manual_out && poe2_win::poe_login::has_saved_login_profile();
        let can_auto_refresh_now = has_saved_profile
            && (force
                || self
                    .ange_last_auto_refresh
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(600)));

        if initial_sid.is_none() && !can_auto_refresh_now {
            if let Ok(mut snap) = self.web_snap.lock() {
                snap.ange_connected = false;
                snap.ange_refreshing = false;
                snap.ange_status = Some("Not signed in — click Sign in to PoE".into());
                snap.ange_seq = snap.ange_seq.wrapping_add(1);
            }
            return;
        }
        if self
            .ange_refresh_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        if let Ok(mut snap) = self.web_snap.lock() {
            snap.ange_connected = initial_sid.is_some();
            snap.ange_refreshing = true;
            if initial_sid.is_none() {
                snap.ange_status = Some("Auto-refreshing PoE session...".into());
            } else if force {
                snap.ange_status = Some("Refreshing Ange sales...".into());
            }
        }
        let flag_bg = Arc::clone(&self.ange_refresh_in_flight);
        let snap_bg = Arc::clone(&self.web_snap);
        let last_auto_bg = Arc::clone(&self.ange_last_auto_refresh);
        let cache_path = poe2_merchant::ange_sales_path_under(&self.state_dir, &target_league);
        let spawn_res = std::thread::Builder::new()
            .name("poe2-ange-sales".into())
            .spawn(move || {
                let _guard = AtomicFlagGuard {
                    flag: flag_bg,
                    value_on_drop: false,
                };
                let try_profile_refresh = |lg: &str| -> Result<String, anyhow::Error> {
                    if let Ok(mut ts) = last_auto_bg.lock() {
                        *ts = Some(Instant::now());
                    }
                    let verify_lg = lg.to_string();
                    poe2_win::poe_login::try_auto_refresh_poe_session(
                        poe2_win::poe_login::AUTO_REFRESH_LOGIN_TIMEOUT,
                        move |s| poe2_merchant::verify_ange_session(&verify_lg, s),
                    )
                };

                let sid_opt = match initial_sid {
                    Some(s) => Some(s),
                    None => match try_profile_refresh(&target_league) {
                        Ok(new_sid) => {
                            tracing::info!("Auto-refreshed PoE session from saved login_profile");
                            Some(new_sid)
                        }
                        Err(e) => {
                            tracing::warn!(error = %format!("{e:#}"), "Auto-refresh PoE session failed");
                            None
                        }
                    },
                };

                let Some(sid) = sid_opt else {
                    if let Ok(mut snap) = snap_bg.lock() {
                        snap.ange_connected = false;
                        snap.ange_refreshing = false;
                        snap.ange_status = Some("Not signed in — click Sign in to PoE".into());
                        snap.ange_seq = snap.ange_seq.wrapping_add(1);
                    }
                    return;
                };

                let mut res = poe2_merchant::fetch_ange_sales_with_options(
                    &target_league,
                    &sid,
                    ex_per_div,
                    chaos_per_div,
                    &cache_path,
                    force,
                );
                if matches!(res, Err(poe2_merchant::AngeError::AuthExpired(_)))
                    && can_auto_refresh_now
                    && let Ok(new_sid) = try_profile_refresh(&target_league)
                {
                    tracing::info!("Auto-recovered expired PoE session from saved login_profile");
                    res = poe2_merchant::fetch_ange_sales_with_options(
                        &target_league,
                        &new_sid,
                        ex_per_div,
                        chaos_per_div,
                        &cache_path,
                        force,
                    );
                }

                if let Ok(mut snap) = snap_bg.lock() {
                    snap.ange_refreshing = false;
                    snap.ange_seq = snap.ange_seq.wrapping_add(1);
                    match res {
                        Ok(sales_snap) => {
                            let summary = sales_snap.summarize(chrono::Utc::now());
                            snap.ange_connected = true;
                            snap.ange_status = Some(format!(
                                "Loaded {} sales ({:.1}d total)",
                                summary.total_count, summary.total_div
                            ));
                            tracing::info!(
                                count = summary.total_count,
                                total_div = summary.total_div,
                                "Ange sales refresh completed"
                            );
                        }
                        Err(poe2_merchant::AngeError::AuthExpired(code)) => {
                            snap.ange_connected = false;
                            snap.ange_status = Some(format!(
                                "Session expired (HTTP {code}) — click Sign in to PoE"
                            ));
                            tracing::warn!(code, "Ange session expired");
                        }
                        Err(e) => {
                            snap.ange_status = Some(format!("Ange refresh failed: {e:#}"));
                            tracing::warn!(error = %format!("{e:#}"), "Ange sales refresh failed");
                        }
                    }
                }
            });
        if let Err(e) = spawn_res {
            tracing::warn!(error = %format!("{e:#}"), "failed to spawn Ange sales refresh thread");
            self.ange_refresh_in_flight.store(false, Ordering::Release);
            if let Ok(mut snap) = self.web_snap.lock() {
                snap.ange_refreshing = false;
                snap.ange_status = Some(format!("Ange thread error: {e:#}"));
            }
        }
    }
}

impl WebCmdCtx<'_> {
    pub(super) fn ange_login(&mut self) {
        self.tasks
            .ange_manually_signed_out
            .store(false, Ordering::Release);
        if self
            .tasks
            .ange_login_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            if let Ok(mut snap) = self.tasks.web_snap.lock() {
                snap.ange_logging_in = true;
                snap.ange_status = Some("Waiting for sign-in...".into());
            }
            let flag_bg = Arc::clone(&self.tasks.ange_login_in_flight);
            let snap_bg = Arc::clone(&self.tasks.web_snap);
            let league_bg = self.league.clone();
            let state_dir_bg = self.tasks.state_dir.clone();
            let epd = self.engine.price_book.ex_per_div;
            let cpd = self.engine.price_book.chaos_per_div;
            let spawn_res = std::thread::Builder::new()
                .name("poe2-ange-login".into())
                .spawn(move || {
                    let _guard = AtomicFlagGuard {
                        flag: flag_bg,
                        value_on_drop: false,
                    };
                    let verify_lg = league_bg.clone();
                    let login_res = poe2_win::poe_login::run_poe_login(move |sid| {
                        poe2_merchant::verify_ange_session(&verify_lg, sid)
                    });
                    match login_res {
                        Ok(sid) => {
                            tracing::info!(
                                league = %league_bg,
                                "isolated PoE sign-in succeeded; fetching Ange sales"
                            );
                            if let Ok(mut snap) = snap_bg.lock() {
                                snap.ange_logging_in = false;
                                snap.ange_connected = true;
                                snap.ange_refreshing = true;
                                snap.ange_status = Some("Signed in — loading Ange sales...".into());
                                snap.ange_seq = snap.ange_seq.wrapping_add(1);
                            }
                            let cache_path =
                                poe2_merchant::ange_sales_path_under(&state_dir_bg, &league_bg);
                            let sales_res = poe2_merchant::fetch_ange_sales_with_options(
                                &league_bg,
                                &sid,
                                epd,
                                cpd,
                                &cache_path,
                                true,
                            );
                            if let Ok(mut snap) = snap_bg.lock() {
                                snap.ange_refreshing = false;
                                snap.ange_seq = snap.ange_seq.wrapping_add(1);
                                match sales_res {
                                    Ok(sales_snap) => {
                                        let summary = sales_snap.summarize(chrono::Utc::now());
                                        snap.ange_status = Some(format!(
                                            "Signed in · {} sales ({:.1}d)",
                                            summary.total_count, summary.total_div
                                        ));
                                    }
                                    Err(e) => {
                                        snap.ange_status =
                                            Some(format!("Signed in, sales fetch failed: {e:#}"));
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            tracing::info!(error = %format!("{e:#}"), "isolated PoE sign-in ended");
                            if let Ok(mut snap) = snap_bg.lock() {
                                snap.ange_logging_in = false;
                                snap.ange_status = Some(format!("{e:#}"));
                                snap.ange_seq = snap.ange_seq.wrapping_add(1);
                            }
                        }
                    }
                });
            if let Err(e) = spawn_res {
                tracing::warn!(error = %format!("{e:#}"), "failed to spawn Ange login thread");
                self.tasks
                    .ange_login_in_flight
                    .store(false, Ordering::Release);
                if let Ok(mut snap) = self.tasks.web_snap.lock() {
                    snap.ange_logging_in = false;
                    snap.ange_status = Some(format!("Login thread error: {e:#}"));
                }
            }
        }
    }

    pub(super) fn ange_logout(&mut self) {
        self.tasks
            .ange_manually_signed_out
            .store(true, Ordering::Release);
        if let Err(e) = poe2_win::credential::clear_poe_session() {
            tracing::warn!(error = %e, "failed to clear Windows Credential entry");
        }
        if let Ok(mut snap) = self.tasks.web_snap.lock() {
            snap.ange_connected = false;
            snap.ange_logging_in = false;
            snap.ange_refreshing = false;
            snap.ange_status = Some("Signed out".into());
            snap.ange_seq = snap.ange_seq.wrapping_add(1);
        }
    }
}
