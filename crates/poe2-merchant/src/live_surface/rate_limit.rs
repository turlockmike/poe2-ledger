//! Cross-process Trade2 rate-limit pacing (`trade2_rate_limit.json`), atomic lockfile
//! (`trade2_rate_limit.lock` with >15s stale recovery & RAII `Drop`), multi-rule GGG header
//! parsing (`x-rate-limit-rules` + `ip`/`account` fallback), strict sliding-window caps for
//! BOTH `/api/trade2/search` (`<= 3/12s`, `<= 9/65s`, `<= 30/310s`, `>= 4.5s` spacing) and
//! `/api/trade2/fetch` (`<= 14/305s`, `>= 2.5s` spacing), and atomic `+5s` 429 cooldown
//! persistence shared across every crate, thread, and process.

#![forbid(unsafe_code)]

use crate::live_comps::Trade2RateLimitState;
use crate::live_surface::types::now_epoch_millis;
use crate::sheet::atomic_write_bytes;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Cross-process Trade2 rate-limit state with independent `/search` and `/fetch` pacing windows
/// (`next_search_allowed_epoch_ms` and `next_fetch_allowed_epoch_ms`) plus backwards-compatible
/// fallback to legacy `next_allowed_epoch_ms`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SplitTrade2RateLimitState {
    #[serde(default)]
    next_allowed_epoch_ms: u64,
    #[serde(default)]
    next_search_allowed_epoch_ms: u64,
    #[serde(default)]
    next_fetch_allowed_epoch_ms: u64,
    #[serde(default)]
    retry_after_epoch_ms: u64,
    #[serde(default)]
    recent_search_epochs_ms: Vec<u64>,
    #[serde(default)]
    recent_fetch_epochs_ms: Vec<u64>,
}

impl SplitTrade2RateLimitState {
    #[inline]
    fn effective_search_allowed_ms(&self) -> u64 {
        if self.next_search_allowed_epoch_ms > 0 {
            self.next_search_allowed_epoch_ms
        } else if self.next_fetch_allowed_epoch_ms == 0 {
            self.next_allowed_epoch_ms
        } else {
            0
        }
    }

    #[inline]
    fn effective_fetch_allowed_ms(&self) -> u64 {
        if self.next_fetch_allowed_epoch_ms > 0 {
            self.next_fetch_allowed_epoch_ms
        } else if self.next_search_allowed_epoch_ms == 0 {
            self.next_allowed_epoch_ms
        } else {
            0
        }
    }
}

