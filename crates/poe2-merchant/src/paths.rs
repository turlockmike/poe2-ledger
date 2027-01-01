//! Cross-tool application data root and per-league directory resolution.
//!
//! Resolution precedence for [`resolve_app_data_root`]:
//! 1. `POE2_CRAFTING_BENCH_DATA_DIR` environment variable (if set and non-empty).
//! 2. `POE2_LEDGER_DATA_DIR` environment variable (if set and non-empty).
//! 3. `<LOCALAPPDATA>/poe2-crafting-bench` if it already exists.
//! 4. `<LOCALAPPDATA>/poe2-ledger` if `poe2-crafting-bench` does not yet exist and
//!    the legacy `poe2-ledger` directory exists.
//! 5. `<LOCALAPPDATA>/poe2-crafting-bench` for fresh installs.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Primary application data directory name under `%LOCALAPPDATA%`.
pub const PRIMARY_APP_DIR_NAME: &str = "poe2-crafting-bench";

/// Legacy application data directory name under `%LOCALAPPDATA%` (automatic fallback).
pub const LEGACY_APP_DIR_NAME: &str = "poe2-ledger";

/// Primary environment override for the application data root.
pub const ENV_PRIMARY_DATA_DIR: &str = "POE2_CRAFTING_BENCH_DATA_DIR";

/// Legacy environment override for the application data root.
pub const ENV_LEGACY_DATA_DIR: &str = "POE2_LEDGER_DATA_DIR";

/// Canonical filename for per-league merchant reprice sheets.
pub const REPRICE_SHEET_FILENAME: &str = "reprice_sheet.json";

/// Canonical filename for the atomic per-league completed-item sidecar.
pub const REPRICE_DONE_FILENAME: &str = "reprice_done.json";

/// Canonical filename for per-league craft playbooks.
pub const PLAYBOOK_FILENAME: &str = "morning_craft_playbook.json";

/// Canonical filename for per-league pinned playbook favorite strategy IDs.
pub const PLAYBOOK_FAVORITES_FILENAME: &str = "playbook_favorites.json";

/// Canonical filename for per-league append-only Craft Lab solve history.
pub const CRAFT_HISTORY_FILENAME: &str = "craft_history.jsonl";

/// Canonical filename for per-league Craft Stash (Wisdom tabs) configuration.
pub const CRAFT_STASH_CONFIG_FILENAME: &str = "craft_stash_config.json";

/// Canonical filename for per-league Craft Stash (Wisdom tabs) evaluated sheet.
pub const CRAFT_STASH_SHEET_FILENAME: &str = "craft_stash_sheet.json";

/// Canonical filename for the atomic per-league Craft Stash completed-item sidecar.
pub const CRAFT_STASH_DONE_FILENAME: &str = "craft_stash_done.json";

/// Canonical filename for the per-league append-only trade ledger (`trades.jsonl`).
pub const TRADES_FILENAME: &str = "trades.jsonl";

/// Canonical filename for per-league CSV trade exports (`trades_export.csv`).
pub const TRADES_EXPORT_CSV_FILENAME: &str = "trades_export.csv";

/// Optional per-league completed Merchant / Ange sales JSONL file (`merchant_sales.jsonl`).
pub const MERCHANT_SALES_FILENAME: &str = "merchant_sales.jsonl";

/// Canonical filename for per-league disk-cached live Ange Merchant sales (`ange_sales.json`, 5m TTL).
pub const ANGE_SALES_FILENAME: &str = "ange_sales.json";

/// Canonical filename for per-league disk-cached Live Trade2 Comps (`live_comps_cache.json`, 15m TTL).
pub const LIVE_COMPS_CACHE_FILENAME: &str = "live_comps_cache.json";

/// Canonical filename for per-league durable append-only raw Trade2 comp records (`live_comps_ingested.jsonl`).
pub const LIVE_COMPS_INGESTED_FILENAME: &str = "live_comps_ingested.jsonl";

/// Canonical filename for per-league cross-process Trade2 search/fetch rate-limit pacing state (`trade2_rate_limit.json`).
pub const TRADE2_RATE_LIMIT_FILENAME: &str = "trade2_rate_limit.json";

/// Canonical filename for per-league cross-policy global Trade2 IP penalty propagation (`trade2_global_penalty.json`).
pub const TRADE2_GLOBAL_PENALTY_FILENAME: &str = "trade2_global_penalty.json";

/// Canonical filename for per-league hourly `(cpd, epd)` currency rate snapshots (`rate_history.json`).
pub const RATE_HISTORY_FILENAME: &str = "rate_history.json";

