//! Cross-process Trade2 rate-limit pacing (`trade2_rate_limit.json`), atomic lockfile
//! (`trade2_rate_limit.lock` with >15s stale recovery & RAII `Drop`), multi-window GGG header
//! parsing, enforced `min_pace_ms`, and configurable 65s resumable warm waits.

#![forbid(unsafe_code)]

use crate::live_comps::{load_trade2_rate_limit, save_trade2_rate_limit};
use crate::live_surface::types::now_epoch_millis;
use anyhow::{Result, bail};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Default max wait (30s) for interactive single Trade2 lookups.
pub const INTERACTIVE_RATE_LIMIT_MAX_WAIT_MS: u64 = 30_000;

/// Resumable max wait (65s) during explicit `warm_slot_surface` runs so GGG's 60s sliding
/// window never aborts a slot warm mid-flight at 2/7 tags.
pub const WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS: u64 = 65_000;

/// Minimum spacing (5.0s) between Trade2 `/search` POSTs during surface warming so unauth IP
/// buckets stay calm alongside browser traffic.
pub const WARM_SEARCH_MIN_PACE_MS: u64 = 5_000;

/// Minimum spacing (3.6s) between Trade2 `/fetch` GETs during surface warming so back-to-back
/// multi-slot warming stays safely below GGG's `50/300s` & unauth edge fetch burst limits (~24/90s).
pub const WARM_FETCH_MIN_PACE_MS: u64 = 3_600;

/// Rolling 5-minute window (300s) used to track unauthenticated Trade2 `/fetch` budget across
/// processes (`trade2_rate_limit.json::recent_fetch_epochs_ms`).
pub const UNAUTH_FETCH_WINDOW_MS: u64 = 300_000;

/// Hard rolling cap (`<= 18` `/fetch` GETs per `300s`) preventing multi-slot warming from
/// tripping Cloudflare's unadvertised ~20-fetch/5-min unauthenticated edge 429.
pub const UNAUTH_FETCH_MAX_PER_WINDOW: usize = 18;

/// Soft rolling threshold above which `/fetch` GETs gently space out before reaching the cap.
pub const UNAUTH_FETCH_SOFT_THRESHOLD: usize = 12;

/// Gentle spacing (12s) applied to `/fetch` GETs once `recent_fetch_epochs_ms.len() >= 12`.
pub const UNAUTH_FETCH_SOFT_PACE_MS: u64 = 12_000;

/// Age threshold after which an orphaned `trade2_rate_limit.lock` is forcibly recovered.
pub const RATE_LIMIT_LOCK_STALE_SECS: u64 = 15;

const LOCK_ACQUIRE_TIMEOUT_MS: u64 = 5_000;
const LOCK_RETRY_SLEEP_MS: u64 = 20;

/// Derive the cross-process lockfile path (`trade2_rate_limit.lock`) adjacent to `rl_path`.
pub fn rate_limit_lock_path(rl_path: &Path) -> PathBuf {
    rl_path.with_extension("lock")
}

/// Lightweight RAII cross-process lockfile guard (`OpenOptions::create_new`) preventing
/// concurrent `pcb.exe` and `poe2-crafting-bench.exe` processes from racing on
/// `trade2_rate_limit.json`.
pub struct Trade2RateLimitLock {
    lock_path: PathBuf,
    acquired: bool,
}