fn load_split_rate_limit(path: &Path) -> SplitTrade2RateLimitState {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_split_rate_limit(path: &Path, state: &SplitTrade2RateLimitState) {
    if let Ok(bytes) = serde_json::to_vec(state) {
        let _ = atomic_write_bytes(path, &bytes);
    }
}

/// Default max wait (30s) for interactive single Trade2 lookups.
pub const INTERACTIVE_RATE_LIMIT_MAX_WAIT_MS: u64 = 30_000;

/// Resumable max wait (65s) during explicit `warm_slot_surface` runs so GGG's 60s sliding
/// window never aborts a slot warm mid-flight at 2/7 tags.
pub const WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS: u64 = 65_000;

/// Hard minimum spacing (4.5s) between ANY two Trade2 `/api/trade2/search` POSTs across all
/// threads and processes (keeps max burst pace <= 13.3/min, well below GGG's 15/60s IP bucket).
pub const SEARCH_MIN_PACE_MS: u64 = 4_500;

/// Short Trade2 `/search` sliding window (12s) — leaves headroom below GGG's 5/10s IP bucket.
pub const SEARCH_SHORT_WINDOW_MS: u64 = 12_000;
/// Maximum Trade2 `/search` requests permitted within [`SEARCH_SHORT_WINDOW_MS`] (12s).
pub const SEARCH_SHORT_MAX_HITS: usize = 3;

/// Medium Trade2 `/search` sliding window (65s) — leaves headroom below GGG's 15/60s IP bucket.
pub const SEARCH_MID_WINDOW_MS: u64 = 65_000;
/// Maximum Trade2 `/search` requests permitted within [`SEARCH_MID_WINDOW_MS`] (65s).
pub const SEARCH_MID_MAX_HITS: usize = 9;

/// Long Trade2 `/search` sliding window (310s) — leaves 50% headroom below GGG's 60/300s IP
/// bucket so a 600s search IP penalty can never be tripped even alongside browser / overlay apps.
pub const SEARCH_LONG_WINDOW_MS: u64 = 310_000;
/// Maximum Trade2 `/search` requests permitted within [`SEARCH_LONG_WINDOW_MS`] (310s).
pub const SEARCH_LONG_MAX_HITS: usize = 30;

/// Minimum spacing (5.0s) between Trade2 `/search` POSTs during surface warming so unauth IP
/// buckets stay calm alongside browser traffic.
pub const WARM_SEARCH_MIN_PACE_MS: u64 = 5_000;

/// Hard minimum spacing (2.5s) between ANY two Trade2 `/api/trade2/fetch` GETs across all
/// threads and processes.
pub const FETCH_MIN_PACE_MS: u64 = 2_500;

/// Minimum spacing (3.6s) between Trade2 `/fetch` GETs during surface warming so back-to-back
/// multi-slot warming stays safely below GGG's `50/300s` & unauth edge fetch burst limits.
pub const WARM_FETCH_MIN_PACE_MS: u64 = 3_600;

/// Rolling 305-second window used to track unauthenticated Trade2 `/fetch` budget across
/// processes (`trade2_rate_limit.json::recent_fetch_epochs_ms`).
pub const UNAUTH_FETCH_WINDOW_MS: u64 = 305_000;

/// Hard rolling cap (`<= 14` `/fetch` GETs per `305s`) preventing multi-slot warming and stash
/// syncs from tripping Cloudflare's unadvertised unauthenticated edge 429.
pub const UNAUTH_FETCH_MAX_PER_WINDOW: usize = 14;

/// Soft rolling threshold above which `/fetch` GETs gently space out before reaching the cap.
pub const UNAUTH_FETCH_SOFT_THRESHOLD: usize = 10;

/// Gentle spacing (12s) applied to `/fetch` GETs once `recent_fetch_epochs_ms.len() >= 10`.
pub const UNAUTH_FETCH_SOFT_PACE_MS: u64 = 12_000;

/// Safety margin added onto every HTTP 429 `Retry-After` cooldown persisted to disk.
pub const RETRY_AFTER_SAFETY_MARGIN_SECS: u64 = 5;

/// Maximum `Retry-After` duration (seconds) eligible for a single in-call retry; anything above
/// 60s fails fast immediately after persisting `retry_after_epoch_ms` so zero workers extend a ban.
pub const MAX_RETRYABLE_429_SECS: u64 = 60;

/// Threshold (seconds) above which UI/workers surface a calm cached-sheet cooldown notice instead
/// of firing new Trade2 sync requests.
pub const LONG_COOLDOWN_THRESHOLD_SECS: u64 = 45;

/// Age threshold after which an orphaned `trade2_rate_limit.lock` is forcibly recovered.
pub const RATE_LIMIT_LOCK_STALE_SECS: u64 = 15;

const LOCK_ACQUIRE_TIMEOUT_MS: u64 = 5_000;
const LOCK_RETRY_SLEEP_MS: u64 = 20;
const WINDOW_RELEASE_BUFFER_MS: u64 = 250;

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
/// `account`, `client`, etc. — falling back to both `ip` and `account` when `x-rate-limit-rules`
/// is omitted) and ALL `(used, max_hits, window_s)` tuples WITHOUT any artificial 12s cap.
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
        rules.push("account".to_string());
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
                    // Honor full short/mid windows (10s/60s/300s/600s — NO 12s cap!), while
                    // capping multi-hour sliding windows (e.g. 10800s 3h or 21600s 6h) to 600s
                    // because the oldest hit rolls off far sooner than the full multi-hour span.
                    // Explicit `active_penalty_s` / `Retry-After` is still honored uncapped above.
                    let near_limit_s = if window_s > 600 { 600 } else { window_s };
                    pace_ms = pace_ms.max(near_limit_s.saturating_mul(1000));
                } else if used.saturating_mul(2) >= max_hits {
                    // Reserve 50% headroom across short (4-15s) and mid (60s/300s) sliding windows;
                    // cap proactive pacing on multi-hour windows so 50% of a 6h quota doesn't stall
                    // normal queries for minutes.
                    let remaining = max_hits.saturating_sub(used).max(1);
                    let cap_ms = if window_s > 600 {
                        30_000
                    } else {
                        window_s.saturating_mul(1000)
                    };
                    let spread_ms = window_s.saturating_mul(1000) / remaining;
                    let avg_slot_ms = window_s.saturating_mul(1000) / max_hits;
                    let target_ms = if used.saturating_mul(10) >= max_hits.saturating_mul(8) {
                        spread_ms.max(avg_slot_ms).min(cap_ms)
                    } else {
                        avg_slot_ms.saturating_mul(2).max(3000).min(cap_ms)
                    };
                    pace_ms = pace_ms.max(target_ms);
                }
            }
        }
    }
    (retry_after, pace_ms)
}

