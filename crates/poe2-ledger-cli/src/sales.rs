//! `pcb sales` & `pcb login` subcommands:
//! - `pcb login`: opens the isolated PoE2 sign-in popup (`msedge.exe` / `chrome.exe`),
//!   verifies `POESESSID` against `/api/trade2/history/{league}`, and stores it in
//!   Windows Credential Manager (`poe2-ledger/poesessid`).
//! - `pcb sales [--refresh] [--limit N] [--json]`: reads `POESESSID` from `POE_SID` or
//!   Windows Credential Manager, fetches/caches Ange Merchant sales (`ange_sales.json`),
//!   and prints Today / 24h / By Slot / Recent Sales or structured JSON.

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local, Utc};
use clap::Args;
use poe2_core::market::NinjaClient;
use poe2_merchant::{
    AngeError, AngeSale, AngeSalesSnapshot, AngeSalesSummary, ange_history_cooldown_remaining_secs,
    ange_sales_path, fetch_ange_sales_with_options, league_dir_under, load_ange_sales_cache,
    resolve_league_dir, verify_and_cache_ange_session,
};
use poe2_win::credential::{normalize_poe_session, read_poe_session};
use poe2_win::poe_login::{
    AUTO_REFRESH_LOGIN_TIMEOUT, has_saved_login_profile, run_poe_login,
    try_auto_refresh_poe_session,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[derive(Args, Debug, Clone)]
pub struct SalesArgs {
    /// Bypass the 5-minute disk cache and force a fresh `/api/trade2/history` fetch.
    #[arg(long)]
    pub refresh: bool,
    /// Maximum number of recent sales rows to display (0 = all).
    #[arg(long, default_value_t = 25)]
    pub limit: usize,
    /// League name (defaults to configured active league or "Conquerors of Wraeclast").
    #[arg(long)]
    pub league: Option<String>,
    /// Emit structured JSON to stdout for scripts and AI agents.
    #[arg(long)]
    pub json: bool,
    /// Disable automatic session refresh from the saved isolated `login_profile` when missing or expired.
    #[arg(long)]
    pub no_auto_login: bool,
}

#[derive(Args, Debug, Clone)]
pub struct LoginArgs {
    /// League name used to verify the `POESESSID` session against `/api/trade2/history/{league}`.
    #[arg(long)]
    pub league: Option<String>,
    /// Emit structured JSON confirmation (never prints the raw cookie).
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SalesCliReport {
    pub league: String,
    pub fetched_at_utc: String,
    pub cache_path: String,
    pub chaos_per_div: f64,
    pub ex_per_div: f64,
    pub summary: AngeSalesSummary,
    pub sales: Vec<AngeSale>,
}

/// Returns `(session_token, from_env)` where `from_env` is `true` when explicitly supplied via `POE_SID`.
fn resolve_poe_session_from_env_or_cred() -> Option<(String, bool)> {
    if let Ok(raw) = std::env::var("POE_SID") {
        let norm = normalize_poe_session(&raw);
        if !norm.is_empty() {
            return Some((norm, true));
        }
    }
    read_poe_session().map(|sid| (sid, false))
}

/// Read the sales, opening the browser to renew the session when it is missing or expired.
///
/// `fetch_sales` takes `(session, force)`. After a renewal it is called with `force = false`,
/// because verifying the new session already fetched and saved the sales. `cooldown_secs` is read
/// right before each renewal, since the call that found the session expired may have used up the
/// rate limit.
fn fetch_sales_with_auto_refresh<FResolve, FFetch, FCooldown, FRefresh, FCache>(
    refresh: bool,
    allow_auto_login: bool,
    resolve_session: FResolve,
    mut fetch_sales: FFetch,
    cooldown_secs: FCooldown,
    mut auto_refresh: FRefresh,
    load_cached: FCache,
) -> Result<AngeSalesSnapshot>
where
    FResolve: FnOnce() -> Option<(String, bool)>,
    FFetch: FnMut(&str, bool) -> std::result::Result<AngeSalesSnapshot, AngeError>,
    FCooldown: Fn() -> Option<u64>,
    FRefresh: FnMut() -> Result<String>,
    FCache: FnOnce() -> Option<AngeSalesSnapshot>,
{
    let mut renew_and_fetch = |fetch_sales: &mut FFetch| -> Result<AngeSalesSnapshot> {
        if let Some(secs) = cooldown_secs() {
            return Err(AngeError::RateLimited(secs).into());
        }
        let new_sid = auto_refresh()
            .context("automatic session refresh failed; run `pcb login` to sign in again")?;
        Ok(fetch_sales(&new_sid, false)?)
    };

    if let Some((sid, from_env)) = resolve_session() {
        match fetch_sales(&sid, refresh) {
            Ok(snap) => return Ok(snap),
            Err(AngeError::AuthExpired(code)) if !from_env && allow_auto_login => {
                return renew_and_fetch(&mut fetch_sales)
                    .with_context(|| format!("PoE session expired (HTTP {code})"));
            }
            Err(e) => return Err(e.into()),
        }
    }

    if !refresh
        && let Some(cached) = load_cached()
    {
        return Ok(cached);
    }

    if allow_auto_login {
        return renew_and_fetch(&mut fetch_sales).context("No PoE session found");
    }

    bail!("No PoE session found in POE_SID or Windows Credential Manager. Run `pcb login` first.")
}

/// Where the sales are cached, and the `(exalted, chaos)` per divine rates used to value them.
fn sales_cache_and_rates(
    league: &str,
    explicit_state_dir: Option<&Path>,
    state_dir: &Path,
) -> (PathBuf, f64, f64) {
    let league_dir = match explicit_state_dir {
        Some(root) => league_dir_under(root, league),
        None => resolve_league_dir(league),
    };
    let book = NinjaClient::new(state_dir.join("ninja")).load_cached_book(league);
    let or_default = |rate: f64, default: f64| if rate > 0.0 { rate } else { default };
    (
        ange_sales_path(&league_dir),
        or_default(book.ex_per_div, 100.0),
        or_default(book.chaos_per_div, 25.0),
    )
}

pub fn run_login(
    args: &LoginArgs,
    league: &str,
    explicit_state_dir: Option<&Path>,
    state_dir: &Path,
) -> Result<String> {
    let (cache_path, epd, cpd) = sales_cache_and_rates(league, explicit_state_dir, state_dir);
    if let Some(secs) = ange_history_cooldown_remaining_secs(&cache_path) {
        // The window could only sit there until it timed out.
        return Err(AngeError::RateLimited(secs)).context("cannot verify a sign-in yet");
    }
    let _sid = run_poe_login(|sid| {
        verify_and_cache_ange_session(league, sid, epd, cpd, &cache_path)
    })?;

    if args.json {
        serde_json::to_string_pretty(&serde_json::json!({
            "ok": true,
            "league": league,
            "storage": "Windows Credential Manager",
            "target": poe2_win::credential::POE_SESSION_CRED_TARGET,
        }))
        .context("serialize login confirmation")
    } else {
        Ok(format!(
            "Signed in to PoE for league \"{league}\" and saved verified session to Windows Credential Manager."
        ))
    }
}

pub fn run_sales(
    args: &SalesArgs,
    league: &str,
    explicit_state_dir: Option<&Path>,
    state_dir: &Path,
) -> Result<String> {
    let (cache_path, epd, cpd) = sales_cache_and_rates(league, explicit_state_dir, state_dir);
    let allow_auto_login = !args.no_auto_login && has_saved_login_profile();
    let snapshot: AngeSalesSnapshot = fetch_sales_with_auto_refresh(
        args.refresh,
        allow_auto_login,
        resolve_poe_session_from_env_or_cred,
        |sid, force| fetch_ange_sales_with_options(league, sid, epd, cpd, &cache_path, force),
        || ange_history_cooldown_remaining_secs(&cache_path),
        || {
            try_auto_refresh_poe_session(AUTO_REFRESH_LOGIN_TIMEOUT, |sid| {
                verify_and_cache_ange_session(league, sid, epd, cpd, &cache_path)
            })
        },
        || load_ange_sales_cache(&cache_path),
    )?;

    let summary = snapshot.summarize(Utc::now());
    let limited_sales: Vec<AngeSale> = if args.limit == 0 {
        snapshot.sales.clone()
    } else {
        snapshot.sales.iter().take(args.limit).cloned().collect()
    };

    let report = SalesCliReport {
        league: snapshot.league.clone(),
        fetched_at_utc: snapshot.fetched_at_utc.clone(),
        cache_path: cache_path.display().to_string(),
        chaos_per_div: snapshot.chaos_per_div,
        ex_per_div: snapshot.ex_per_div,
        summary,
        sales: limited_sales,
    };

    if args.json {
        serde_json::to_string_pretty(&report).context("serialize SalesCliReport to JSON")
    } else {
        Ok(format_sales_terminal(&report))
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars >= 3 {
        let trimmed: String = head.chars().take(max_chars - 3).collect();
        format!("{trimmed}...")
    } else {
        head
    }
}

fn format_local_ts(ts_utc: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(ts_utc.trim()) {
        dt.with_timezone(&Local).format("%m-%d %H:%M").to_string()
    } else {
        truncate_chars(ts_utc.trim(), 11)
    }
}

pub fn format_sales_terminal(report: &SalesCliReport) -> String {
    let mut out = String::new();
    let s = &report.summary;
    let _ = writeln!(
        out,
        "=== Ange Merchant Sales ({}) | Synced: {} ===",
        report.league, report.fetched_at_utc
    );
    let _ = writeln!(
        out,
        "Today: {:.2}d ({} sales) | Last 24h: {:.2}d ({} sales) | Total Loaded: {:.2}d ({} sales)",
        s.today_div, s.today_count, s.h24_div, s.h24_count, s.total_div, s.total_count
    );

    if !s.by_slot.is_empty() {
        let slot_parts: Vec<String> = s
            .by_slot
            .iter()
            .take(8)
            .map(|(slot, cnt, div_v)| format!("{slot}: {div_v:.1}d ({cnt})"))
            .collect();
        let _ = writeln!(out, "By Slot: {}", slot_parts.join(" | "));
    }

    let _ = writeln!(out);
    if report.sales.is_empty() {
        let _ = writeln!(out, "No completed Ange Merchant sales recorded.");
        return out;
    }

    let _ = writeln!(
        out,
        "Recent Sales (showing {} of {}):",
        report.sales.len(),
        s.total_count
    );
    let _ = writeln!(
        out,
        "  {:<11} {:>8} {:<12} {:<30} Key Mods",
        "Time", "Price", "Slot", "Item"
    );
    let _ = writeln!(out, "  {}", "-".repeat(96));
    for sale in &report.sales {
        let time = format_local_ts(&sale.time_utc);
        let title = truncate_chars(&sale.display_title(), 30);
        let mods = truncate_chars(
            &sale
                .mods
                .iter()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join(" · "),
            44,
        );
        let _ = writeln!(
            out,
            "  {:<11} {:>8} {:<12} {:<30} {}",
            time,
            truncate_chars(&sale.price_label, 8),
            truncate_chars(&sale.slot_label, 12),
            title,
            mods
        );
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use poe2_merchant::{parse_ange_history_json, save_ange_sales_cache_atomic};

    #[test]
    fn sales_terminal_and_json_report_format_cached_snapshot() {
        let dir = std::env::temp_dir().join(format!("pcb-sales-cli-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "Test League";
        let lg_dir = league_dir_under(&dir, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        let raw = serde_json::json!({
            "result": [
                {
                    "item_id": "s1",
                    "time": "2026-12-19T14:00:00Z",
                    "price": { "amount": 10, "currency": "divine" },
                    "item": {
                        "name": "Ghoul Road",
                        "baseType": "Sekhema Sandals",
                        "ilvl": 82,
                        "extended": { "category": "armour", "subcategories": ["boots"] },
                        "explicitMods": ["35% increased Movement Speed"]
                    }
                },
                {
                    "item_id": "s2",
                    "time": "2026-12-19T12:00:00Z",
                    "price": { "amount": 50, "currency": "chaos" },
                    "item": {
                        "name": "Bramble Song",
                        "baseType": "Tasalian Focus",
                        "ilvl": 81,
                        "extended": { "category": "armour", "subcategories": ["focus"] },
                        "explicitMods": ["+2 to Level of all Spell Skills"]
                    }
                }
            ]
        });
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 15, 0, 0).unwrap();
        let snap = parse_ange_history_json(&raw, league, 100.0, 25.0, now);
        save_ange_sales_cache_atomic(&ange_sales_path(&lg_dir), &snap).unwrap();

        let summary = snap.summarize(now);
        let report = SalesCliReport {
            league: league.into(),
            fetched_at_utc: snap.fetched_at_utc.clone(),
            cache_path: ange_sales_path(&lg_dir).display().to_string(),
            chaos_per_div: 25.0,
            ex_per_div: 100.0,
            summary,
            sales: snap.sales.clone(),
        };
        let txt = format_sales_terminal(&report);
        assert!(txt.contains("Ange Merchant Sales (Test League)"));
        assert!(txt.contains("Today: 12.00d (2 sales)"));
        assert!(txt.contains("Boots: 10.0d (1)"));
        assert!(txt.contains("Ghoul Road"));
        assert!(txt.contains("10d"));
        assert!(txt.contains("50c"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sales_auto_refresh_recovers_missing_and_expired_sessions() {
        let now = Utc.with_ymd_and_hms(2026, 12, 23, 19, 0, 0).unwrap();
        let make_snap = |league: &str| {
            parse_ange_history_json(&serde_json::json!({ "result": [] }), league, 300.0, 25.0, now)
        };

        // 1. Missing session + --refresh + auto-login enabled -> auto-refreshes seamlessly.
        let mut refresh_calls = 0usize;
        let snap = fetch_sales_with_auto_refresh(
            true,
            true,
            || None,
            |sid, force| {
                assert_eq!((sid, force), ("fresh_sid", false), "verifying already fetched");
                Ok(make_snap("Test League"))
            },
            || None,
            || {
                refresh_calls += 1;
                Ok("fresh_sid".to_string())
            },
            || None,
        )
        .expect("missing session should auto-refresh from saved login_profile");
        assert_eq!(refresh_calls, 1);
        assert_eq!(snap.league, "Test League");

        // 2. Expired session (HTTP 401) -> auto-refreshes once and retries fetch.
        let mut expired_refreshes = 0usize;
        let mut fetched: Vec<(String, bool)> = Vec::new();
        let snap2 = fetch_sales_with_auto_refresh(
            true,
            true,
            || Some(("stale_sid".to_string(), false)),
            |sid, force| {
                fetched.push((sid.to_string(), force));
                if sid == "stale_sid" {
                    Err(AngeError::AuthExpired(401))
                } else {
                    Ok(make_snap("Test League"))
                }
            },
            || None,
            || {
                expired_refreshes += 1;
                Ok("refreshed_sid".to_string())
            },
            || None,
        )
        .expect("expired session should auto-refresh and retry");
        assert_eq!(expired_refreshes, 1);
        assert_eq!(
            fetched,
            [("stale_sid".to_string(), true), ("refreshed_sid".to_string(), false)]
        );
        assert_eq!(snap2.league, "Test League");

        // 3. Explicit --no-auto-login -> does NOT launch browser and returns clear error.
        let mut blocked_calls = 0usize;
        let err = fetch_sales_with_auto_refresh(
            true,
            false,
            || None,
            |_, _| unreachable!(),
            || None,
            || {
                blocked_calls += 1;
                Ok("unused".to_string())
            },
            || None,
        )
        .unwrap_err();
        assert_eq!(blocked_calls, 0);
        assert!(err.to_string().contains("pcb login"));
    }

    #[test]
    fn sales_never_open_the_browser_during_a_cooldown() {
        use std::cell::Cell;
        let never_opens = || -> Result<String> { panic!("browser opened during a cooldown") };

        // No saved session, cooldown already running.
        let err = fetch_sales_with_auto_refresh(
            true,
            true,
            || None,
            |_, _| unreachable!(),
            || Some(1800),
            never_opens,
            || None,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("1800s"), "{err:#}");

        // The cooldown starts with the very call that finds the session expired.
        let cooldown = Cell::new(None);
        let err = fetch_sales_with_auto_refresh(
            true,
            true,
            || Some(("stale_sid".to_string(), false)),
            |_, _| {
                cooldown.set(Some(3600));
                Err(AngeError::AuthExpired(401))
            },
            || cooldown.get(),
            never_opens,
            || None,
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("401") && msg.contains("3600s"), "{msg}");
    }
}