impl Trade2RateLimitLock {
    /// Acquire `trade2_rate_limit.lock` with bounded retries and automatic recovery of stale
    /// locks older than `stale_after` (default 15s).
    pub fn acquire_with_stale(rl_path: &Path, stale_after: Duration) -> Self {
        let lock_path = rate_limit_lock_path(rl_path);
        if let Some(parent) = lock_path.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = fs::create_dir_all(parent);
        }
        let deadline = Instant::now() + Duration::from_millis(LOCK_ACQUIRE_TIMEOUT_MS);
        loop {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut f) => {
                    let _ = writeln!(
                        f,
                        "pid={} ts_ms={}",
                        std::process::id(),
                        now_epoch_millis()
                    );
                    return Self {
                        lock_path,
                        acquired: true,
                    };
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if let Ok(meta) = fs::metadata(&lock_path)
                        && let Ok(modified) = meta.modified()
                        && let Ok(elapsed) = modified.elapsed()
                        && elapsed >= stale_after
                    {
                        let _ = fs::remove_file(&lock_path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        // Best-effort fallback: never deadlock the caller forever.
                        return Self {
                            lock_path,
                            acquired: false,
                        };
                    }
                    std::thread::sleep(Duration::from_millis(LOCK_RETRY_SLEEP_MS));
                }
                Err(_) => {
                    return Self {
                        lock_path,
                        acquired: false,
                    };
                }
            }
        }
    }

    /// Acquire `trade2_rate_limit.lock` with the standard 15s stale-lock recovery threshold.
    pub fn acquire(rl_path: &Path) -> Self {
        Self::acquire_with_stale(rl_path, Duration::from_secs(RATE_LIMIT_LOCK_STALE_SECS))
    }

    /// True if this guard holds the lockfile and will remove it on drop.
    pub fn is_acquired(&self) -> bool {
        self.acquired
    }
}

impl Drop for Trade2RateLimitLock {
    fn drop(&mut self) {
        if self.acquired {
            let _ = fs::remove_file(&self.lock_path);
        }
    }
}