/// Parse GGG `x-rate-limit-*` and `retry-after` headers from a `ureq` response `HeaderMap`.
pub fn parse_rate_limit_headers(headers: &ureq::http::HeaderMap) -> (Option<u64>, u64) {
    let rules_hdr = headers
        .get("x-rate-limit-rules")
        .and_then(|v| v.to_str().ok());
    let retry_hdr = headers.get("retry-after").and_then(|v| v.to_str().ok());
    parse_rate_limit_header_pairs(rules_hdr, retry_hdr, |k| {
        headers.get(k).and_then(|v| v.to_str().ok())
    })
}

/// Pure deterministic search sliding-window planner used by [`wait_for_rate_limit_with_max`] and
/// [`wait_for_search_rate_limit_with_max`]. Prunes expired `recent_search_epochs_ms` (>310s),
/// computes the earliest safe epoch-ms satisfying `retry_after_epoch_ms`, `next_allowed_epoch_ms`,
/// `min_pace_ms`, and ALL three sliding windows (`<= 3/12s`, `<= 9/65s`, `<= 30/310s`) via exact
/// fixed-point iteration, and returns `(wait_ms, reason_label)`.
pub fn plan_search_slot_at(
    rl: &mut Trade2RateLimitState,
    now_ms: u64,
    min_pace_ms: u64,
) -> (u64, &'static str) {
    rl.recent_search_epochs_ms.retain(|&ts| {
        now_ms.saturating_sub(ts) < SEARCH_LONG_WINDOW_MS
            && ts <= now_ms.saturating_add(SEARCH_LONG_WINDOW_MS)
    });
    rl.recent_search_epochs_ms.sort_unstable();

    let mut candidate_ms = now_ms
        .max(rl.retry_after_epoch_ms)
        .max(rl.next_allowed_epoch_ms);
    let mut reason = if rl.retry_after_epoch_ms > now_ms
        && rl.retry_after_epoch_ms >= rl.next_allowed_epoch_ms
    {
        "HTTP 429 cooldown"
    } else {
        "Trade2 rate-limit window cooldown"
    };

    if min_pace_ms > 0
        && let Some(&last_ts) = rl.recent_search_epochs_ms.last()
    {
        let spacing_target = last_ts.saturating_add(min_pace_ms);
        if spacing_target > candidate_ms {
            candidate_ms = spacing_target;
            reason = "Trade2 search spacing cooldown";
        }
    }

    const WINDOWS: [(usize, u64); 3] = [
        (SEARCH_SHORT_MAX_HITS, SEARCH_SHORT_WINDOW_MS),
        (SEARCH_MID_MAX_HITS, SEARCH_MID_WINDOW_MS),
        (SEARCH_LONG_MAX_HITS, SEARCH_LONG_WINDOW_MS),
    ];

    for _ in 0..=WINDOWS.len() {
        let prev = candidate_ms;
        for &(max_hits, window_ms) in &WINDOWS {
            let active_count = rl
                .recent_search_epochs_ms
                .iter()
                .filter(|&&ts| ts.saturating_add(window_ms) > candidate_ms)
                .count();
            if active_count >= max_hits
                && let Some(&oldest_active) = rl
                    .recent_search_epochs_ms
                    .iter()
                    .filter(|&&ts| ts.saturating_add(window_ms) > candidate_ms)
                    .nth(active_count - max_hits)
            {
                let win_target = oldest_active
                    .saturating_add(window_ms)
                    .saturating_add(WINDOW_RELEASE_BUFFER_MS);
                if win_target > candidate_ms {
                    candidate_ms = win_target;
                    reason = "Trade2 search sliding-window cooldown";
                }
            }
        }
        if candidate_ms == prev {
            break;
        }
    }

    (candidate_ms.saturating_sub(now_ms), reason)
}

