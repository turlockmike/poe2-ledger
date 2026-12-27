//! Ange session sign-in, sign-out and sales-history refresh.

use super::{AsyncSyncTasks, WebCmdCtx};
use crate::AtomicFlagGuard;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use poe2_merchant::{AngeError, ange_history_cooldown_remaining_secs};
use std::path::Path;
use std::time::{Duration, Instant};

/// Time between background sales refreshes. GGG allows 15 trade-history calls per 3 hours and
/// locks the account out for an hour after that. This uses 6, leaving room for manual refreshes,
/// sign-ins and `pcb sales`.
pub(crate) const ANGE_REFRESH_INTERVAL: Duration = Duration::from_secs(1800);

/// Minimum time between background sign-in attempts, because each one opens a browser window
/// over the game.
const AUTO_SIGN_IN_BACKOFF: Duration = Duration::from_secs(3600);

/// Whether a refresh may open the browser to renew the session. A cooldown always blocks it,
/// even for a manual refresh: the new session could not be verified.
fn may_auto_sign_in(
    has_saved_profile: bool,
    cooldown_secs: Option<u64>,
    force: bool,
    since_last_attempt: Option<Duration>,
) -> bool {
    has_saved_profile
        && cooldown_secs.is_none()
        && (force || since_last_attempt.is_none_or(|d| d >= AUTO_SIGN_IN_BACKOFF))
}

fn signed_out_status(cooldown_secs: Option<u64>) -> String {
    match cooldown_secs {
        Some(secs) => format!("Ange refresh paused: {}", AngeError::RateLimited(secs)),
        None => "Not signed in — click Sign in to PoE".into(),
    }
}

/// Sign-in can fail because verifying it ran into the rate limit; say so when that happened.
fn explain_sign_in_error(e: anyhow::Error, cache_path: &Path) -> anyhow::Error {
    match ange_history_cooldown_remaining_secs(cache_path) {
        Some(secs) => anyhow::anyhow!("{e:#}; {}", AngeError::RateLimited(secs)),
        None => e,
    }
}

impl AsyncSyncTasks {
    /// Background Ange sales history sync with automatic isolated `login_profile` session recovery.
    pub(crate) fn spawn_ange_refresh(
        &self,
        target_league: String,
        ex_per_div: f64,
        chaos_per_div: f64,
        force: bool,
    ) {
        let cache_path = poe2_merchant::ange_sales_path_under(&self.state_dir, &target_league);
        let cooldown_secs = ange_history_cooldown_remaining_secs(&cache_path);
        let initial_sid = poe2_win::credential::read_poe_session();
        let manual_out = self.ange_manually_signed_out.load(Ordering::Acquire);
        let has_saved_profile = !manual_out && poe2_win::poe_login::has_saved_login_profile();
        let since_last_attempt = self
            .ange_last_auto_refresh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|at| at.elapsed());
        let can_auto_refresh_now =
            may_auto_sign_in(has_saved_profile, cooldown_secs, force, since_last_attempt);