/// Pure GGG multi-window rate-limit parser honoring ALL rules in `x-rate-limit-rules` (`ip`,
/// `account`, etc.) and ALL `(used, max_hits, window_s)` tuples WITHOUT any artificial 12s cap.
/// Reserves 50% headroom (`used >= max_hits * 0.5`) to prevent 60s/300s sliding-window 429 bans.
pub fn parse_rate_limit_header_pairs<'a>(
    rules_hdr: Option<&str>,
    retry_after_hdr: Option<&str>,
    lookup: impl Fn(&str) -> Option<&'a str>,
) -> (Option<u64>, u64) {
    let retry_after = retry_after_hdr.and_then(|s| s.trim().parse::<u64>().ok());
    let mut pace_ms = 2200u64;

    let mut rules: Vec<String> = rules_hdr
        .map(|r| {
            r.split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if rules.is_empty() {
        rules.push("ip".to_string());
    }

    for rule in rules {
        let state_key = format!("x-rate-limit-{rule}-state");
        let limit_key = format!("x-rate-limit-{rule}");
        let (Some(st), Some(lim)) = (lookup(&state_key), lookup(&limit_key)) else {
            continue;
        };
        for (s_part, l_part) in st.split(',').zip(lim.split(',')) {
            let s_nums: Vec<u64> = s_part
                .split(':')
                .filter_map(|x| x.trim().parse().ok())
                .collect();
            let l_nums: Vec<u64> = l_part
                .split(':')
                .filter_map(|x| x.trim().parse().ok())
                .collect();
            if s_nums.len() >= 2 && l_nums.len() >= 2 && l_nums[0] > 0 {
                let used = s_nums[0];
                let max_hits = l_nums[0];
                let window_s = l_nums[1].max(1);
                let active_penalty_s = s_nums.get(2).copied().unwrap_or(0);
                if active_penalty_s > 0 {
                    pace_ms = pace_ms.max(active_penalty_s.saturating_mul(1000));
                }
                if used + 1 >= max_hits {
                    // Full window cooldown — NO 12s cap!
                    pace_ms = pace_ms.max(window_s.saturating_mul(1000));
                } else if used.saturating_mul(2) >= max_hits {
                    // Reserve 50% headroom across short (4-15s) and long (60s/300s) sliding windows.
                    let remaining = max_hits.saturating_sub(used).max(1);
                    let spread_ms = window_s.saturating_mul(1000) / remaining;
                    let avg_slot_ms = window_s.saturating_mul(1000) / max_hits;
                    let target_ms = if used.saturating_mul(10) >= max_hits.saturating_mul(8) {
                        spread_ms.max(avg_slot_ms).min(window_s.saturating_mul(1000))
                    } else {
                        avg_slot_ms
                            .saturating_mul(2)
                            .max(3000)
                            .min(window_s.saturating_mul(1000))
                    };
                    pace_ms = pace_ms.max(target_ms);
                }
            }
        }
    }
    (retry_after, pace_ms)
}

pub(crate) fn parse_rate_limit_headers(headers: &ureq::http::HeaderMap) -> (Option<u64>, u64) {
    let rules_hdr = headers
        .get("x-rate-limit-rules")
        .and_then(|v| v.to_str().ok());
    let retry_hdr = headers.get("retry-after").and_then(|v| v.to_str().ok());
    parse_rate_limit_header_pairs(rules_hdr, retry_hdr, |k| {
        headers.get(k).and_then(|v| v.to_str().ok())
    })
}

/// Atomically inspect `trade2_rate_limit.json` under `trade2_rate_limit.lock`, reserve the next
/// request slot honoring `min_pace_ms`, release the lock, and sleep if a wait `<= max_wait_ms` is
/// required. Returns the actual wait duration in milliseconds.
///
/// - Enforces `min_pace_ms` between consecutive calls across both same-process and cross-process
///   callers (`pcb.exe` & `poe2-crafting-bench.exe`).
/// - Rejects waits exceeding `max_wait_ms` (`30s` interactive / `65s` during `warm_slot_surface`).
pub fn wait_for_rate_limit_with_max(
    rl_path: &Path,
    min_pace_ms: u64,
    max_wait_ms: u64,
) -> Result<u64> {
    let wait_ms = {
        let _lock = Trade2RateLimitLock::acquire(rl_path);
        let mut rl = load_trade2_rate_limit(rl_path);
        let now_ms = now_epoch_millis();

        if rl.retry_after_epoch_ms > now_ms {
            let rem_ms = rl.retry_after_epoch_ms - now_ms;
            if rem_ms > max_wait_ms {
                bail!(
                    "HTTP 429 cooldown ({}s remaining)",
                    rem_ms.div_ceil(1000)
                );
            }
        }
        let target_ms = rl.retry_after_epoch_ms.max(rl.next_allowed_epoch_ms);
        let wait_ms = target_ms.saturating_sub(now_ms);
        if wait_ms > max_wait_ms {
            if rl.retry_after_epoch_ms >= rl.next_allowed_epoch_ms {
                bail!(
                    "HTTP 429 cooldown ({}s remaining)",
                    wait_ms.div_ceil(1000)
                );
            }
            bail!(
                "Trade2 rate-limit window cooldown ({}s remaining)",
                wait_ms.div_ceil(1000)
            );
        }

        // Reserve our slot under the lock so back-to-back calls (and concurrent processes)
        // ALWAYS honor `min_pace_ms` even before the HTTP response headers return!
        let ready_at_ms = now_ms.saturating_add(wait_ms);
        if min_pace_ms > 0 {
            rl.next_allowed_epoch_ms = rl
                .next_allowed_epoch_ms
                .max(ready_at_ms.saturating_add(min_pace_ms));
            save_trade2_rate_limit(rl_path, &rl);
        }
        wait_ms
    };

    if wait_ms > 0 {
        std::thread::sleep(Duration::from_millis(wait_ms));
    }
    Ok(wait_ms)
}

/// Interactive single-call rate-limit wait (30s cap, honoring `min_pace_ms`).
pub fn wait_for_rate_limit(rl_path: &Path, min_pace_ms: u64) -> Result<()> {
    let _ = wait_for_rate_limit_with_max(rl_path, min_pace_ms, INTERACTIVE_RATE_LIMIT_MAX_WAIT_MS)?;
    Ok(())
}

/// Atomically enforce BOTH `wait_for_rate_limit_with_max` AND the rolling 300s unauthenticated
/// `/fetch` budget (`<= 18` fetches per `300s`, gentle 12s spacing above `12`, waiting cleanly up
/// to `max_wait_ms` when full) under `Trade2RateLimitLock`.
pub fn wait_for_fetch_rate_limit_with_max(
    rl_path: &Path,
    min_pace_ms: u64,
    max_wait_ms: u64,
) -> Result<u64> {
    let wait_ms = {
        let _lock = Trade2RateLimitLock::acquire(rl_path);
        let mut rl = load_trade2_rate_limit(rl_path);
        let now_ms = now_epoch_millis();

        // Prune expired timestamps older than 300s (and guard against future clock skew > 300s).
        rl.recent_fetch_epochs_ms.retain(|&ts| {
            now_ms.saturating_sub(ts) < UNAUTH_FETCH_WINDOW_MS
                && ts <= now_ms.saturating_add(UNAUTH_FETCH_WINDOW_MS)
        });
        rl.recent_fetch_epochs_ms.sort_unstable();

        if rl.retry_after_epoch_ms > now_ms {
            let rem_ms = rl.retry_after_epoch_ms - now_ms;
            if rem_ms > max_wait_ms {
                bail!("HTTP 429 cooldown ({}s remaining)", rem_ms.div_ceil(1000));
            }
        }

        let base_target_ms = rl.retry_after_epoch_ms.max(rl.next_allowed_epoch_ms);
        let budget_target_ms = if rl.recent_fetch_epochs_ms.len() >= UNAUTH_FETCH_MAX_PER_WINDOW {
            let expire_idx = rl.recent_fetch_epochs_ms.len() - UNAUTH_FETCH_MAX_PER_WINDOW;
            rl.recent_fetch_epochs_ms[expire_idx]
                .saturating_add(UNAUTH_FETCH_WINDOW_MS)
                .saturating_add(250)
        } else if rl.recent_fetch_epochs_ms.len() >= UNAUTH_FETCH_SOFT_THRESHOLD {
            rl.recent_fetch_epochs_ms
                .last()
                .copied()
                .unwrap_or(0)
                .saturating_add(UNAUTH_FETCH_SOFT_PACE_MS)
        } else {
            0
        };

        let target_ms = base_target_ms.max(budget_target_ms);
        let wait_ms = target_ms.saturating_sub(now_ms);
        if wait_ms > max_wait_ms {
            if budget_target_ms > base_target_ms {
                bail!(
                    "Trade2 rolling 300s unauth fetch budget full ({}s remaining)",
                    wait_ms.div_ceil(1000)
                );
            }
            if rl.retry_after_epoch_ms >= rl.next_allowed_epoch_ms {
                bail!("HTTP 429 cooldown ({}s remaining)", wait_ms.div_ceil(1000));
            }
            bail!(
                "Trade2 rate-limit window cooldown ({}s remaining)",
                wait_ms.div_ceil(1000)
            );
        }

        let ready_at_ms = now_ms.saturating_add(wait_ms);
        rl.recent_fetch_epochs_ms.push(ready_at_ms);
        let eff_pace = if rl.recent_fetch_epochs_ms.len() > UNAUTH_FETCH_SOFT_THRESHOLD {
            min_pace_ms.max(UNAUTH_FETCH_SOFT_PACE_MS)
        } else {
            min_pace_ms
        };
        if eff_pace > 0 {
            rl.next_allowed_epoch_ms = rl
                .next_allowed_epoch_ms
                .max(ready_at_ms.saturating_add(eff_pace));
        }
        save_trade2_rate_limit(rl_path, &rl);
        wait_ms
    };

    if wait_ms > 0 {
        std::thread::sleep(Duration::from_millis(wait_ms));
    }
    Ok(wait_ms)
}

/// Atomically update `trade2_rate_limit.json` under `trade2_rate_limit.lock` after receiving
/// GGG Trade2 response headers.
pub fn record_pace(rl_path: &Path, pace_ms: u64, retry_after_secs: Option<u64>) {
    let _lock = Trade2RateLimitLock::acquire(rl_path);
    let now_ms = now_epoch_millis();
    let mut rl = load_trade2_rate_limit(rl_path);
    rl.next_allowed_epoch_ms = rl.next_allowed_epoch_ms.max(now_ms.saturating_add(pace_ms));
    if let Some(secs) = retry_after_secs {
        rl.retry_after_epoch_ms = rl
            .retry_after_epoch_ms
            .max(now_ms.saturating_add(secs.saturating_mul(1000)));
    }
    save_trade2_rate_limit(rl_path, &rl);
}