/// Atomically inspect `trade2_rate_limit.json` under `trade2_rate_limit.lock`, enforce
/// `retry_after_epoch_ms`, `next_search_allowed_epoch_ms` (with legacy `next_allowed_epoch_ms`
/// fallback), `min_pace_ms`, AND the cross-process search sliding windows (`<= 3/12s`,
/// `<= 9/65s`, `<= 30/310s`), reserve the next search slot, release the lock, and sleep if a wait
/// `<= max_wait_ms` is required.
pub fn wait_for_rate_limit_with_max(
    rl_path: &Path,
    min_pace_ms: u64,
    max_wait_ms: u64,
) -> Result<u64> {
    let wait_ms = {
        let _lock = Trade2RateLimitLock::acquire(rl_path);
        let mut s = load_split_rate_limit(rl_path);
        let now_ms = now_epoch_millis();

        if s.retry_after_epoch_ms > now_ms {
            let rem_ms = s.retry_after_epoch_ms - now_ms;
            if rem_ms > max_wait_ms {
                bail!("HTTP 429 cooldown ({}s remaining)", rem_ms.div_ceil(1000));
            }
        }

        let mut view = Trade2RateLimitState {
            next_allowed_epoch_ms: s.effective_search_allowed_ms(),
            retry_after_epoch_ms: s.retry_after_epoch_ms,
            recent_search_epochs_ms: std::mem::take(&mut s.recent_search_epochs_ms),
            recent_fetch_epochs_ms: Vec::new(),
        };
        let (wait_ms, reason) = plan_search_slot_at(&mut view, now_ms, min_pace_ms);
        s.recent_search_epochs_ms = view.recent_search_epochs_ms;
        if wait_ms > max_wait_ms {
            bail!("{reason} ({}s remaining)", wait_ms.div_ceil(1000));
        }

        // Reserve our slot under the lock so back-to-back calls (and concurrent processes)
        // ALWAYS honor `min_pace_ms` and all 3 sliding windows before the HTTP response returns!
        // Only updates `next_search_allowed_epoch_ms` (+ legacy `next_allowed_epoch_ms` mirror)
        // so `/search` pacing NEVER stalls `/fetch`.
        let ready_at_ms = now_ms.saturating_add(wait_ms);
        s.recent_search_epochs_ms.push(ready_at_ms);
        if min_pace_ms > 0 {
            let next_search = s
                .effective_search_allowed_ms()
                .max(ready_at_ms.saturating_add(min_pace_ms));
            s.next_search_allowed_epoch_ms = next_search;
            s.next_allowed_epoch_ms = next_search;
        }
        save_split_rate_limit(rl_path, &s);
        wait_ms
    };

    if wait_ms > 0 {
        std::thread::sleep(Duration::from_millis(wait_ms));
    }
    Ok(wait_ms)
}

/// Cross-process guard for EVERY Trade2 `POST /api/trade2/search/poe2/{league}` call.
/// Enforces `>= 4,500 ms` spacing AND `<= 3/12s`, `<= 9/65s`, `<= 30/310s` sliding windows under
/// `trade2_rate_limit.lock`.
pub fn wait_for_search_rate_limit_with_max(rl_path: &Path, max_wait_ms: u64) -> Result<u64> {
    wait_for_rate_limit_with_max(rl_path, SEARCH_MIN_PACE_MS, max_wait_ms)
}