        if initial_sid.is_none() && !can_auto_refresh_now {
            if let Ok(mut snap) = self.web_snap.lock() {
                snap.ange_connected = false;
                snap.ange_refreshing = false;
                snap.ange_status = Some(signed_out_status(cooldown_secs));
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
        let spawn_res = std::thread::Builder::new()
            .name("poe2-ange-sales".into())
            .spawn(move || {
                let _guard = AtomicFlagGuard {
                    flag: flag_bg,
                    value_on_drop: false,
                };
                // On success the sales are already saved, so read them back with `force = false`.
                let try_profile_refresh = |lg: &str| -> Result<String, anyhow::Error> {
                    // Check again: the call that found the session expired may have used up the limit.
                    if let Some(secs) = ange_history_cooldown_remaining_secs(&cache_path) {
                        return Err(AngeError::RateLimited(secs).into());
                    }
                    if let Ok(mut ts) = last_auto_bg.lock() {
                        *ts = Some(Instant::now());
                    }
                    poe2_win::poe_login::try_auto_refresh_poe_session(
                        poe2_win::poe_login::AUTO_REFRESH_LOGIN_TIMEOUT,
                        |s| {
                            poe2_merchant::verify_and_cache_ange_session(
                                lg,
                                s,
                                ex_per_div,
                                chaos_per_div,
                                &cache_path,
                            )
                        },
                    )
                    .map_err(|e| explain_sign_in_error(e, &cache_path))
                };

                let mut force_fetch = force;
                let sid_opt = match initial_sid {
                    Some(s) => Some(s),
                    None => match try_profile_refresh(&target_league) {
                        Ok(new_sid) => {
                            tracing::info!("Auto-refreshed PoE session from saved login_profile");
                            force_fetch = false;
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
                        snap.ange_status = Some(signed_out_status(
                            ange_history_cooldown_remaining_secs(&cache_path),
                        ));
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
                    force_fetch,
                );
                if matches!(res, Err(AngeError::AuthExpired(_))) && can_auto_refresh_now {
                    match try_profile_refresh(&target_league) {
                        Ok(new_sid) => {
                            tracing::info!(
                                "Auto-recovered expired PoE session from saved login_profile"
                            );
                            res = poe2_merchant::fetch_ange_sales_with_options(
                                &target_league,
                                &new_sid,
                                ex_per_div,
                                chaos_per_div,
                                &cache_path,
                                false,
                            );
                        }
                        Err(e) => {
                            tracing::warn!(error = %format!("{e:#}"), "Auto-refresh PoE session failed");
                        }
                    }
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
                        Err(AngeError::AuthExpired(code)) => {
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
        let cache_path =
            poe2_merchant::ange_sales_path_under(&self.tasks.state_dir, self.league);
        if let Some(secs) = ange_history_cooldown_remaining_secs(&cache_path) {
            // The window could only sit there until it timed out.
            if let Ok(mut snap) = self.tasks.web_snap.lock() {
                snap.ange_status =
                    Some(format!("Can't sign in yet: {}", AngeError::RateLimited(secs)));
                snap.ange_seq = snap.ange_seq.wrapping_add(1);
            }
            return;
        }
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
            let epd = self.engine.price_book.ex_per_div;
            let cpd = self.engine.price_book.chaos_per_div;
            let spawn_res = std::thread::Builder::new()
                .name("poe2-ange-login".into())
                .spawn(move || {
                    let _guard = AtomicFlagGuard {
                        flag: flag_bg,
                        value_on_drop: false,
                    };
                    let login_res = poe2_win::poe_login::run_poe_login(|sid| {
                        poe2_merchant::verify_and_cache_ange_session(
                            &league_bg,
                            sid,
                            epd,
                            cpd,
                            &cache_path,
                        )
                    })
                    .map_err(|e| explain_sign_in_error(e, &cache_path));
                    match login_res {
                        Ok(sid) => {
                            tracing::info!(
                                league = %league_bg,
                                "isolated PoE sign-in succeeded; loading Ange sales"
                            );
                            if let Ok(mut snap) = snap_bg.lock() {
                                snap.ange_logging_in = false;
                                snap.ange_connected = true;
                                snap.ange_refreshing = true;
                                snap.ange_status = Some("Signed in — loading Ange sales...".into());
                                snap.ange_seq = snap.ange_seq.wrapping_add(1);
                            }
                            let sales_res = poe2_merchant::fetch_ange_sales_with_options(
                                &league_bg,
                                &sid,
                                epd,
                                cpd,
                                &cache_path,
                                false,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_never_opens_during_a_cooldown_and_backs_off_for_an_hour() {
        let secs = Duration::from_secs;

        // A cooldown wins over everything, including a manual refresh.
        assert!(!may_auto_sign_in(true, Some(3600), true, None));
        assert!(!may_auto_sign_in(true, Some(6), false, Some(secs(86_400))));

        // Background attempts wait an hour after the last one; the old limit was 10 minutes.
        assert!(may_auto_sign_in(true, None, false, None));
        assert!(!may_auto_sign_in(true, None, false, Some(secs(600))));
        assert!(!may_auto_sign_in(true, None, false, Some(secs(3_599))));
        assert!(may_auto_sign_in(true, None, false, Some(secs(3_600))));

        // A manual refresh skips the wait, but still needs a saved profile.
        assert!(may_auto_sign_in(true, None, true, Some(secs(1))));
        assert!(!may_auto_sign_in(false, None, true, None));
    }

    #[test]
    fn background_refresh_leaves_most_of_the_history_limit_free() {
        let calls_per_3h = 10_800 / ANGE_REFRESH_INTERVAL.as_secs();
        assert!(calls_per_3h <= 6, "{calls_per_3h} of the 15 calls GGG allows");
    }

    #[test]
    fn signed_out_status_names_the_cooldown() {
        assert!(signed_out_status(Some(1800)).contains("1800s"));
        assert!(signed_out_status(None).contains("Sign in"));
    }
}
