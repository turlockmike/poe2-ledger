//! Trade2 jobs that share the single-flight gate: recipe refresh, merchant repricer, live tabs, craft stash.

use super::{CmdFlow, WebCmdCtx};
use crate::AtomicFlagGuard;
use poe2_core::state::league_state_dir;
use std::sync::Arc;
use std::sync::atomic::Ordering;

impl WebCmdCtx<'_> {
    pub(super) fn refresh_craft_recipes(&mut self, no_cache: bool) -> CmdFlow {
        let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
            &self.tasks.state_dir,
            self.league,
        ));
        let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path);
        if no_cache && rem_cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
            tracing::info!(
                cooldown_secs = rem_cd,
                "skipping live 10-slot recipe scan while Trade2 cooldown is active"
            );
            if let Ok(mut s) = self.tasks.web_snap.lock() {
                s.trade2_cooldown_secs = rem_cd;
                if let Some(ref mut cl) = s.craft_lab {
                    cl.recipes_error = Some(format!(
                        "Trade2 cooling down ({}) — retry after cooldown",
                        poe2_merchant::format_cooldown_duration(rem_cd)
                    ));
                    cl.seq = cl.seq.saturating_add(1);
                }
            }
            return CmdFlow::SkipResync;
        }
        let _ = self
            .craft_req_tx
            .send(crate::craft_lab_worker::CraftLabReq::RefreshRecipes { no_cache });
        CmdFlow::Resync
    }

    pub(super) fn refresh_merchant_sheet(&mut self, force: bool) -> CmdFlow {
        let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
            &self.tasks.state_dir,
            self.league,
        ));
        let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path);
        if rem_cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
            if let Ok(mut snap) = self.tasks.web_snap.lock() {
                snap.trade2_cooldown_secs = rem_cd;
                snap.merchant_status = Some(format!(
                    "Trade2 cooling down ({}) — showing cached sheet",
                    poe2_merchant::format_cooldown_duration(rem_cd)
                ));
            }
            return CmdFlow::SkipResync;
        }
        if self
            .tasks
            .trade2_sync_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            if !self
                .tasks
                .merchant_refresh_in_flight
                .load(Ordering::Acquire)
                && let Ok(mut snap) = self.tasks.web_snap.lock()
            {
                snap.merchant_status = Some("Waiting — another Trade2 sync is in progress".into());
            }
            return CmdFlow::SkipResync;
        }
        if self
            .tasks
            .merchant_refresh_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            if let Ok(mut snap) = self.tasks.web_snap.lock() {
                snap.merchant_refreshing = true;
                snap.merchant_status = Some(if force {
                    "Force rescanning...".into()
                } else {
                    "Refreshing...".into()
                });
            }
            let trade_bg = Arc::clone(&self.tasks.trade);
            trade_bg.set_session_cookie(poe2_win::credential::read_poe_session());
            let snap_bg = Arc::clone(&self.tasks.web_snap);
            let flag_bg = Arc::clone(&self.tasks.merchant_refresh_in_flight);
            let trade2_gate_bg = Arc::clone(&self.tasks.trade2_sync_in_flight);
            let rl_path_bg = rl_path.clone();
            let opts = poe2_core::reprice::MerchantScanOptions {
                league: self.league.clone(),
                state_dir: self.tasks.state_dir.clone(),
                data_dir: self.tasks.data_dir.clone(),
                account_override: None,
                from_cache_only: false,
                force_rescan: force,
                min_craft_net_div: self.engine.settings.min_craft_net_div,
            };
            let spawn_res = std::thread::Builder::new()
                .name("poe2-merchant-refresh".into())
                .spawn(move || {
                    let _gate_guard = AtomicFlagGuard {
                        flag: trade2_gate_bg,
                        value_on_drop: false,
                    };
                    let _guard = AtomicFlagGuard {
                        flag: flag_bg,
                        value_on_drop: false,
                    };
                    let result = poe2_core::reprice::run_merchant_reprice_scan(
                        &opts,
                        Some(&trade_bg),
                    );
                    if let Ok(mut snap) = snap_bg.lock() {
                        snap.merchant_refreshing = false;
                        snap.merchant_seq = snap.merchant_seq.wrapping_add(1);
                        snap.trade2_cooldown_secs =
                            poe2_merchant::remaining_cooldown_secs(&rl_path_bg);
                        match result {
                            Ok(sheet) => {
                                let cut = sheet
                                    .items
                                    .iter()
                                    .filter(|i| i.is_cut())
                                    .count();
                                let raise = sheet
                                    .items
                                    .iter()
                                    .filter(|i| i.is_raise())
                                    .count();
                                let craft = sheet
                                    .items
                                    .iter()
                                    .filter(|i| i.is_craft())
                                    .count();
                                let msg = format!(
                                    "Refreshed {} items ({cut} CUT · {raise} RAISE · {craft} CRAFT)",
                                    sheet.items.len()
                                );
                                tracing::info!(
                                    items = sheet.items.len(),
                                    cut,
                                    raise,
                                    craft,
                                    "Merchant Reprice scan completed"
                                );
                                snap.merchant_status = Some(msg);
                            }
                            Err(e) => {
                                tracing::warn!(
                                    error = %format!("{e:#}"),
                                    "Merchant Reprice scan failed"
                                );
                                snap.merchant_status = Some(
                                    crate::hud_cards::format_trade2_sync_status_error(
                                        "Refresh failed",
                                        &e,
                                        &rl_path_bg,
                                    ),
                                );
                            }
                        }
                    }
                });
            if let Err(e) = spawn_res {
                tracing::warn!(error = %format!("{e:#}"), "failed to spawn merchant refresh thread");
                self.tasks
                    .merchant_refresh_in_flight
                    .store(false, Ordering::Release);
                self.tasks
                    .trade2_sync_in_flight
                    .store(false, Ordering::Release);
                if let Ok(mut snap) = self.tasks.web_snap.lock() {
                    snap.merchant_refreshing = false;
                    snap.merchant_status = Some(format!("Refresh thread error: {e:#}"));
                }
            }
        } else {
            self.tasks
                .trade2_sync_in_flight
                .store(false, Ordering::Release);
        }
        CmdFlow::Resync
    }

    pub(super) fn refresh_live_merchant_tabs(&mut self) -> CmdFlow {
        let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
            &self.tasks.state_dir,
            self.league,
        ));
        let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path);
        if rem_cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
            if let Ok(mut snap) = self.tasks.web_snap.lock() {
                snap.trade2_cooldown_secs = rem_cd;
                snap.merchant_status = Some(format!(
                    "Trade2 cooling down ({}) — showing cached sheet",
                    poe2_merchant::format_cooldown_duration(rem_cd)
                ));
            }
            return CmdFlow::SkipResync;
        }
        if self
            .tasks
            .trade2_sync_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            if !self
                .tasks
                .merchant_refresh_in_flight
                .load(Ordering::Acquire)
                && let Ok(mut snap) = self.tasks.web_snap.lock()
            {
                snap.merchant_status = Some("Waiting — another Trade2 sync is in progress".into());
            }
            return CmdFlow::SkipResync;
        }
        if self
            .tasks
            .merchant_refresh_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let acct_hint = if let Ok(mut snap) = self.tasks.web_snap.lock() {
                snap.merchant_refreshing = true;
                snap.merchant_status = Some("Syncing live Trade2 tabs...".into());
                snap.oauth_username.clone()
            } else {
                None
            };
            let snap_bg = Arc::clone(&self.tasks.web_snap);
            let flag_bg = Arc::clone(&self.tasks.merchant_refresh_in_flight);
            let trade2_gate_bg = Arc::clone(&self.tasks.trade2_sync_in_flight);
            let rl_path_bg = rl_path.clone();
            let sdir_bg = self.tasks.state_dir.clone();
            let lg_bg = self.league.clone();
            let spawn_res = std::thread::Builder::new()
                .name("poe2-merchant-tabs-refresh".into())
                .spawn(move || {
                    let _gate_guard = AtomicFlagGuard {
                        flag: trade2_gate_bg,
                        value_on_drop: false,
                    };
                    let _guard = AtomicFlagGuard {
                        flag: flag_bg,
                        value_on_drop: false,
                    };
                    // Prefer craft_stash_config.json / reprice_sheet.json first; only
                    // pass OAuth username if neither is configured yet.
                    let override_acct = if poe2_merchant::resolve_merchant_account(
                        &sdir_bg, &lg_bg, None,
                    )
                    .is_some()
                    {
                        None
                    } else {
                        acct_hint
                    };
                    let result = poe2_merchant::refresh_merchant_tabs_from_trade2(
                        &sdir_bg,
                        &lg_bg,
                        override_acct.as_deref(),
                    );
                    if let Ok(mut snap) = snap_bg.lock() {
                        snap.merchant_refreshing = false;
                        snap.merchant_seq = snap.merchant_seq.wrapping_add(1);
                        snap.trade2_cooldown_secs =
                            poe2_merchant::remaining_cooldown_secs(&rl_path_bg);
                        match result {
                            Ok(res) => {
                                let msg = format!(
                                    "Live tabs synced: {} items across {} tabs",
                                    res.fetched,
                                    res.tab_names.len()
                                );
                                tracing::info!(
                                    fetched = res.fetched,
                                    tabs = res.tab_names.len(),
                                    "Live Trade2 merchant tabs refreshed"
                                );
                                snap.merchant_status = Some(msg);
                            }
                            Err(e) => {
                                tracing::warn!(
                                    error = %format!("{e:#}"),
                                    "Live Trade2 merchant tab refresh failed"
                                );
                                snap.merchant_status =
                                    Some(crate::hud_cards::format_trade2_sync_status_error(
                                        "Tab sync failed",
                                        &e,
                                        &rl_path_bg,
                                    ));
                            }
                        }
                    }
                });
            if let Err(e) = spawn_res {
                tracing::warn!(error = %format!("{e:#}"), "failed to spawn merchant live tab refresh thread");
                self.tasks
                    .merchant_refresh_in_flight
                    .store(false, Ordering::Release);
                self.tasks
                    .trade2_sync_in_flight
                    .store(false, Ordering::Release);
                if let Ok(mut snap) = self.tasks.web_snap.lock() {
                    snap.merchant_refreshing = false;
                    snap.merchant_status = Some(format!("Tab sync thread error: {e:#}"));
                }
            }
        } else {
            self.tasks
                .trade2_sync_in_flight
                .store(false, Ordering::Release);
        }
        CmdFlow::Resync
    }

    pub(super) fn scan_craft_stash(&mut self, force: bool) -> CmdFlow {
        let rl_path = poe2_merchant::trade2_rate_limit_path(&league_state_dir(
            &self.tasks.state_dir,
            self.league,
        ));
        let rem_cd = poe2_merchant::remaining_cooldown_secs(&rl_path);
        if rem_cd > poe2_merchant::LONG_COOLDOWN_THRESHOLD_SECS {
            if let Ok(mut snap) = self.tasks.web_snap.lock() {
                snap.trade2_cooldown_secs = rem_cd;
                snap.craft_stash_status = Some(format!(
                    "Trade2 cooling down ({}) — showing cached sheet",
                    poe2_merchant::format_cooldown_duration(rem_cd)
                ));
            }
            return CmdFlow::SkipResync;
        }
        if self
            .tasks
            .trade2_sync_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            if !self
                .tasks
                .craft_stash_scan_in_flight
                .load(Ordering::Acquire)
                && let Ok(mut snap) = self.tasks.web_snap.lock()
            {
                snap.craft_stash_status =
                    Some("Waiting — another Trade2 sync is in progress".into());
            }
            return CmdFlow::SkipResync;
        }
        if self
            .tasks
            .craft_stash_scan_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            if let Ok(mut snap) = self.tasks.web_snap.lock() {
                snap.craft_stash_scanning = true;
                snap.craft_stash_status = Some(if force {
                    "Force rescanning Craft Stash...".into()
                } else {
                    "Refreshing Craft Stash...".into()
                });
            }
            let trade_bg = Arc::clone(&self.tasks.trade);
            trade_bg.set_session_cookie(poe2_win::credential::read_poe_session());
            let snap_bg = Arc::clone(&self.tasks.web_snap);
            let flag_bg = Arc::clone(&self.tasks.craft_stash_scan_in_flight);
            let trade2_gate_bg = Arc::clone(&self.tasks.trade2_sync_in_flight);
            let rl_path_bg = rl_path.clone();
            let opts = poe2_core::craft_stash::CraftStashScanOptions {
                league: self.league.clone(),
                state_dir: self.tasks.state_dir.clone(),
                data_dir: self.tasks.data_dir.clone(),
                account_override: None,
                currency_override: None,
                prices_override: None,
                from_cache_only: false,
                force_rescan: force,
                min_craft_net_div: self.engine.settings.min_craft_net_div,
            };
            let spawn_res = std::thread::Builder::new()
                .name("poe2-craft-stash-scan".into())
                .spawn(move || {
                    let _gate_guard = AtomicFlagGuard {
                        flag: trade2_gate_bg,
                        value_on_drop: false,
                    };
                    let _guard = AtomicFlagGuard {
                        flag: flag_bg,
                        value_on_drop: false,
                    };
                    let result =
                        poe2_core::craft_stash::run_craft_stash_scan(&opts, Some(&trade_bg));
                    if let Ok(mut snap) = snap_bg.lock() {
                        snap.craft_stash_scanning = false;
                        snap.craft_stash_seq = snap.craft_stash_seq.wrapping_add(1);
                        snap.trade2_cooldown_secs =
                            poe2_merchant::remaining_cooldown_secs(&rl_path_bg);
                        match result {
                            Ok(sheet) => {
                                let c = sheet
                                    .items
                                    .iter()
                                    .filter(|i| i.verdict == poe2_merchant::CraftVerdict::Craft)
                                    .count();
                                let s = sheet
                                    .items
                                    .iter()
                                    .filter(|i| i.verdict == poe2_merchant::CraftVerdict::Sell)
                                    .count();
                                let j = sheet
                                    .items
                                    .iter()
                                    .filter(|i| i.verdict == poe2_merchant::CraftVerdict::Junk)
                                    .count();
                                let msg = format!(
                                    "Scanned {} items ({c} CRAFT · {s} SELL · {j} JUNK)",
                                    sheet.items.len()
                                );
                                tracing::info!(
                                    items = sheet.items.len(),
                                    craft = c,
                                    sell = s,
                                    junk = j,
                                    "Wisdom Craft Stash scan completed"
                                );
                                snap.craft_stash_status = Some(msg);
                            }
                            Err(e) => {
                                tracing::warn!(
                                    error = %format!("{e:#}"),
                                    "Wisdom Craft Stash scan failed"
                                );
                                snap.craft_stash_status =
                                    Some(crate::hud_cards::format_trade2_sync_status_error(
                                        "Scan failed",
                                        &e,
                                        &rl_path_bg,
                                    ));
                            }
                        }
                    }
                });
            if let Err(e) = spawn_res {
                tracing::warn!(error = %format!("{e:#}"), "failed to spawn craft stash scan thread");
                self.tasks
                    .craft_stash_scan_in_flight
                    .store(false, Ordering::Release);
                self.tasks
                    .trade2_sync_in_flight
                    .store(false, Ordering::Release);
                if let Ok(mut snap) = self.tasks.web_snap.lock() {
                    snap.craft_stash_scanning = false;
                    snap.craft_stash_status = Some(format!("Scan thread error: {e:#}"));
                }
            }
        } else {
            self.tasks
                .trade2_sync_in_flight
                .store(false, Ordering::Release);
        }
        CmdFlow::Resync
    }
}