/// Interactive single-call rate-limit wait (30s cap, honoring `min_pace_ms`).
pub fn wait_for_rate_limit(rl_path: &Path, min_pace_ms: u64) -> Result<()> {
    let _ = wait_for_rate_limit_with_max(rl_path, min_pace_ms, INTERACTIVE_RATE_LIMIT_MAX_WAIT_MS)?;
    Ok(())
}

/// Pure fetch-budget wait calculation shared by [`fetch_budget_wait_ms`],
/// [`preflight_fetch_budget_with_max`], and [`wait_for_fetch_rate_limit_with_max`].
fn compute_fetch_wait_ms(
    recent_fetches: &[u64],
    retry_after_epoch_ms: u64,
    fetch_allowed_epoch_ms: u64,
    min_pace_ms: u64,
    now_ms: u64,
) -> (u64, &'static str) {
    let eff_min_pace_ms = min_pace_ms.max(FETCH_MIN_PACE_MS);
    let mut active: Vec<u64> = recent_fetches
        .iter()
        .copied()
        .filter(|&ts| {
            now_ms.saturating_sub(ts) < UNAUTH_FETCH_WINDOW_MS
                && ts <= now_ms.saturating_add(UNAUTH_FETCH_WINDOW_MS)
        })
        .collect();
    active.sort_unstable();

    let base_target_ms = retry_after_epoch_ms.max(fetch_allowed_epoch_ms);
    let spacing_target_ms = active
        .last()
        .copied()
        .map(|last_ts| last_ts.saturating_add(eff_min_pace_ms))
        .unwrap_or(0);
    let budget_target_ms = if active.len() >= UNAUTH_FETCH_MAX_PER_WINDOW {
        let expire_idx = active.len() - UNAUTH_FETCH_MAX_PER_WINDOW;
        active[expire_idx]
            .saturating_add(UNAUTH_FETCH_WINDOW_MS)
            .saturating_add(WINDOW_RELEASE_BUFFER_MS)
    } else if active.len() >= UNAUTH_FETCH_SOFT_THRESHOLD {
        active
            .last()
            .copied()
            .unwrap_or(0)
            .saturating_add(UNAUTH_FETCH_SOFT_PACE_MS)
    } else {
        0
    };

    let target_ms = base_target_ms.max(spacing_target_ms).max(budget_target_ms);
    let wait_ms = target_ms.saturating_sub(now_ms);
    let reason = if budget_target_ms > base_target_ms.max(spacing_target_ms) {
        "Trade2 rolling 305s unauth fetch budget full"
    } else if retry_after_epoch_ms >= fetch_allowed_epoch_ms && retry_after_epoch_ms > now_ms {
        "HTTP 429 cooldown"
    } else {
        "Trade2 fetch rate-limit window cooldown"
    };
    (wait_ms, reason)
}

/// Pure pre-flight check of the rolling 305s unauthenticated `/fetch` budget & cooldown.
/// Returns `Ok(())` when a `/fetch` can proceed within `max_wait_ms`, or `Err(wait_ms)` when the
/// required wait exceeds `max_wait_ms` — letting `warm_slot_surface` abort BEFORE burning a
/// `/search` POST!
pub fn fetch_budget_wait_ms(
    state: &Trade2RateLimitState,
    now_ms: u64,
    max_wait_ms: u64,
) -> std::result::Result<(), u64> {
    let (wait_ms, _) = compute_fetch_wait_ms(
        &state.recent_fetch_epochs_ms,
        state.retry_after_epoch_ms,
        state.next_allowed_epoch_ms,
        FETCH_MIN_PACE_MS,
        now_ms,
    );
    if wait_ms > max_wait_ms {
        Err(wait_ms)
    } else {
        Ok(())
    }
}

/// Pre-flight check of `trade2_rate_limit.json` `/fetch` budget before issuing a `/search` POST,
/// honoring independent `next_fetch_allowed_epoch_ms` (never falsely tripped by `/search` spacing).
pub fn preflight_fetch_budget_with_max(
    rl_path: &Path,
    min_pace_ms: u64,
    max_wait_ms: u64,
) -> Result<()> {
    let s = load_split_rate_limit(rl_path);
    let now_ms = now_epoch_millis();
    let (wait_ms, reason) = compute_fetch_wait_ms(
        &s.recent_fetch_epochs_ms,
        s.retry_after_epoch_ms,
        s.effective_fetch_allowed_ms(),
        min_pace_ms,
        now_ms,
    );
    if wait_ms > max_wait_ms {
        bail!("{reason} ({}s remaining)", wait_ms.div_ceil(1000));
    }
    Ok(())
}