/// Canonical filename for per-league cross-process Ange `/api/trade2/history` rate-limit pacing
/// state (`ange_history_rate_limit.json`), isolated from `trade-search`/`trade-fetch` because GGG
/// enforces a separate `trade-history` policy (`15:10800:3600`). That policy is per account, so
/// readers take the longest cooldown over every league's file.
pub const ANGE_HISTORY_RATE_LIMIT_FILENAME: &str = "ange_history_rate_limit.json";

/// Canonical filename for per-league slot-scoped craft lessons (`craft_lessons.json`).
pub const CRAFT_LESSONS_FILENAME: &str = "craft_lessons.json";

/// Canonical filename for per-league 6-hour TTL `poe2price -m` estimate cache (`poe2price_cache.json`).
pub const POE2PRICE_CACHE_FILENAME: &str = "poe2price_cache.json";

/// Canonical filename for the per-league self-learning local factor model (`local_factor_model.json`).
pub const LOCAL_FACTOR_MODEL_FILENAME: &str = "local_factor_model.json";

/// Canonical filename for human/agent-editable model overrides (`model_overrides.json`).
/// NEVER overwritten by automated online model updates.
pub const MODEL_OVERRIDES_FILENAME: &str = "model_overrides.json";

/// Canonical filename for append-only local model vs. teacher observation telemetry (`model_observations.jsonl`).
pub const MODEL_OBSERVATIONS_FILENAME: &str = "model_observations.jsonl";

/// Canonical filename for per-league deduplicated low-confidence auto-resolution requests
/// (`low_confidence_resolution_queue.jsonl`).
pub const LOW_CONFIDENCE_QUEUE_FILENAME: &str = "low_confidence_resolution_queue.jsonl";

/// Canonical filename for optional per-league Normal crafting base market floor table
/// (`normal_base_prices.json`).
pub const NORMAL_BASE_PRICES_FILENAME: &str = "normal_base_prices.json";

/// Canonical filename for per-league evaluated Normal crafting base scan cache
/// (`base_craft_scan.json`).
pub const BASE_CRAFT_SCAN_FILENAME: &str = "base_craft_scan.json";

/// Directory under the application data root that holds one directory per league.
pub const LEAGUES_DIR_NAME: &str = "leagues";