/// Atomically enforce BOTH `retry_after`/`next_fetch_allowed_epoch_ms`, `>= 2,500 ms` minimum
/// fetch spacing, AND the rolling 305s unauthenticated `/fetch` budget (`<= 14` fetches per
/// `305s`, gentle 12s spacing above `10`, waiting cleanly up to `max_wait_ms` when full) under
/// `Trade2RateLimitLock`. Never stalls `/search` pacing!
pub fn wait_for_fetch_rate_limit_with_max(
    rl_path: &Path,
    min_pace_ms: u64,
    max_wait_ms: u64,
) -> Result<u64> {
    let eff_min_pace_ms = min_pace_ms.max(FETCH_MIN_PACE_MS);
    let wait_ms = {
        let _lock = Trade2RateLimitLock::acquire(rl_path);
        let mut s = load_split_rate_limit(rl_path);
        let now_ms = now_epoch_millis();

        // Prune expired timestamps older than 305s (and guard against future clock skew > 305s).
        s.recent_fetch_epochs_ms.retain(|&ts| {
            now_ms.saturating_sub(ts) < UNAUTH_FETCH_WINDOW_MS
                && ts <= now_ms.saturating_add(UNAUTH_FETCH_WINDOW_MS)
        });
        s.recent_fetch_epochs_ms.sort_unstable();

        if s.retry_after_epoch_ms > now_ms {
            let rem_ms = s.retry_after_epoch_ms - now_ms;
            if rem_ms > max_wait_ms {
                bail!("HTTP 429 cooldown ({}s remaining)", rem_ms.div_ceil(1000));
            }
        }

        let eff_fetch_allowed = s.effective_fetch_allowed_ms();
        let (wait_ms, reason) = compute_fetch_wait_ms(
            &s.recent_fetch_epochs_ms,
            s.retry_after_epoch_ms,
            eff_fetch_allowed,
            eff_min_pace_ms,
            now_ms,
        );
        if wait_ms > max_wait_ms {
            bail!("{reason} ({}s remaining)", wait_ms.div_ceil(1000));
        }

        let ready_at_ms = now_ms.saturating_add(wait_ms);
        s.recent_fetch_epochs_ms.push(ready_at_ms);
        let eff_pace = if s.recent_fetch_epochs_ms.len() > UNAUTH_FETCH_SOFT_THRESHOLD {
            eff_min_pace_ms.max(UNAUTH_FETCH_SOFT_PACE_MS)
        } else {
            eff_min_pace_ms
        };
        s.next_fetch_allowed_epoch_ms = eff_fetch_allowed.max(ready_at_ms.saturating_add(eff_pace));
        s.next_allowed_epoch_ms = s
            .next_search_allowed_epoch_ms
            .max(s.next_fetch_allowed_epoch_ms);
        save_split_rate_limit(rl_path, &s);
        wait_ms
    };

    if wait_ms > 0 {
        std::thread::sleep(Duration::from_millis(wait_ms));
    }
    Ok(wait_ms)
}

fn record_endpoint_pace(
    rl_path: &Path,
    pace_ms: u64,
    retry_after_secs: Option<u64>,
    update_search: bool,
    update_fetch: bool,
) {
    let _lock = Trade2RateLimitLock::acquire(rl_path);
    let now_ms = now_epoch_millis();
    let mut s = load_split_rate_limit(rl_path);
    let pace_target = now_ms.saturating_add(pace_ms);
    if update_search {
        let next_s = s.effective_search_allowed_ms().max(pace_target);
        s.next_search_allowed_epoch_ms = next_s;
    }
    if update_fetch {
        let next_f = s.effective_fetch_allowed_ms().max(pace_target);
        s.next_fetch_allowed_epoch_ms = next_f;
    }
    s.next_allowed_epoch_ms = s
        .next_search_allowed_epoch_ms
        .max(s.next_fetch_allowed_epoch_ms);
    if let Some(secs) = retry_after_secs {
        let ra_ms = now_ms.saturating_add(secs.saturating_mul(1000));
        s.retry_after_epoch_ms = s.retry_after_epoch_ms.max(ra_ms);
        s.next_search_allowed_epoch_ms = s.next_search_allowed_epoch_ms.max(ra_ms);
        s.next_fetch_allowed_epoch_ms = s.next_fetch_allowed_epoch_ms.max(ra_ms);
        s.next_allowed_epoch_ms = s.next_allowed_epoch_ms.max(ra_ms);
    }
    save_split_rate_limit(rl_path, &s);
}

/// Atomically update `trade2_rate_limit.json` under `trade2_rate_limit.lock` for `/search` pacing
/// only (never stalling `/fetch` unless `retry_after_secs` is present).
pub fn record_search_pace(rl_path: &Path, pace_ms: u64, retry_after_secs: Option<u64>) {
    record_endpoint_pace(rl_path, pace_ms, retry_after_secs, true, false);
}

/// Atomically update `trade2_rate_limit.json` under `trade2_rate_limit.lock` for `/fetch` pacing
/// only (never stalling `/search` unless `retry_after_secs` is present).
pub fn record_fetch_pace(rl_path: &Path, pace_ms: u64, retry_after_secs: Option<u64>) {
    record_endpoint_pace(rl_path, pace_ms, retry_after_secs, false, true);
}

/// Atomically update `trade2_rate_limit.json` under `trade2_rate_limit.lock` after receiving
/// GGG Trade2 response headers (updates both search & fetch for backwards-compatible callers).
pub fn record_pace(rl_path: &Path, pace_ms: u64, retry_after_secs: Option<u64>) {
    record_endpoint_pace(rl_path, pace_ms, retry_after_secs, true, true);
}

fn record_endpoint_response_headers(
    rl_path: &Path,
    headers: &ureq::http::HeaderMap,
    is_429: bool,
    update_search: bool,
    update_fetch: bool,
) -> (Option<u64>, u64) {
    let (ra_opt, pace_ms) = parse_rate_limit_headers(headers);
    if is_429 {
        let raw_retry_s = ra_opt.unwrap_or(60).max(1);
        let padded_retry_s = raw_retry_s.saturating_add(RETRY_AFTER_SAFETY_MARGIN_SECS);
        record_endpoint_pace(
            rl_path,
            pace_ms.max(padded_retry_s.saturating_mul(1000)),
            Some(padded_retry_s),
            true,
            true,
        );
        (Some(raw_retry_s), pace_ms)
    } else {
        record_endpoint_pace(rl_path, pace_ms, ra_opt, update_search, update_fetch);
        (ra_opt, pace_ms)
    }
}

/// Parse GGG rate-limit headers from a `/search` response and persist `/search` pacing only
/// (or global cooldown on 429).
pub fn record_search_response_headers(
    rl_path: &Path,
    headers: &ureq::http::HeaderMap,
    is_429: bool,
) -> (Option<u64>, u64) {
    record_endpoint_response_headers(rl_path, headers, is_429, true, false)
}

/// Parse GGG rate-limit headers from a `/fetch` response and persist `/fetch` pacing only
/// (or global cooldown on 429).
pub fn record_fetch_response_headers(
    rl_path: &Path,
    headers: &ureq::http::HeaderMap,
    is_429: bool,
) -> (Option<u64>, u64) {
    record_endpoint_response_headers(rl_path, headers, is_429, false, true)
}

/// Parse ALL GGG rate-limit headers (`x-rate-limit-rules` + `ip`/`account` fallback +
/// `retry-after`) and persist `next_allowed_epoch_ms` and `retry_after_epoch_ms` (with a `+5s`
/// safety margin on any HTTP 429!) atomically under `trade2_rate_limit.lock`.
///
/// Returns `(raw_retry_after_secs, parsed_pace_ms)` where `raw_retry_after_secs` is always `Some`
/// when `is_429 == true` (defaulting to `60` when GGG omits `Retry-After`).
pub fn record_response_headers(
    rl_path: &Path,
    headers: &ureq::http::HeaderMap,
    is_429: bool,
) -> (Option<u64>, u64) {
    record_endpoint_response_headers(rl_path, headers, is_429, true, true)
}