/// Convert an arbitrary league name into a safe lowercase directory slug
/// (fallback `"standard"`).
///
/// Matches `poe2_core::state::sanitize_league_dir` byte-for-byte so existing
/// `<root>/leagues/<slug>/` directories resolve identically across tools.
pub fn league_slug(league: &str) -> String {
    let mut out = String::with_capacity(league.len());
    let mut last_sep = false;
    for c in league.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_sep = false;
        } else if c == '-' || c == '_' {
            if !out.is_empty() && !last_sep {
                out.push(c);
                last_sep = true;
            }
        } else if !out.is_empty() && !last_sep {
            out.push('_');
            last_sep = true;
        }
    }
    let trimmed = out.trim_matches(|c| c == '_' || c == '-');
    if trimmed.is_empty() {
        "standard".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Per-league directory under an explicit application data root:
/// `<root>/leagues/<league_slug(league)>`.
pub fn league_dir_under(root: &Path, league: &str) -> PathBuf {
    root.join(LEAGUES_DIR_NAME).join(league_slug(league))
}

/// Path to `reprice_sheet.json` under an explicit application data root.
pub fn reprice_sheet_path(root: &Path, league: &str) -> PathBuf {
    league_dir_under(root, league).join(REPRICE_SHEET_FILENAME)
}

/// Path to `reprice_done.json` under an explicit application data root.
pub fn reprice_done_path(root: &Path, league: &str) -> PathBuf {
    league_dir_under(root, league).join(REPRICE_DONE_FILENAME)
}

/// Path to `morning_craft_playbook.json` under an explicit application data root.
pub fn playbook_path(root: &Path, league: &str) -> PathBuf {
    league_dir_under(root, league).join(PLAYBOOK_FILENAME)
}

/// Path to `craft_history.jsonl` inside a resolved per-league directory.
pub fn craft_history_path(league_dir: &Path) -> PathBuf {
    league_dir.join(CRAFT_HISTORY_FILENAME)
}

/// Path to `craft_stash_config.json` under an explicit application data root.
pub fn craft_stash_config_path(root: &Path, league: &str) -> PathBuf {
    league_dir_under(root, league).join(CRAFT_STASH_CONFIG_FILENAME)
}

/// Path to `craft_stash_sheet.json` under an explicit application data root.
pub fn craft_stash_sheet_path(root: &Path, league: &str) -> PathBuf {
    league_dir_under(root, league).join(CRAFT_STASH_SHEET_FILENAME)
}

/// Path to `craft_stash_done.json` under an explicit application data root.
pub fn craft_stash_done_path(root: &Path, league: &str) -> PathBuf {
    league_dir_under(root, league).join(CRAFT_STASH_DONE_FILENAME)
}

/// Path to `trades.jsonl` under an explicit application data root.
pub fn trades_path(root: &Path, league: &str) -> PathBuf {
    league_dir_under(root, league).join(TRADES_FILENAME)
}

/// Path to `trades.jsonl` inside an already-resolved per-league directory.
pub fn trades_path_in_league_dir(league_dir: &Path) -> PathBuf {
    league_dir.join(TRADES_FILENAME)
}

/// Path to `trades_export.csv` under an explicit application data root.
pub fn trades_export_csv_path(root: &Path, league: &str) -> PathBuf {
    league_dir_under(root, league).join(TRADES_EXPORT_CSV_FILENAME)
}

/// Path to optional `merchant_sales.jsonl` under an explicit application data root.
pub fn merchant_sales_path(root: &Path, league: &str) -> PathBuf {
    league_dir_under(root, league).join(MERCHANT_SALES_FILENAME)
}

/// Path to `ange_sales.json` inside a resolved per-league directory.
pub fn ange_sales_path(league_dir: &Path) -> PathBuf {
    league_dir.join(ANGE_SALES_FILENAME)
}

/// Path to `ange_sales.json` under an explicit application data root.
pub fn ange_sales_path_under(root: &Path, league: &str) -> PathBuf {
    league_dir_under(root, league).join(ANGE_SALES_FILENAME)
}

/// Path to `live_comps_cache.json` inside a resolved per-league directory.
pub fn live_comps_cache_path(league_dir: &Path) -> PathBuf {
    league_dir.join(LIVE_COMPS_CACHE_FILENAME)
}

/// Path to `live_comps_ingested.jsonl` inside a resolved per-league directory.
pub fn live_comps_ingested_path(league_dir: &Path) -> PathBuf {
    league_dir.join(LIVE_COMPS_INGESTED_FILENAME)
}

/// Path to `trade2_rate_limit.json` inside a resolved per-league directory.
pub fn trade2_rate_limit_path(league_dir: &Path) -> PathBuf {
    league_dir.join(TRADE2_RATE_LIMIT_FILENAME)
}

/// Path to `rate_history.json` under an explicit application data root.
pub fn rate_history_path(root: &Path, league: &str) -> PathBuf {
    league_dir_under(root, league).join(RATE_HISTORY_FILENAME)
}

/// Path to `ange_history_rate_limit.json` inside a resolved per-league directory.
pub fn ange_history_rate_limit_path(league_dir: &Path) -> PathBuf {
    league_dir.join(ANGE_HISTORY_RATE_LIMIT_FILENAME)
}

/// Path to `craft_lessons.json` inside a resolved per-league directory.
pub fn craft_lessons_path(league_dir: &Path) -> PathBuf {
    league_dir.join(CRAFT_LESSONS_FILENAME)
}

/// Path to `poe2price_cache.json` inside a resolved per-league directory.
pub fn poe2price_cache_path(league_dir: &Path) -> PathBuf {
    league_dir.join(POE2PRICE_CACHE_FILENAME)
}

/// Path to `local_factor_model.json` inside a resolved per-league directory.
pub fn local_factor_model_path(league_dir: &Path) -> PathBuf {
    league_dir.join(LOCAL_FACTOR_MODEL_FILENAME)
}

/// Path to `model_overrides.json` inside a resolved per-league directory.
pub fn model_overrides_path(league_dir: &Path) -> PathBuf {
    league_dir.join(MODEL_OVERRIDES_FILENAME)
}

/// Path to `model_observations.jsonl` inside a resolved per-league directory.
pub fn model_observations_path(league_dir: &Path) -> PathBuf {
    league_dir.join(MODEL_OBSERVATIONS_FILENAME)
}

/// Path to `low_confidence_resolution_queue.jsonl` inside a resolved per-league directory.
pub fn low_confidence_queue_path(league_dir: &Path) -> PathBuf {
    league_dir.join(LOW_CONFIDENCE_QUEUE_FILENAME)
}

/// Path to `normal_base_prices.json` inside a resolved per-league directory.
pub fn normal_base_prices_path(league_dir: &Path) -> PathBuf {
    league_dir.join(NORMAL_BASE_PRICES_FILENAME)
}

/// Path to `base_craft_scan.json` inside a resolved per-league directory.
pub fn base_craft_scan_path(league_dir: &Path) -> PathBuf {
    league_dir.join(BASE_CRAFT_SCAN_FILENAME)
}

/// Resolve `morning_craft_playbook.json` by checking `<root>/leagues/<slug>/` first,
/// then falling back to an optional shared `data_dir`.
pub fn resolve_playbook_path(
    root: &Path,
    data_dir: Option<&Path>,
    league: &str,
) -> Option<PathBuf> {
    let league_file = playbook_path(root, league);
    if league_file.is_file() {
        return Some(league_file);
    }
    if let Some(dir) = data_dir {
        let fallback = dir.join(PLAYBOOK_FILENAME);
        if fallback.is_file() {
            return Some(fallback);
        }
    }
    None
}

fn non_empty_env<F>(get_env: &F, key: &str) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<OsString>,
{
    let raw = get_env(key)?;
    if raw.to_string_lossy().trim().is_empty() {
        return None;
    }
    Some(PathBuf::from(raw))
}

fn resolve_local_data_base<F>(get_env: &F, fallback_base: &Path) -> PathBuf
where
    F: Fn(&str) -> Option<OsString>,
{
    if let Some(dir) = non_empty_env(get_env, "LOCALAPPDATA") {
        return dir;
    }
    if let Some(dir) = non_empty_env(get_env, "XDG_DATA_HOME") {
        return dir;
    }
    if let Some(home) = non_empty_env(get_env, "HOME") {
        return home.join(".local").join("share");
    }
    fallback_base.to_path_buf()
}

/// Pure, testable implementation of [`resolve_app_data_root`] parameterized by an
/// environment lookup closure and fallback base directory.
pub fn resolve_app_data_root_with<F>(get_env: F, fallback_base: &Path) -> PathBuf
where
    F: Fn(&str) -> Option<OsString>,
{
    if let Some(dir) = non_empty_env(&get_env, ENV_PRIMARY_DATA_DIR) {
        return dir;
    }
    if let Some(dir) = non_empty_env(&get_env, ENV_LEGACY_DATA_DIR) {
        return dir;
    }

    let base = resolve_local_data_base(&get_env, fallback_base);
    let primary = base.join(PRIMARY_APP_DIR_NAME);
    if primary.exists() {
        return primary;
    }

    let legacy = base.join(LEGACY_APP_DIR_NAME);
    if legacy.exists() {
        return legacy;
    }

    primary
}

/// Resolve the active application data root directory.
///
/// Checks `POE2_CRAFTING_BENCH_DATA_DIR`, then `POE2_LEDGER_DATA_DIR`, then
/// `%LOCALAPPDATA%\poe2-crafting-bench\`, falling back seamlessly to
/// `%LOCALAPPDATA%\poe2-ledger\` when `poe2-crafting-bench` does not yet exist.
pub fn resolve_app_data_root() -> PathBuf {
    let fallback = std::env::temp_dir();
    resolve_app_data_root_with(|k| std::env::var_os(k), &fallback)
}

/// Pure, testable implementation of [`resolve_league_dir`] parameterized by an
/// environment lookup closure and fallback base directory.
pub fn resolve_league_dir_with<F>(league: &str, get_env: F, fallback_base: &Path) -> PathBuf
where
    F: Fn(&str) -> Option<OsString>,
{
    if let Some(dir) = non_empty_env(&get_env, ENV_PRIMARY_DATA_DIR) {
        return league_dir_under(&dir, league);
    }
    if let Some(dir) = non_empty_env(&get_env, ENV_LEGACY_DATA_DIR) {
        return league_dir_under(&dir, league);
    }

    let base = resolve_local_data_base(&get_env, fallback_base);
    let primary_root = base.join(PRIMARY_APP_DIR_NAME);
    let legacy_root = base.join(LEGACY_APP_DIR_NAME);

    let primary_league = league_dir_under(&primary_root, league);
    if primary_league.exists() {
        return primary_league;
    }

    let legacy_league = league_dir_under(&legacy_root, league);
    if legacy_league.exists() {
        return legacy_league;
    }

    if !primary_root.exists() && legacy_root.exists() {
        legacy_league
    } else {
        primary_league
    }
}

/// Resolve the active per-league data directory (`<app_data_root>/leagues/<slug>`).
///
/// Honors `POE2_CRAFTING_BENCH_DATA_DIR` / `POE2_LEDGER_DATA_DIR` overrides, checks
/// `%LOCALAPPDATA%\poe2-crafting-bench\leagues\<slug>\` first, and falls back
/// seamlessly to `%LOCALAPPDATA%\poe2-ledger\leagues\<slug>\` when the new path
/// does not yet exist.
pub fn resolve_league_dir(league: &str) -> PathBuf {
    let fallback = std::env::temp_dir();
    resolve_league_dir_with(league, |k| std::env::var_os(k), &fallback)
}