/// Lock-free atomic read of remaining Trade2 cooldown seconds from `trade2_rate_limit.json`.
/// Safe for UI / worker pre-flight checks before issuing any Trade2 sync call.
pub fn remaining_cooldown_secs(rl_path: &Path) -> u64 {
    let s = load_split_rate_limit(rl_path);
    let now_ms = now_epoch_millis();
    let target_ms = s
        .retry_after_epoch_ms
        .max(s.next_search_allowed_epoch_ms)
        .max(s.next_fetch_allowed_epoch_ms)
        .max(s.next_allowed_epoch_ms);
    target_ms.saturating_sub(now_ms).div_ceil(1000)
}

/// Format a Trade2 cooldown duration cleanly for user-facing status notices (`"9m 42s"` / `"35s"`).
pub fn format_cooldown_duration(secs: u64) -> String {
    if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn split_search_and_fetch_pacing_do_not_cross_stall_and_legacy_falls_back() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_rl_split_{}_{}",
            std::process::id(),
            now_epoch_millis()
        ));
        let _ = fs::create_dir_all(&dir);
        let rl_path = dir.join("trade2_rate_limit.json");

        // 1. Search pace must NOT stall /fetch!
        record_search_pace(&rl_path, 45_000, None);
        preflight_fetch_budget_with_max(&rl_path, FETCH_MIN_PACE_MS, 1_000)
            .expect("/search pace must NOT stall /fetch preflight");
        let w_fetch = wait_for_fetch_rate_limit_with_max(&rl_path, FETCH_MIN_PACE_MS, 1_000)
            .expect("/search pace must NOT stall /fetch wait");
        assert_eq!(w_fetch, 0);

        // 2. Fetch pace must NOT stall /search!
        let rl_path2 = dir.join("trade2_rate_limit_2.json");
        record_fetch_pace(&rl_path2, 45_000, None);
        let w_search = wait_for_search_rate_limit_with_max(&rl_path2, 1_000)
            .expect("/fetch pace must NOT stall /search wait");
        assert_eq!(w_search, 0);

        // 3. Legacy file with ONLY `next_allowed_epoch_ms` still enforces fallback for both!
        let rl_legacy = dir.join("trade2_rate_limit_legacy.json");
        let now_ms = now_epoch_millis();
        fs::write(
            &rl_legacy,
            format!(r#"{{"next_allowed_epoch_ms":{},"retry_after_epoch_ms":0}}"#, now_ms + 45_000),
        )
        .unwrap();
        assert!(wait_for_search_rate_limit_with_max(&rl_legacy, 1_000).is_err());
        assert!(preflight_fetch_budget_with_max(&rl_legacy, FETCH_MIN_PACE_MS, 1_000).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fetch_budget_wait_ms_preflight_detects_exhausted_305s_window() {
        let now_ms = 1_800_000_000_000u64;
        let ok_state = Trade2RateLimitState {
            recent_fetch_epochs_ms: vec![now_ms - 10_000, now_ms - 5_000],
            ..Default::default()
        };
        assert_eq!(fetch_budget_wait_ms(&ok_state, now_ms, 5_000), Ok(()));

        // 14 fetches in last 60s -> oldest expires in ~245s (> 65s max_wait_ms)
        let full_state = Trade2RateLimitState {
            recent_fetch_epochs_ms: (0..UNAUTH_FETCH_MAX_PER_WINDOW)
                .map(|i| now_ms - 60_000 + (i as u64) * 3_000)
                .collect(),
            ..Default::default()
        };
        let wait = fetch_budget_wait_ms(&full_state, now_ms, WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS)
            .expect_err("14 fetches in last 60s must fail 65s preflight");
        assert!(
            wait >= 245_000,
            "expected wait >= 245,000ms for oldest fetch to expire, got {wait}ms"
        );
    }
}
