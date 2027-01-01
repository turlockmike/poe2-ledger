//! Shared Craft Stash (Wisdom Tabs) Trade2 scanner, V3 Concrete-Outcome Craft Advisor
//! (`poe2_merchant::craft_advisor::advise_item_v3` + `fetch_poe2price_batch`), and Direct2D
//! 1440p `HudScene` overlay builder (`F7`).
//!
//! Callable from BOTH the `pcb craft-stash` CLI and the native GPUI **"Scan Wisdom Tabs"** button.

use crate::market::{NinjaClient, PriceBook, TradeClient, TradeStashEntry, atomic_write_bytes};
use crate::models::{GameView, HudLabel, HudScene, PixelBox, PriceTier};
use crate::state::{HudTheme, league_state_dir};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use poe2_craft_solver::{Poe2Db, SolverPrices, parse_poe2_item};
use poe2_merchant::craft_advisor::eval::price_outcome_texts_with_loaded_model;
use poe2_merchant::local_model::{
    LocalFactorModel, ModelOverridesFile, load_local_factor_model_cached_arc,
    load_model_overrides_cached_arc,
};
use poe2_merchant::{
    AdvisorMove, CRAFT_STASH_SCHEMA_VERSION, CraftAdvisorReport, CraftAdvisorRequest,
    CraftStashConfig, CraftStashItem, CraftStashSheet, CraftStashTabMeta, CraftVerdict,
    DEFAULT_GRID_DIM, DoneState, OrbBucket, QUAD_GRID_DIM, V3PriceSource, advise_item_v3,
    craft_stash_config_path, craft_stash_done_path, craft_stash_sheet_path, format_listable_price,
    is_corrupted_item_text_with_db, local_factor_model_path, model_overrides_path,
    normalize_grid_dim, short_tag_for_move,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Minimum net EV gain (in Divines) over stopping required to recommend crafting (`~1c`).
pub const MIN_CRAFT_NET_GAIN_D: f64 = 0.05;

/// Maximum number of top craft/sell hits per scan promoted to Pass 2 live Trade2 comp confirmation
/// so bulk Wisdom-tab scans stay polite on GGG Trade2 rate limits.
pub const MAX_CRAFT_STASH_LIVE_COMP_CONFIRMATIONS: usize = 12;

/// Maximum age (6 hours) before a reused Craft Stash verdict expires and must be re-priced.
pub const CRAFT_STASH_VERDICT_TTL_SECS: i64 = 21_600;

/// Sidecar filename storing per-item `priced_at_epoch_s` and `price_source` alongside
/// `craft_stash_sheet.json` so incremental scans preserve true pricing timestamps instead of
/// extending TTL forever via fresh sheet `at_utc`.
pub const CRAFT_STASH_VERDICT_META_FILENAME: &str = "craft_stash_verdict_meta.json";

/// Per-item pricing provenance persisted in `craft_stash_verdict_meta.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CraftStashVerdictMeta {
    #[serde(default)]
    pub priced_at_epoch_s: i64,
    #[serde(default)]
    pub price_source: String,
    /// Mtime/size fingerprint of `local_factor_model.json` and `model_overrides.json` when this
    /// verdict was computed so retraining GBDT or editing overrides immediately invalidates
    /// cached 6h verdicts.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model_fingerprint: String,
}

/// Path to the per-league verdict freshness/provenance sidecar (`craft_stash_verdict_meta.json`).
pub fn craft_stash_verdict_meta_path(league_dir: &Path) -> PathBuf {
    league_dir.join(CRAFT_STASH_VERDICT_META_FILENAME)
}

/// Parameters for running a live Craft Stash (Wisdom Tabs) Trade2 scan + V3 advisor evaluation.
#[derive(Debug, Clone)]
pub struct CraftStashScanOptions {
    pub league: String,
    pub state_dir: PathBuf,
    pub data_dir: PathBuf,
    pub account_override: Option<String>,
    pub currency_override: Option<String>,
    pub prices_override: Option<Vec<u32>>,
    pub from_cache_only: bool,
    pub force_rescan: bool,
    /// Optional minimum net crafting profit in Divines (`0.0` = use default `MIN_CRAFT_NET_GAIN_D`).
    pub min_craft_net_div: f64,
}

/// Locate a league-scoped solver artifact (e.g. `poe2db_1_0.json`) in
/// `league_state_dir(&state_dir, &league)` first, falling back to `data_dir`.
pub fn resolve_solver_artifact(
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    filename: &str,
) -> Option<PathBuf> {
    let league_path = league_state_dir(state_dir, league).join(filename);
    if league_path.is_file() {
        return Some(league_path);
    }
    let data_path = data_dir.join(filename);
    if data_path.is_file() {
        return Some(data_path);
    }
    None
}

/// Load `poe2db_1_0.json` from an optional resolved path, logging and propagating any parse/I/O
/// error when the file exists on disk instead of silently pretending it is empty.
pub(crate) fn load_poe2db_checked(path: Option<&Path>) -> Result<Poe2Db> {
    let Some(p) = path else {
        return Ok(Poe2Db::empty());
    };
    Poe2Db::load_from_file(p).map_err(|err| {
        tracing::error!(
            path = %p.display(),
            error = %err,
            "corrupt or unreadable poe2db_1_0.json"
        );
        anyhow::anyhow!(
            "failed to load poe2db_1_0.json at {} — file appears corrupt or unreadable: {err}",
            p.display()
        )
    })
}

/// Load `poe2db_1_0.json` from an optional resolved path, logging on failure before falling back
/// to `Poe2Db::empty()`.
#[allow(dead_code)]
pub(crate) fn load_poe2db_optional(path: Option<&Path>) -> Poe2Db {
    match load_poe2db_checked(path) {
        Ok(db) => db,
        Err(err) => {
            tracing::warn!(error = %err, "falling back to empty Poe2Db after load failure");
            Poe2Db::empty()
        }
    }
}

/// Load `craft_stash_config.json`, returning `Default` ONLY when the file does not exist.
/// Corrupt JSON or unreadable files log a warning and propagate an error instead of silently
/// pretending "account is not configured".
pub(crate) fn load_craft_stash_config_checked(cfg_path: &Path) -> Result<CraftStashConfig> {
    match std::fs::read_to_string(cfg_path) {
        Ok(raw) => CraftStashConfig::parse_json(&raw).map_err(|err| {
            tracing::warn!(
                path = %cfg_path.display(),
                error = %err,
                "corrupt craft_stash_config.json"
            );
            err.context(format!(
                "corrupt config at {} — fix the JSON syntax before scanning",
                cfg_path.display()
            ))
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(CraftStashConfig::default()),
        Err(e) => {
            tracing::warn!(
                path = %cfg_path.display(),
                error = %e,
                "failed to read craft_stash_config.json"
            );
            Err(anyhow::Error::new(e)
                .context(format!("failed to read config at {}", cfg_path.display())))
        }
    }
}

/// Load a `DoneState` sidecar (`craft_stash_done.json` or `reprice_done.json`), propagating and
/// logging corrupt JSON or I/O errors instead of silently treating them as an empty done set.
pub(crate) fn load_done_state_checked(done_path: &Path) -> Result<DoneState> {
    DoneState::load(done_path).map_err(|err| {
        tracing::warn!(
            path = %done_path.display(),
            error = %err,
            "corrupt or unreadable done-state file"
        );
        err.context(format!(
            "corrupt done-state file at {} — fix or remove the broken JSON",
            done_path.display()
        ))
    })
}

fn v3_price_source_label(source: V3PriceSource) -> &'static str {
    match source {
        V3PriceSource::LiveCompsAndMl => "LiveCompsAndMl",
        V3PriceSource::LiveUnique => "LiveUnique",
        V3PriceSource::PoeNinjaUnique => "PoeNinjaUnique",
        V3PriceSource::LocalModel => "LocalModel",
        V3PriceSource::MlPrior => "MlPrior",
        V3PriceSource::Vendor => "Vendor",
        V3PriceSource::Unavailable => "Unavailable",
    }
}

/// Returns `true` when a cached verdict represents a failed / unavailable / manual-check outcome
/// (e.g. HTTP 429 rate-limit, missing ML pricer, skipped advisor) and MUST NEVER be reused.
pub(crate) fn is_unavailable_or_check_verdict(
    item: &CraftStashItem,
    meta: Option<&CraftStashVerdictMeta>,
) -> bool {
    if item.short_tag.eq_ignore_ascii_case("CHECK")
        || item.short_tag.eq_ignore_ascii_case("CHK")
        || item.top_kind.eq_ignore_ascii_case("CHECK")
    {
        return true;
    }
    if item.best_move.eq_ignore_ascii_case("Check Manually")
        || item.best_move.eq_ignore_ascii_case("Inspect manually")
    {
        return true;
    }
    let summary_low = item.summary_line.to_ascii_lowercase();
    if summary_low.contains("unavailable")
        || summary_low.contains("rate-limited")
        || summary_low.contains("advisor skipped")
    {
        return true;
    }
    meta.is_some_and(|m| {
        let src = m.price_source.trim();
        src.eq_ignore_ascii_case("Unavailable")
            || src.eq_ignore_ascii_case("Skipped")
            || src.eq_ignore_ascii_case("Check")
    })
}

/// Returns `true` if `priced_at_epoch_s` is invalid (`<= 0`) or has reached/exceeded the 6h TTL.
pub(crate) fn is_verdict_expired(priced_at_epoch_s: i64, now_epoch_s: i64) -> bool {
    priced_at_epoch_s <= 0
        || now_epoch_s.saturating_sub(priced_at_epoch_s) >= CRAFT_STASH_VERDICT_TTL_SECS
}

fn file_mtime_secs_nanos_len(path: &Path) -> (i64, u32, u64) {
    let Ok(meta) = std::fs::metadata(path) else {
        return (0, 0, 0);
    };
    let len = meta.len();
    let Ok(mtime) = meta.modified() else {
        return (0, 0, len);
    };
    match mtime.duration_since(UNIX_EPOCH) {
        Ok(d) => (d.as_secs() as i64, d.subsec_nanos(), len),
        Err(_) => (0, 0, len),
    }
}

/// Compute the current `(fingerprint, latest_mtime_s)` of `local_factor_model.json` and
/// `model_overrides.json` inside `league_dir`.
pub(crate) fn current_model_mtime_state(league_dir: &Path) -> (String, i64) {
    let model_path = local_factor_model_path(league_dir);
    let overrides_path = model_overrides_path(league_dir);
    let (ms, mns, mlen) = file_mtime_secs_nanos_len(&model_path);
    let (os, ons, olen) = file_mtime_secs_nanos_len(&overrides_path);
    (format!("{ms}.{mns}:{mlen}|{os}.{ons}:{olen}"), ms.max(os))
}

/// Returns `true` when `local_factor_model.json` or `model_overrides.json` changed since the
/// cached verdict was produced.
pub(crate) fn is_verdict_model_stale(
    meta: &CraftStashVerdictMeta,
    current_model_fingerprint: &str,
    latest_model_mtime_s: i64,
) -> bool {
    if !meta.model_fingerprint.is_empty() {
        meta.model_fingerprint != current_model_fingerprint
    } else {
        latest_model_mtime_s > 0 && latest_model_mtime_s > meta.priced_at_epoch_s
    }
}

fn load_verdict_meta(path: &Path) -> HashMap<String, CraftStashVerdictMeta> {
    match std::fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str::<HashMap<String, CraftStashVerdictMeta>>(&raw) {
            Ok(map) => map,
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "corrupt craft_stash_verdict_meta.json; forcing fresh re-pricing"
                );
                HashMap::new()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "failed to read craft_stash_verdict_meta.json; forcing fresh re-pricing"
            );
            HashMap::new()
        }
    }
}

fn save_verdict_meta(path: &Path, meta: &HashMap<String, CraftStashVerdictMeta>) {
    match serde_json::to_vec_pretty(meta) {
        Ok(bytes) => {
            if let Err(err) = atomic_write_bytes(path, &bytes) {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "failed to persist craft_stash_verdict_meta.json"
                );
            }
        }
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "failed to serialize craft_stash_verdict_meta.json"
            );
        }
    }
}

fn legacy_sheet_epoch_s(league_dir: &Path) -> Option<i64> {
    let sheet_path = league_dir.join("craft_stash_sheet.json");
    if !sheet_path.is_file() {
        return None;
    }
    if let Ok(sheet) = CraftStashSheet::load(&sheet_path)
        && let Ok(dt) = DateTime::parse_from_rfc3339(sheet.at_utc.trim())
    {
        return Some(dt.timestamp());
    }
    path_mtime(&sheet_path)
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
}

/// Run the V3 Craft Advisor strictly offline using pre-loaded `LocalFactorModel` +
/// `ModelOverridesFile` `Arc`s so bulk stash/merchant scans avoid per-batch cache mutex +
/// `fs::metadata` overhead across Depth-1 and Depth-2 continuation batches.
pub(crate) fn advise_item_v3_offline_with_model(
    req: &CraftAdvisorRequest<'_>,
    local_model: &Arc<LocalFactorModel>,
    model_overrides: &Arc<ModelOverridesFile>,
) -> Result<CraftAdvisorReport> {
    let parsed = parse_poe2_item(req.item_text, req.pdb)
        .map_err(|e| anyhow::anyhow!("Failed to parse PoE2 item: {e}"))?;
    let (_, meta) = poe2_craft_solver::state_from_parsed(&parsed);
    let fin = poe2_craft_solver::compute_finishing_cost(&meta, req.prices);

    let mut price_req = poe2_merchant::V3PriceRequest::new(
        req.item_text,
        req.league,
        req.league_dir.to_path_buf(),
        req.prices.effective_cpd(),
        req.prices.effective_epd(),
    );
    price_req.allow_live_comps = false;
    price_req.offline = true;
    price_req.no_cache = req.no_cache;
    price_req.poesessid = req.poesessid.map(str::to_string);
    price_req.poe2price_bin = req.bin_override.map(Path::to_path_buf);
    price_req.parsed = Some(parsed);
    price_req.finishing_cost_div = Some(fin.total_div);
    price_req.preloaded_model = Some(Arc::clone(local_model));
    price_req.preloaded_overrides = Some(Arc::clone(model_overrides));

    let pricing = poe2_merchant::price_item_v3(&price_req)?;
    let epd = req.prices.effective_epd();
    poe2_merchant::advise_item_v3_with_evaluator(req, pricing, |texts| {
        price_outcome_texts_with_loaded_model(texts, local_model, model_overrides, epd, req.pdb)
    })
}

/// Run the V3 Craft Advisor strictly offline (`offline = true` for Stage A local model, Stage B
/// disk-cached live comps only, and Stage C outcome pricing), making ZERO subprocess or network
/// calls so `--cached` runs complete in `<1s` without tripping HTTP 429.
#[allow(dead_code)]
pub(crate) fn advise_item_v3_offline(req: &CraftAdvisorRequest<'_>) -> Result<CraftAdvisorReport> {
    let local_model = load_local_factor_model_cached_arc(req.league_dir, req.league);
    let model_overrides = load_model_overrides_cached_arc(req.league_dir);
    advise_item_v3_offline_with_model(req, &local_model, &model_overrides)
}

/// Returns `true` if `top_kind` represents a Forgemark (`Hide` / `Gold` / `Iron`) crafting move
/// whose concise tile/overlay tag should be `HIDE` (never `DESEC`).
pub(crate) fn is_forgemark_kind(top_kind: &str) -> bool {
    matches!(
        top_kind.trim().to_ascii_uppercase().as_str(),
        "HIDE_1"
            | "HIDE_35"
            | "HIDE_50"
            | "HIDE_S_1"
            | "HIDE_S_35"
            | "HIDE_S_50"
            | "HIDE_2X_P"
            | "HIDE_2X_S"
            | "UNVEIL_FM"
            | "UPGRADE_FM"
    )
}

/// Map a V3 [`AdvisorMove`] to a canonical `top_kind` token understood by [`OrbBucket::classify`]
/// and [`short_tag_for_move`].
pub(crate) fn map_advisor_move_to_kind(mv: &AdvisorMove) -> &'static str {
    let id = mv.move_id.trim().to_ascii_lowercase();
    let badge = mv.badge.trim().to_ascii_uppercase();

    if id == "stop" || badge == "STOP" {
        return "STOP";
    }
    if id == "vendor" || badge == "VENDOR" {
        return "VENDOR";
    }
    if id == "fracturing_orb" || id.contains("fractur") || badge == "FRACTURE" {
        return "FRACTURE";
    }
    if id == "socket_astrid" || badge == "ASTRID" {
        return "SOCKET_ASTRID";
    }
    if id.starts_with("omen_of_light") || id.contains("omen_of_light") || badge == "LIGHT" {
        return "OMEN_LIGHT";
    }
    if id.starts_with("essence_horror") || badge == "HORROR" {
        return "HORROR";
    }
    if id.starts_with("essence_") || badge == "BREACH" || badge == "ESSENCE" || badge == "ALLOY" {
        return "ESSENCE_RARE";
    }
    if id.starts_with("magic_alchemy") || id.contains("alchemy") || badge == "ALCHEMY" {
        return "ALCHEMY";
    }
    if id.starts_with("annul_") || badge == "ANNUL" {
        return "ANNUL";
    }
    if id == "void_flux" || badge == "FLUX" {
        return "VOID_FLUX";
    }
    // Match ALL Abyssal Lord Omen desecrates (`liege`, `sovereign`, `blackblooded`) across open
    // and full-side variants while excluding Sovereign Iron / Sovereign Alloy.
    if id.contains("liege")
        || id.contains("blackblooded")
        || (id.contains("sovereign") && !id.contains("iron") && !id.contains("alloy"))
    {
        return "LORD_DESEC";
    }
    if id.starts_with("desecrate_") {
        let is_suffix = id.ends_with("_s");
        if id.contains("ancient") {
            return if is_suffix {
                "ANCIENT_RIB_S"
            } else {
                "ANCIENT_RIB_P"
            };
        }
        return if is_suffix { "RIB_S" } else { "RIB_P" };
    }
    // Handle Bloodvial combo moves explicitly BEFORE `id.starts_with("forgemark")` so
    // `forgemark_plus_bloodvial` is never mislabeled plain `HIDE_35`.
    if id == "forgemark_plus_bloodvial" || id.contains("bloodvial") {
        return "ELDRA";
    }
    if id == "forgemark_2x" {
        return "HIDE_2X_P";
    }
    if id == "forgemark_1x" || id.starts_with("forgemark") {
        return "HIDE_35";
    }
    if id.starts_with("whittle") || badge == "WHITTLE" {
        return "WHITTLE";
    }
    if id == "finish_catalyse" {
        return "CATALYSE";
    }
    if id.starts_with("finish") || badge == "FINISH" {
        return "FINISH";
    }
    if badge == "EXALT" || id.contains("exalt") {
        return "EXALT_P";
    }
    if id.contains("3to1") || id.contains("reforge") {
        return "REFORGE_3TO1";
    }

    let low = mv.short_name.to_ascii_lowercase();
    let is_forgemark_name = low.contains("forgemark")
        || low.contains("incurable hide")
        || low.contains("undying hide")
        || low.contains("scarlet hide")
        || low.contains("auric gold")
        || low.contains("eternal gold")
        || low.contains("vermilion gold")
        || low.contains("sanguine iron")
        || low.contains("sovereign iron")
        || low.contains("crimson iron")
        || low.contains("hide");

    if low.contains("3-to-1") || low.contains("reforge") {
        "REFORGE_3TO1"
    } else if low.contains("fractur") {
        "FRACTURE"
    } else if low.contains("alchemy") {
        "ALCHEMY"
    } else if id.contains("horror") || low.contains("horror") {
        "HORROR"
    } else if id.contains("alloy") || low.contains("alloy") {
        "SOV_ALLOY"
    } else if id.contains("essence") || low.contains("essence") {
        "ESSENCE_RARE"
    } else if low.contains("omen of light") {
        "OMEN_LIGHT"
    } else if low.contains("eldra")
        || low.contains("rithva")
        || low.contains("sevira")
        || low.contains("komaki")
        || low.contains("bloodvial")
    {
        "ELDRA"
    } else if low.contains("void flux") {
        "VOID_FLUX"
    } else if id.contains("whittl") || low.contains("whittl") {
        "WHITTLE"
    } else if id.contains("annul") || low.contains("annul") {
        "ANNUL"
    } else if id.contains("chaos") || low.contains("chaos") {
        "CHAOS_1C"
    } else if low.contains("exalt") {
        "EXALT_P"
    } else if badge == "HIDE" || is_forgemark_name {
        if low.contains("2x") {
            "HIDE_2X_P"
        } else {
            "HIDE_35"
        }
    } else if low.contains("ulaman")
        || low.contains("amanamu")
        || low.contains("kurgal")
        || low.contains("omen of the liege")
        || low.contains("omen of the sovereign")
        || low.contains("omen of the blackblooded")
    {
        "LORD_DESEC"
    } else if low.contains("desecrat")
        || low.contains("unveil")
        || badge == "DESECRATE"
        || badge == "CYCLE"
    {
        "RIB_P"
    } else if id.contains("transmut") || low.contains("transmut") {
        "TRANSMUTE"
    } else if id.contains("augment") || low.contains("augment") {
        "AUGMENT"
    } else if id.contains("regal") || low.contains("regal") {
        "REGAL"
    } else {
        "CRAFT"
    }
}

/// Build live dynamic [`SolverPrices`] from ALL entries in a `poe.ninja` [`PriceBook`].
/// Falls back to `fallback_cpd` / `fallback_epd` when the book lacks exchange rates,
/// and never invents hardcoded prices for missing currencies.
pub fn solver_prices_from_book_with_fallback(
    book: &PriceBook,
    fallback_cpd: f64,
    fallback_epd: f64,
) -> SolverPrices {
    let cpd = if book.chaos_per_div.is_finite() && book.chaos_per_div > 0.0 {
        book.chaos_per_div
    } else if fallback_cpd.is_finite() && fallback_cpd > 0.0 {
        fallback_cpd
    } else {
        22.5
    };
    let epd = if book.ex_per_div.is_finite() && book.ex_per_div > 0.0 {
        book.ex_per_div
    } else if fallback_epd.is_finite() && fallback_epd > 0.0 {
        fallback_epd
    } else {
        250.0
    };
    let mut pr = SolverPrices::empty(cpd, epd);
    for (name, p) in &book.by_name {
        let chaos = if p.chaos.is_finite() && p.chaos > 0.0 {
            Some(p.chaos)
        } else if p.divine.is_finite() && p.divine > 0.0 {
            Some(p.divine * cpd)
        } else if p.exalted.is_finite() && p.exalted > 0.0 && epd > 0.0 {
            Some((p.exalted / epd) * cpd)
        } else {
            None
        };
        if let Some(c) = chaos {
            pr.insert(name, c);
        }
    }
    pr
}

/// Build live dynamic [`SolverPrices`] from a cached `poe.ninja` [`PriceBook`].
pub fn solver_prices_from_book(book: &PriceBook) -> SolverPrices {
    solver_prices_from_book_with_fallback(book, 0.0, 0.0)
}

/// Format a Divine value compactly for tiles/HUD (`1.4d`, `18c`, `1.2c`).
pub fn format_compact_val(div: f64, cpd: f64) -> String {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    if div.abs() < 0.85 {
        let c = div * eff_cpd;
        if c.abs() < 10.0 {
            format!("{c:.1}c")
        } else {
            format!("{c:.0}c")
        }
    } else if div.abs() >= 10.0 {
        format!("{div:.1}d")
    } else {
        format!("{div:.2}d")
    }
}

/// Format a signed Divine delta compactly (`+1.8d`, `+12c`).
pub fn format_compact_signed(div: f64, cpd: f64) -> String {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 {
        cpd
    } else {
        22.5
    };
    let sign = if div >= 0.0 { "+" } else { "-" };
    let abs_d = div.abs();
    if abs_d < 0.85 {
        let c = abs_d * eff_cpd;
        if c < 10.0 {
            format!("{sign}{c:.1}c")
        } else {
            format!("{sign}{c:.0}c")
        }
    } else if abs_d >= 10.0 {
        format!("{sign}{abs_d:.1}d")
    } else {
        format!("{sign}{abs_d:.2}d")
    }
}

/// Format a clear, actionable diagnostic when a Merchant or Craft Stash Trade2 scan finds `0`
/// matching items, surfacing any discovered public tabs / price-tags or active rate-limit cooldown.
pub fn format_empty_tab_diagnostic(
    scan_kind: &str,
    account: &str,
    league: &str,
    expected_filter: &str,
    discovered_tabs: &[String],
    discovered_price_tags: &[String],
    rate_limit_cooldown_secs: Option<u64>,
) -> String {
    let mut tabs: Vec<String> = discovered_tabs
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    tabs.sort();
    tabs.dedup();

    let mut tags: Vec<String> = discovered_price_tags
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    tags.sort();
    tags.dedup();

    let mut msg = format!(
        "0 {scan_kind} items matched for '{account}' in '{league}' (expected: {expected_filter})."
    );

    if let Some(secs) = rate_limit_cooldown_secs
        && secs > 0
    {
        msg.push_str(&format!(
            " Active GGG Trade2 rate-limit cooldown ({secs}s remaining) may have blocked results — wait and retry."
        ));
    }

    if !tabs.is_empty() || !tags.is_empty() {
        let mut parts = Vec::new();
        if !tabs.is_empty() {
            parts.push(format!("public tabs discovered: [{}]", tabs.join(", ")));
        }
        if !tags.is_empty() {
            parts.push(format!("price tags seen: [{}]", tags.join(", ")));
        }
        msg.push_str(&format!(
            " Observed {} — likely cause: mismatched tab name or price-tag currency/amount (verify your public tab buyout tag or craft_stash_config.json).",
            parts.join("; ")
        ));
    } else {
        msg.push_str(
            " No public tabs or buyout price tags were discovered — likely causes: (1) tab is not set to Public or lacks a matching price tag, (2) account name (including #discriminator) or league does not match, or (3) Trade2 indexing delay / rate-limit.",
        );
    }

    msg
}

/// Classify a V3-evaluated [`TradeStashEntry`] + [`CraftAdvisorReport`] into a [`CraftStashItem`]
/// with verdict, orb bucket, short badge tag, and human-readable summary line.
pub fn classify_v3_advisor_item(
    entry: &TradeStashEntry,
    report: &CraftAdvisorReport,
    prices: Option<&SolverPrices>,
) -> CraftStashItem {
    classify_v3_advisor_item_with_min_net(entry, report, prices, 0.0)
}

/// Classify a V3-evaluated [`TradeStashEntry`] + [`CraftAdvisorReport`] honoring an explicit
/// `min_craft_net_div` profit floor: items whose best craft net EV falls below `min_craft_net_div`
/// are demoted from `CRAFT` to `SELL` (or `JUNK` if below the `2c` vendor floor).
pub fn classify_v3_advisor_item_with_min_net(
    entry: &TradeStashEntry,
    report: &CraftAdvisorReport,
    prices: Option<&SolverPrices>,
    min_craft_net_div: f64,
) -> CraftStashItem {
    let cpd = prices
        .map(SolverPrices::effective_cpd)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(22.5);
    let slot_trim = report.slot_key.trim();

    // High-roll / roll-sensitive Unique guard: NEVER blindly mark JUNK or undercut to poe.ninja floor.
    if let Some(uroll) =
        poe2_merchant::analyze_unique_rolls(&entry.item_text).filter(|r| r.is_high_roll)
    {
        let display_name = if !entry.name.trim().is_empty() {
            entry.name.clone()
        } else if !uroll.name.trim().is_empty() {
            uroll.name.clone()
        } else {
            entry.base_type.clone()
        };
        let base = if !entry.base_type.trim().is_empty() {
            entry.base_type.clone()
        } else if !uroll.base_type.trim().is_empty() {
            uroll.base_type.clone()
        } else {
            display_name.clone()
        };
        let ninja_div = prices
            .and_then(|pr| {
                pr.price_chaos(&display_name)
                    .or_else(|| pr.price_chaos(&base))
            })
            .map(|ch| ch / cpd)
            .unwrap_or(0.0);
        let as_is_d = report.pricing.fair_div.max(0.0).max(ninja_div);
        let has_live_unique =
            report.pricing.source == V3PriceSource::LiveUnique && report.pricing.fair_div > 0.0;
        let (short_tag, best_move, summary_line) = if has_live_unique {
            (
                "SELL".to_string(),
                "Sell As-Is (live Unique comps)".to_string(),
                if uroll.range_mod_count > 0 {
                    format!(
                        "High-roll Unique ({:.0}% roll) — live Trade2 {}",
                        uroll.roll_pct,
                        format_listable_price(as_is_d, cpd)
                    )
                } else {
                    format!(
                        "High-roll Unique ({display_name}) — live Trade2 {}",
                        format_listable_price(as_is_d, cpd)
                    )
                },
            )
        } else {
            (
                "CHK".to_string(),
                "Check Trade2 (high-roll Unique)".to_string(),
                if uroll.range_mod_count > 0 {
                    format!("High-roll Unique ({:.0}% roll) — check Trade2", uroll.roll_pct)
                } else {
                    format!("High-roll Unique ({display_name}) — check Trade2")
                },
            )
        };
        return CraftStashItem {
            id: entry.id.clone(),
            name: display_name,
            base,
            rarity: entry.rarity.clone(),
            ilvl: if entry.ilvl > 0 {
                entry.ilvl
            } else {
                report.ilvl
            },
            slot: if slot_trim.is_empty() {
                "Unique".to_string()
            } else {
                slot_trim.to_string()
            },
            tab: entry.tab.clone(),
            x: entry.x,
            y: entry.y,
            w: entry.w.max(1),
            h: entry.h.max(1),
            price_tag: entry.price_tag.clone(),
            verdict: CraftVerdict::Sell,
            orb_bucket: OrbBucket::SellAsIs,
            short_tag,
            as_is_d,
            opt_ev_d: as_is_d,
            net_gain_d: 0.0,
            step_cost_d: 0.0,
            best_move,
            top_kind: "STOP".to_string(),
            summary_line,
            item_text: entry.item_text.clone(),
        };
    }

    let is_non_gear = slot_trim.is_empty()
        || slot_trim.eq_ignore_ascii_case("Unknown")
        || slot_trim.eq_ignore_ascii_case("Non-Craftable")
        || entry.rarity.eq_ignore_ascii_case("Currency")
        || entry.rarity.eq_ignore_ascii_case("Gem");
    if is_non_gear {
        let display_name = if !entry.name.trim().is_empty() {
            entry.name.clone()
        } else {
            entry.base_type.clone()
        };
        let base = if !entry.base_type.trim().is_empty() {
            entry.base_type.clone()
        } else {
            display_name.clone()
        };
        let ninja_chaos = prices.and_then(|pr| {
            pr.price_chaos(&base)
                .or_else(|| pr.price_chaos(&display_name))
        });
        let (as_is_d, short_tag, best_move, summary_line) = match ninja_chaos {
            Some(ch) if ch > 0.0 => {
                let d = ch / cpd;
                (
                    d,
                    "SELL".to_string(),
                    "Sell As-Is".to_string(),
                    format!("Sell As-Is {} (poe.ninja)", format_listable_price(d, cpd)),
                )
            }
            _ => (
                0.0,
                "CHECK".to_string(),
                "Inspect manually (non-gear)".to_string(),
                "Non-gear item — inspect manually (never auto-vendor)".to_string(),
            ),
        };
        return CraftStashItem {
            id: entry.id.clone(),
            name: display_name,
            base,
            rarity: entry.rarity.clone(),
            ilvl: entry.ilvl,
            slot: if slot_trim.is_empty() {
                "Non-Gear".to_string()
            } else {
                slot_trim.to_string()
            },
            tab: entry.tab.clone(),
            x: entry.x,
            y: entry.y,
            w: entry.w.max(1),
            h: entry.h.max(1),
            price_tag: entry.price_tag.clone(),
            verdict: CraftVerdict::Sell,
            orb_bucket: OrbBucket::Other,
            short_tag,
            as_is_d,
            opt_ev_d: as_is_d,
            net_gain_d: 0.0,
            step_cost_d: 0.0,
            best_move,
            top_kind: "STOP".to_string(),
            summary_line,
            item_text: entry.item_text.clone(),
        };
    }

    let junk_floor_d = 2.0 / cpd;
    let as_is_d = report.pricing.fair_div.max(0.0);
    let top = &report.verdict;
    let top_kind = map_advisor_move_to_kind(top);

    if report.pricing.source == V3PriceSource::Unavailable
        || top.badge.eq_ignore_ascii_case("CHECK")
    {
        return CraftStashItem {
            id: entry.id.clone(),
            name: if !entry.name.trim().is_empty() {
                entry.name.clone()
            } else {
                report.item_name.clone()
            },
            base: if !entry.base_type.trim().is_empty() {
                entry.base_type.clone()
            } else {
                report.base_type.clone()
            },
            rarity: if !entry.rarity.trim().is_empty() {
                entry.rarity.clone()
            } else {
                report.rarity.clone()
            },
            ilvl: entry.ilvl.max(report.ilvl),
            slot: if !slot_trim.is_empty() {
                slot_trim.to_string()
            } else {
                report.slot_key.clone()
            },
            tab: entry.tab.clone(),
            x: entry.x,
            y: entry.y,
            w: entry.w.max(1),
            h: entry.h.max(1),
            price_tag: entry.price_tag.clone(),
            verdict: CraftVerdict::Sell,
            orb_bucket: OrbBucket::Other,
            short_tag: "CHK".to_string(),
            as_is_d: 0.0,
            opt_ev_d: 0.0,
            net_gain_d: 0.0,
            step_cost_d: 0.0,
            best_move: "Check Manually".to_string(),
            top_kind: "CHECK".to_string(),
            summary_line: if report.rarity.eq_ignore_ascii_case("Unique")
                || entry.rarity.eq_ignore_ascii_case("Unique")
            {
                "Unique not in local price book — press F9 for live Trade2 comps".to_string()
            } else {
                "ML pricer unavailable/rate-limited — check live Trade2 comps".to_string()
            },
            item_text: entry.item_text.clone(),
        };
    }

    let is_stop = top_kind == "STOP";
    let is_vendor_kind = top_kind == "VENDOR";
    let opt_ev_d = top.ev_div.max(0.0);
    let step_cost_d = top.cost_div.max(0.0);
    let net_gain_d = if is_stop || is_vendor_kind {
        0.0
    } else {
        top.net_div
    };

    let eff_min_net = if min_craft_net_div.is_finite() && min_craft_net_div > 0.0 {
        MIN_CRAFT_NET_GAIN_D.max(min_craft_net_div)
    } else {
        MIN_CRAFT_NET_GAIN_D
    };

    // Detect if a positive craft was suppressed solely by a custom `min_craft_net_div` threshold.
    let skipped_craft_below_min: Option<(&str, f64)> =
        if min_craft_net_div.is_finite() && min_craft_net_div > 0.0 {
            if !is_stop
                && !is_vendor_kind
                && net_gain_d >= MIN_CRAFT_NET_GAIN_D
                && net_gain_d < eff_min_net - 1e-9
            {
                Some((top.short_name.as_str(), net_gain_d))
            } else if is_stop {
                report
                    .alternatives
                    .iter()
                    .find(|m| {
                        let k = map_advisor_move_to_kind(m);
                        k != "STOP"
                            && k != "VENDOR"
                            && m.net_div >= MIN_CRAFT_NET_GAIN_D
                            && m.net_div < eff_min_net - 1e-9
                    })
                    .map(|m| (m.short_name.as_str(), m.net_div))
            } else {
                None
            }
        } else {
            None
        };

    let is_exceptional_base = !report.is_corrupted
        && report.sockets > poe2_craft_solver::normal_max_sockets(&report.slot_key);
    let verdict = if is_vendor_kind
        || (report.pricing.source == V3PriceSource::Vendor
            && (is_stop || net_gain_d < eff_min_net - 1e-9))
        || (!is_exceptional_base
            && ((opt_ev_d < junk_floor_d && as_is_d < junk_floor_d)
                || (is_stop && as_is_d < junk_floor_d)))
    {
        CraftVerdict::Junk
    } else if !is_stop && !is_vendor_kind && net_gain_d >= eff_min_net - 1e-9 {
        CraftVerdict::Craft
    } else if is_exceptional_base || as_is_d >= junk_floor_d {
        CraftVerdict::Sell
    } else {
        CraftVerdict::Junk
    };

    let best_move = match verdict {
        CraftVerdict::Junk => "Vendor for Gold".to_string(),
        CraftVerdict::Sell => "Sell As-Is".to_string(),
        CraftVerdict::Craft => {
            if !top.target_mod.trim().is_empty() {
                format!("{} -> {}", top.short_name, top.target_mod)
            } else if !top.short_name.trim().is_empty() {
                top.short_name.clone()
            } else {
                "Craft".to_string()
            }
        }
    };

    let orb_bucket = if verdict == CraftVerdict::Craft && top_kind == "FINISH" {
        OrbBucket::ExaltOmen
    } else {
        OrbBucket::classify(verdict, top_kind, &best_move)
    };
    let short_tag = if verdict == CraftVerdict::Craft && top_kind == "FINISH" {
        "FINISH".to_string()
    } else if verdict == CraftVerdict::Craft && is_forgemark_kind(top_kind) {
        "HIDE".to_string()
    } else {
        short_tag_for_move(verdict, top_kind, &best_move)
    };

    let live_tag = match report.pricing.source {
        V3PriceSource::LiveCompsAndMl | V3PriceSource::LiveUnique => " [Live]",
        V3PriceSource::PoeNinjaUnique
        | V3PriceSource::LocalModel
        | V3PriceSource::MlPrior
        | V3PriceSource::Vendor
        | V3PriceSource::Unavailable => "",
    };

    let summary_line = match verdict {
        CraftVerdict::Junk => {
            format!(
                "Vendor for Gold (<2c; est {})",
                format_compact_val(opt_ev_d.max(as_is_d), cpd)
            )
        }
        CraftVerdict::Sell => {
            if let Some((skipped, skipped_net)) = skipped_craft_below_min {
                format!(
                    "Sell As-Is {}{live_tag} (best {} < {} min: {skipped})",
                    format_listable_price(as_is_d, cpd),
                    poe2_craft_solver::fmt_craft_net_div(skipped_net),
                    poe2_craft_solver::fmt_min_div_threshold(min_craft_net_div),
                )
            } else {
                format!(
                    "Sell As-Is {}{live_tag}",
                    format_listable_price(as_is_d, cpd)
                )
            }
        }
        CraftVerdict::Craft => {
            format!(
                "{} | EV {} ({} net, cost {}){live_tag}",
                best_move,
                format_compact_val(opt_ev_d, cpd),
                format_compact_signed(net_gain_d, cpd),
                format_compact_val(step_cost_d, cpd),
            )
        }
    };

    let display_name = if !entry.name.trim().is_empty() {
        entry.name.clone()
    } else if !report.item_name.trim().is_empty() {
        report.item_name.clone()
    } else {
        entry.base_type.clone()
    };

    let base = if !entry.base_type.trim().is_empty() {
        entry.base_type.clone()
    } else {
        report.base_type.clone()
    };

    CraftStashItem {
        id: entry.id.clone(),
        name: display_name,
        base,
        rarity: entry.rarity.clone(),
        ilvl: if entry.ilvl > 0 {
            entry.ilvl
        } else {
            report.ilvl
        },
        slot: report.slot_key.clone(),
        tab: entry.tab.clone(),
        x: entry.x,
        y: entry.y,
        w: entry.w.max(1),
        h: entry.h.max(1),
        price_tag: entry.price_tag.clone(),
        verdict,
        orb_bucket,
        short_tag,
        as_is_d,
        opt_ev_d,
        net_gain_d,
        step_cost_d,
        best_move,
        top_kind: top_kind.to_string(),
        summary_line,
        item_text: entry.item_text.clone(),
    }
}

fn make_skipped_item(entry: &TradeStashEntry, err: &str) -> CraftStashItem {
    if let Some(uroll) =
        poe2_merchant::analyze_unique_rolls(&entry.item_text).filter(|r| r.is_high_roll)
    {
        let display_name = if !entry.name.trim().is_empty() {
            entry.name.clone()
        } else if !uroll.name.trim().is_empty() {
            uroll.name.clone()
        } else {
            entry.base_type.clone()
        };
        let summary_line = if uroll.range_mod_count > 0 {
            format!("High-roll Unique ({:.0}% roll) — check Trade2", uroll.roll_pct)
        } else {
            format!("High-roll Unique ({display_name}) — check Trade2")
        };
        return CraftStashItem {
            id: entry.id.clone(),
            name: display_name,
            base: entry.base_type.clone(),
            rarity: entry.rarity.clone(),
            ilvl: entry.ilvl,
            slot: "Unique".to_string(),
            tab: entry.tab.clone(),
            x: entry.x,
            y: entry.y,
            w: entry.w.max(1),
            h: entry.h.max(1),
            price_tag: entry.price_tag.clone(),
            verdict: CraftVerdict::Sell,
            orb_bucket: OrbBucket::SellAsIs,
            short_tag: "CHK".to_string(),
            as_is_d: 0.0,
            opt_ev_d: 0.0,
            net_gain_d: 0.0,
            step_cost_d: 0.0,
            best_move: "Check Trade2 (high-roll Unique)".to_string(),
            top_kind: "STOP".to_string(),
            summary_line,
            item_text: entry.item_text.clone(),
        };
    }
    CraftStashItem {
        id: entry.id.clone(),
        name: if entry.name.is_empty() {
            entry.base_type.clone()
        } else {
            entry.name.clone()
        },
        base: entry.base_type.clone(),
        rarity: entry.rarity.clone(),
        ilvl: entry.ilvl,
        slot: "Unknown".to_string(),
        tab: entry.tab.clone(),
        x: entry.x,
        y: entry.y,
        w: entry.w.max(1),
        h: entry.h.max(1),
        price_tag: entry.price_tag.clone(),
        verdict: CraftVerdict::Sell,
        orb_bucket: OrbBucket::Other,
        short_tag: "CHECK".to_string(),
        as_is_d: 0.0,
        opt_ev_d: 0.0,
        net_gain_d: 0.0,
        step_cost_d: 0.0,
        best_move: "Inspect manually".to_string(),
        top_kind: "STOP".to_string(),
        summary_line: format!("Advisor skipped: {err}"),
        item_text: entry.item_text.clone(),
    }
}

/// Evaluate fetched [`TradeStashEntry`] items with the V3 2-pass pipeline:
/// - **Pass 1 (`0` Trade2 calls):** Warm `poe2price_cache.json` across all unique stash items in
///   ONE parallel `fetch_poe2price_batch` call, then run `advise_item_v3` (`allow_live_comps: false`)
///   on each unique item.
/// - **Pass 2 (Selective Live Trade2 Comps):** When `allow_live_comps` is true, confirm the top
///   craft/sell hits (`fair_div >= 2.0` or `verdict.net_div >= 1.5`, capped at
///   [`MAX_CRAFT_STASH_LIVE_COMP_CONFIRMATIONS`] = 12 per scan) via `advise_item_v3` with
///   `allow_live_comps: true`.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_trade_stash_entries_v3(
    entries: Vec<TradeStashEntry>,
    league: &str,
    league_dir: &Path,
    account: &str,
    grid_override: &HashMap<String, u32>,
    pdb: &Poe2Db,
    prices: &SolverPrices,
    existing_items: Option<&HashMap<String, CraftStashItem>>,
    min_craft_net_div: f64,
    allow_live_comps: bool,
    poesessid: Option<&str>,
) -> CraftStashSheet {
    evaluate_trade_stash_entries_v3_at(
        entries,
        league,
        league_dir,
        account,
        grid_override,
        pdb,
        prices,
        existing_items,
        min_craft_net_div,
        allow_live_comps,
        poesessid,
        Utc::now(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_trade_stash_entries_v3_at(
    entries: Vec<TradeStashEntry>,
    league: &str,
    league_dir: &Path,
    account: &str,
    grid_override: &HashMap<String, u32>,
    pdb: &Poe2Db,
    prices: &SolverPrices,
    existing_items: Option<&HashMap<String, CraftStashItem>>,
    min_craft_net_div: f64,
    allow_live_comps: bool,
    poesessid: Option<&str>,
    now: DateTime<Utc>,
) -> CraftStashSheet {
    struct UnsolvedGroup<'a> {
        text: &'a str,
        indices: Vec<usize>,
    }

    let now_epoch_s = now.timestamp();
    let (current_model_fp, latest_model_mtime_s) = current_model_mtime_state(league_dir);
    let meta_path = craft_stash_verdict_meta_path(league_dir);
    let meta_file_exists = meta_path.is_file();
    let prev_meta = load_verdict_meta(&meta_path);
    let legacy_sheet_ts = legacy_sheet_epoch_s(league_dir);
    let mut next_meta: HashMap<String, CraftStashVerdictMeta> = HashMap::with_capacity(entries.len());

    let cpd = prices.effective_cpd();
    let total_entries = entries.len();
    let mut results: Vec<Option<CraftStashItem>> = vec![None; total_entries];
    let mut unsolved_groups: Vec<UnsolvedGroup<'_>> = Vec::new();
    let mut text_to_group: HashMap<&str, usize> = HashMap::new();
    let mut reused_count = 0usize;

    let eff_min_net = if min_craft_net_div.is_finite() && min_craft_net_div > 0.0 {
        MIN_CRAFT_NET_GAIN_D.max(min_craft_net_div)
    } else {
        MIN_CRAFT_NET_GAIN_D
    };

    for (idx, entry) in entries.iter().enumerate() {
        let item_meta = prev_meta.get(&entry.id);
        let can_reuse = existing_items
            .and_then(|prev_map| prev_map.get(&entry.id))
            .and_then(|prev| {
                if prev.item_text != entry.item_text
                    || (prev.verdict == CraftVerdict::Craft && prev.net_gain_d < eff_min_net - 1e-9)
                    || (prev.verdict == CraftVerdict::Sell
                        && !prev.top_kind.eq_ignore_ascii_case("STOP")
                        && prev.net_gain_d >= eff_min_net - 1e-9)
                {
                    return None;
                }
                if is_unavailable_or_check_verdict(prev, item_meta) {
                    return None;
                }
                // Enforce the 6h price TTL AND local model / overrides mtime freshness against
                // the item's true original pricing metadata (never re-stamped on reuse).
                let resolved_meta = if let Some(m) = item_meta {
                    if is_verdict_expired(m.priced_at_epoch_s, now_epoch_s)
                        || is_verdict_model_stale(m, &current_model_fp, latest_model_mtime_s)
                    {
                        return None;
                    }
                    m.clone()
                } else if let Some(sheet_ts) = legacy_sheet_ts {
                    if is_verdict_expired(sheet_ts, now_epoch_s)
                        || (latest_model_mtime_s > 0 && latest_model_mtime_s > sheet_ts)
                    {
                        return None;
                    }
                    CraftStashVerdictMeta {
                        priced_at_epoch_s: sheet_ts,
                        price_source: if prev.summary_line.contains("[Live]") {
                            "LiveCompsAndMl".to_string()
                        } else {
                            "LegacyCached".to_string()
                        },
                        model_fingerprint: current_model_fp.clone(),
                    }
                } else if meta_file_exists {
                    // Sidecar exists on disk but lacks provenance for this item -> force re-price.
                    return None;
                } else {
                    // In-memory synthetic reuse without disk sidecar or prior sheet.
                    CraftStashVerdictMeta {
                        priced_at_epoch_s: now_epoch_s,
                        price_source: "Cached".to_string(),
                        model_fingerprint: current_model_fp.clone(),
                    }
                };
                Some((prev, resolved_meta))
            });
        if let Some((prev, orig_meta)) = can_reuse {
            let mut reused = prev.clone();
            // Refresh live stash placement & price tag in case the item moved tabs/slots.
            reused.tab = entry.tab.clone();
            reused.x = entry.x;
            reused.y = entry.y;
            reused.w = entry.w.max(1);
            reused.h = entry.h.max(1);
            reused.price_tag = entry.price_tag.clone();
            // Preserve the item's original `priced_at_epoch_s` & `price_source` so TTL expires 6h
            // from original pricing, never extended by re-stamping fresh `at_utc`.
            next_meta.insert(entry.id.clone(), orig_meta);
            results[idx] = Some(reused);
            reused_count += 1;
        } else if let Some(&g_idx) = text_to_group.get(entry.item_text.as_str()) {
            unsolved_groups[g_idx].indices.push(idx);
        } else {
            let g_idx = unsolved_groups.len();
            text_to_group.insert(entry.item_text.as_str(), g_idx);
            unsolved_groups.push(UnsolvedGroup {
                text: entry.item_text.as_str(),
                indices: vec![idx],
            });
        }
    }

    if !unsolved_groups.is_empty() {
        let total_unique = unsolved_groups.len();
        let total_unsolved = total_entries - reused_count;
        if reused_count > 0 {
            eprintln!(
                "[craft-stash] reusing {reused_count} unchanged items, running V3 Pass 1 on {total_unsolved} items ({total_unique} unique)..."
            );
        } else if total_unique >= 4 {
            eprintln!(
                "[craft-stash] running V3 Pass 1 on {total_unsolved} items ({total_unique} unique)..."
            );
        }

        // Pass 1: Run V3 Craft Advisor with `allow_live_comps: false` directly against ONE
        // pre-loaded `Arc<LocalFactorModel>` + `Arc<ModelOverridesFile>` (zero per-batch cache
        // mutex / `fs::metadata` overhead across Depth-1 & Depth-2).
        let local_model = load_local_factor_model_cached_arc(league_dir, league);
        let model_overrides = load_model_overrides_cached_arc(league_dir);
        let mut reports: Vec<std::result::Result<CraftAdvisorReport, String>> =
            Vec::with_capacity(total_unique);
        for (idx, group) in unsolved_groups.iter().enumerate() {
            let req = CraftAdvisorRequest {
                item_text: group.text,
                league,
                league_dir,
                pdb,
                prices,
                allow_live_comps: false,
                no_cache: false,
                min_craft_net_div,
                min_confidence: poe2_merchant::DEFAULT_MIN_CONFIDENCE,
                allow_auto_resolve_queue: false,
                poesessid,
                bin_override: None,
            };
            let res = advise_item_v3_offline_with_model(&req, &local_model, &model_overrides)
                .map_err(|e| format!("{e:#}"));
            reports.push(res);
            let done = idx + 1;
            if total_unique >= 8 && (done.is_multiple_of(25) || done == total_unique) {
                eprintln!("[craft-stash] V3 Pass 1 evaluated {done}/{total_unique} unique items...");
            }
        }

        // Pass 2: Selective live Trade2 comp confirmation on top hits (capped at 12 per scan)
        if allow_live_comps {
            let mut top_candidates: Vec<(usize, f64)> = reports
                .iter()
                .enumerate()
                .filter_map(|(g_idx, res)| {
                    let rep = res.as_ref().ok()?;
                    let kind = map_advisor_move_to_kind(&rep.verdict);
                    let craft_net = if kind == "STOP" || kind == "VENDOR" {
                        0.0
                    } else {
                        rep.verdict.net_div
                    };
                    if rep.pricing.fair_div >= 2.0 || craft_net >= 1.5 {
                        Some((g_idx, craft_net.max(rep.pricing.fair_div)))
                    } else {
                        None
                    }
                })
                .collect();
            top_candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
            top_candidates.truncate(MAX_CRAFT_STASH_LIVE_COMP_CONFIRMATIONS);

            if !top_candidates.is_empty() {
                eprintln!(
                    "[craft-stash] V3 Pass 2 confirming {} top hit(s) against live Trade2 comps...",
                    top_candidates.len()
                );
                for (g_idx, _) in top_candidates {
                    let req = CraftAdvisorRequest {
                        item_text: unsolved_groups[g_idx].text,
                        league,
                        league_dir,
                        pdb,
                        prices,
                        allow_live_comps: true,
                        no_cache: false,
                        min_craft_net_div,
                        min_confidence: poe2_merchant::DEFAULT_MIN_CONFIDENCE,
                        allow_auto_resolve_queue: true,
                        poesessid,
                        bin_override: None,
                    };
                    if let Ok(live_rep) = advise_item_v3(&req) {
                        reports[g_idx] = Ok(live_rep);
                    }
                }
            }
        }

        // Re-read model mtime fingerprint after Pass 2 in case live comps updated `local_factor_model.json`.
        let (final_model_fp, _) = current_model_mtime_state(league_dir);
        for (group, rep) in unsolved_groups.into_iter().zip(reports) {
            match rep {
                Ok(report) => {
                    let src_label = v3_price_source_label(report.pricing.source).to_string();
                    for orig_idx in group.indices {
                        let classified = classify_v3_advisor_item_with_min_net(
                            &entries[orig_idx],
                            &report,
                            Some(prices),
                            min_craft_net_div,
                        );
                        next_meta.insert(
                            classified.id.clone(),
                            CraftStashVerdictMeta {
                                priced_at_epoch_s: now_epoch_s,
                                price_source: src_label.clone(),
                                model_fingerprint: final_model_fp.clone(),
                            },
                        );
                        results[orig_idx] = Some(classified);
                    }
                }
                Err(err) => {
                    for orig_idx in group.indices {
                        let skipped = make_skipped_item(&entries[orig_idx], &err);
                        next_meta.insert(
                            skipped.id.clone(),
                            CraftStashVerdictMeta {
                                priced_at_epoch_s: now_epoch_s,
                                price_source: "Skipped".to_string(),
                                model_fingerprint: final_model_fp.clone(),
                            },
                        );
                        results[orig_idx] = Some(skipped);
                    }
                }
            }
        }
    }

    if !next_meta.is_empty() || meta_file_exists {
        save_verdict_meta(&meta_path, &next_meta);
    }

    let items: Vec<CraftStashItem> = results.into_iter().flatten().collect();
    let tabs = rebuild_craft_stash_tabs(&items, grid_override);

    CraftStashSheet {
        schema_version: CRAFT_STASH_SCHEMA_VERSION,
        at_utc: now.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        league: league.to_string(),
        account: account.to_string(),
        chaos_per_div: cpd,
        grid_rect: None,
        tabs,
        items,
        done_ids: HashSet::new(),
    }
}

/// Rebuild per-tab metadata with auto-detected 12 vs 24 quad grid (honoring `grid_override`).
/// Unpriced `CHK` / `CHECK` (`as_is_d <= 0.0`) items are NOT counted as `sell` so failed-pricer
/// entries never inflate SELL counts.
pub(crate) fn rebuild_craft_stash_tabs(
    items: &[CraftStashItem],
    grid_override: &HashMap<String, u32>,
) -> HashMap<String, CraftStashTabMeta> {
    let mut tabs: HashMap<String, CraftStashTabMeta> = HashMap::new();
    let mut max_extents: HashMap<String, u32> = HashMap::new();
    for it in items {
        let ext = (it.x + it.w.max(1)).max(it.y + it.h.max(1));
        max_extents
            .entry(it.tab.clone())
            .and_modify(|m| *m = (*m).max(ext))
            .or_insert(ext);

        let meta = tabs.entry(it.tab.clone()).or_insert_with(|| CraftStashTabMeta {
            name: it.tab.clone(),
            grid: DEFAULT_GRID_DIM,
            total: 0,
            craft: 0,
            sell: 0,
            junk: 0,
        });
        meta.total += 1;
        match it.verdict {
            CraftVerdict::Craft => meta.craft += 1,
            CraftVerdict::Sell => {
                if !(is_unavailable_or_check_verdict(it, None) && it.as_is_d <= 0.0) {
                    meta.sell += 1;
                }
            }
            CraftVerdict::Junk => meta.junk += 1,
        }
    }

    for (tab_name, meta) in &mut tabs {
        if let Some(&ov) = grid_override.get(tab_name) {
            meta.grid = normalize_grid_dim(ov);
        } else if max_extents.get(tab_name).copied().unwrap_or(0) > DEFAULT_GRID_DIM {
            meta.grid = QUAD_GRID_DIM;
        } else {
            meta.grid = DEFAULT_GRID_DIM;
        }
    }

    tabs
}

/// Mass-failure guard for Craft Stash scans: if a previous `craft_stash_sheet.json` had priced
/// items AND the new scan suffers `> 50%` `Unavailable` / `CHECK` failures (e.g. HTTP 429 storm
/// or cold `--cached` run), preserve prior valid verdicts for every failed item (keeping original
/// `priced_at_epoch_s` metadata and refreshing live tab/coords), rebuild tab counts, and emit a
/// clear `tracing::warn!`.
///
/// Returns `(preserved_count, should_skip_disk_overwrite)`.
pub(crate) fn reconcile_degraded_craft_stash_sheet(
    new_sheet: &mut CraftStashSheet,
    prev_sheet: Option<&CraftStashSheet>,
    prev_meta: &HashMap<String, CraftStashVerdictMeta>,
    next_meta: &mut HashMap<String, CraftStashVerdictMeta>,
    now_epoch_s: i64,
    grid_override: &HashMap<String, u32>,
) -> (usize, bool) {
    let Some(prev) = prev_sheet else {
        return (0, false);
    };
    if prev.items.is_empty() || new_sheet.items.is_empty() {
        return (0, false);
    }

    let prev_valid: HashMap<&str, &CraftStashItem> = prev
        .items
        .iter()
        .filter(|it| !is_unavailable_or_check_verdict(it, prev_meta.get(&it.id)))
        .map(|it| (it.id.as_str(), it))
        .collect();
    if prev_valid.is_empty() {
        return (0, false);
    }

    let total_new = new_sheet.items.len();
    let failed_new = new_sheet
        .items
        .iter()
        .filter(|it| is_unavailable_or_check_verdict(it, next_meta.get(&it.id)))
        .count();
    let overlapping_prev_valid = new_sheet
        .items
        .iter()
        .filter(|it| prev_valid.contains_key(it.id.as_str()))
        .count();
    let regressed = new_sheet
        .items
        .iter()
        .filter(|it| {
            is_unavailable_or_check_verdict(it, next_meta.get(&it.id))
                && prev_valid.contains_key(it.id.as_str())
        })
        .count();

    let mass_degraded = failed_new * 2 > total_new
        || (overlapping_prev_valid > 0 && regressed * 2 > overlapping_prev_valid);
    if !mass_degraded {
        return (0, false);
    }

    let prev_sheet_ts = DateTime::parse_from_rfc3339(prev.at_utc.trim())
        .ok()
        .map(|dt| dt.timestamp())
        .unwrap_or(0);

    let mut preserved = 0usize;
    let mut preserved_non_expired = 0usize;
    for item in &mut new_sheet.items {
        if !is_unavailable_or_check_verdict(item, next_meta.get(&item.id)) {
            continue;
        }
        let Some(&prev_item) = prev_valid.get(item.id.as_str()) else {
            continue;
        };
        if !prev_item.item_text.is_empty()
            && !item.item_text.is_empty()
            && prev_item.item_text != item.item_text
        {
            continue;
        }
        let orig_meta = prev_meta
            .get(&item.id)
            .cloned()
            .unwrap_or_else(|| CraftStashVerdictMeta {
                priced_at_epoch_s: prev_sheet_ts,
                price_source: if prev_item.summary_line.contains("[Live]") {
                    "LiveCompsAndMl".to_string()
                } else {
                    "Cached".to_string()
                },
                model_fingerprint: String::new(),
            });
        if !is_verdict_expired(orig_meta.priced_at_epoch_s, now_epoch_s) {
            preserved_non_expired += 1;
        }
        let mut restored = prev_item.clone();
        restored.tab = item.tab.clone();
        restored.x = item.x;
        restored.y = item.y;
        restored.w = item.w.max(1);
        restored.h = item.h.max(1);
        restored.price_tag = item.price_tag.clone();
        *item = restored;
        next_meta.insert(item.id.clone(), orig_meta);
        preserved += 1;
    }

    if preserved > 0 {
        new_sheet.tabs = rebuild_craft_stash_tabs(&new_sheet.items, grid_override);
        tracing::warn!(
            preserved,
            preserved_non_expired,
            failed_new,
            total_new,
            "craft-stash scan mass-degraded (>50% Unavailable/429); preserved previous priced verdicts instead of wiping sheet"
        );
        eprintln!(
            "[craft-stash] WARNING: {failed_new}/{total_new} items failed to price (Unavailable/429); preserved {preserved} prior priced verdicts instead of wiping craft_stash_sheet.json"
        );
        (preserved, false)
    } else {
        tracing::warn!(
            failed_new,
            total_new,
            prev_valid_count = prev_valid.len(),
            "craft-stash scan mass-degraded (>50% Unavailable/429) with 0 preservable items; refusing to overwrite existing priced craft_stash_sheet.json"
        );
        eprintln!(
            "[craft-stash] WARNING: {failed_new}/{total_new} items failed to price (Unavailable/429); keeping existing craft_stash_sheet.json on disk untouched"
        );
        (0, true)
    }
}

/// Evict stale or corrupted `craft_stash_item_cache.json` entries (e.g. raw Python dict-reprs,
/// `Item Class: Unknown`, or Magic items whose explicit mod lines were stripped) so `--refresh`
/// re-fetches and rebuilds them cleanly. Returns the number of evicted entries.
pub fn purge_corrupted_item_cache(cache: &mut HashMap<String, TradeStashEntry>) -> usize {
    purge_corrupted_item_cache_with_db(cache, &Poe2Db::empty())
}

/// Evict stale or corrupted `craft_stash_item_cache.json` entries using `pdb` (`poe2db_1_0.json`)
/// for data-driven stale merged-prefix eviction. Returns the number of evicted entries.
pub fn purge_corrupted_item_cache_with_db(
    cache: &mut HashMap<String, TradeStashEntry>,
    pdb: &Poe2Db,
) -> usize {
    let before = cache.len();
    cache.retain(|_, entry| !is_corrupted_item_text_with_db(&entry.item_text, pdb));
    before.saturating_sub(cache.len())
}

fn load_craft_stash_item_cache(
    path: &Path,
    from_cache_only: bool,
    force_rescan: bool,
    pdb: &Poe2Db,
) -> HashMap<String, TradeStashEntry> {
    if force_rescan && !from_cache_only {
        eprintln!(
            "[craft-stash] --force enabled: bypassing craft_stash_item_cache.json for full clean re-fetch"
        );
        return HashMap::new();
    }
    let mut item_cache: HashMap<String, TradeStashEntry> = match std::fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str(&raw) {
            Ok(parsed) => parsed,
            Err(err) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %err,
                    "corrupt craft_stash_item_cache.json; ignoring cached entries"
                );
                HashMap::new()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "failed to read craft_stash_item_cache.json; ignoring cached entries"
            );
            HashMap::new()
        }
    };
    let purged = purge_corrupted_item_cache_with_db(&mut item_cache, pdb);
    if purged > 0 {
        eprintln!(
            "[craft-stash] purged {purged} corrupted/stale item_cache entries for clean re-fetch"
        );
    }
    item_cache
}

/// Shared end-to-end runner for BOTH `pcb craft-stash --refresh` and the GPUI **"Scan Wisdom Tabs"** button:
/// 1. Loads `craft_stash_config.json` (applying any CLI overrides).
/// 2. Queries Trade2 public buyout listings for the configured account + Wisdom prices (`997/998/999`).
/// 3. Loads `poe2db_1_0.json` and cached `poe.ninja` currency rates.
/// 4. Runs the V3 2-pass pipeline (`fetch_poe2price_batch` + `advise_item_v3` Pass 1 offline ML
///    followed by Pass 2 live Trade2 comp confirmation on top hits) and classifies `CRAFT` / `SELL` / `JUNK`.
/// 5. Atomically persists `craft_stash_sheet.json` and merges any existing `craft_stash_done.json`.
pub fn run_craft_stash_scan(
    opts: &CraftStashScanOptions,
    trade: Option<&TradeClient>,
) -> Result<CraftStashSheet> {
    let cfg_path = craft_stash_config_path(&opts.state_dir, &opts.league);
    let mut cfg = load_craft_stash_config_checked(&cfg_path)?;

    if let Some(ref acct) = opts.account_override
        && !acct.trim().is_empty()
    {
        cfg.account = acct.trim().to_string();
    }
    if let Some(ref cur) = opts.currency_override
        && !cur.trim().is_empty()
    {
        cfg.currency = cur.trim().to_string();
    }
    if let Some(ref prices) = opts.prices_override
        && !prices.is_empty()
    {
        cfg.prices = prices.clone();
        cfg.auto_discover_wisdom = false;
    }

    if !cfg.is_configured() {
        bail!(
            "Craft Stash account is not configured. Create {} with {{\"account\":\"YourName#1234\",\"currency\":\"wisdom\",\"prices\":[997,998,999]}} or pass --account.",
            cfg_path.display()
        );
    }

    let league_dir = league_state_dir(&opts.state_dir, &opts.league);
    let poe2db_path = resolve_solver_artifact(
        &opts.state_dir,
        &opts.data_dir,
        &opts.league,
        "poe2db_1_0.json",
    );
    let pdb = load_poe2db_checked(poe2db_path.as_deref())?;

    let item_cache_path = league_dir.join("craft_stash_item_cache.json");
    let mut item_cache: HashMap<String, TradeStashEntry> = load_craft_stash_item_cache(
        &item_cache_path,
        opts.from_cache_only,
        opts.force_rescan,
        &pdb,
    );

    let poesessid: Option<String> = trade.and_then(TradeClient::current_session_cookie);

    let entries = if opts.from_cache_only {
        if item_cache.is_empty() {
            bail!(
                "No cached Wisdom items found at {}. Run `pcb craft-stash --refresh` first.",
                item_cache_path.display()
            );
        }
        let mut cached: Vec<TradeStashEntry> = item_cache.values().cloned().collect();
        cached.sort_by(|a, b| a.tab.cmp(&b.tab).then_with(|| (a.y, a.x).cmp(&(b.y, b.x))));
        cached
    } else {
        let owned_trade;
        let client = match trade {
            Some(t) => t,
            None => {
                owned_trade = TradeClient::with_state_dir(&opts.state_dir);
                &owned_trade
            }
        };

        let fetched = if cfg.auto_discover_wisdom {
            client
                .fetch_account_buyout_all_stash_cached_with_checkpoint(
                    &opts.league,
                    &cfg.account,
                    &cfg.currency,
                    &mut item_cache,
                    Some(&item_cache_path),
                )
                .context("Trade2 Wisdom-tab auto-discovery buyout scan failed")?
        } else {
            client
                .fetch_account_buyout_stash_cached_with_checkpoint(
                    &opts.league,
                    &cfg.account,
                    &cfg.currency,
                    &cfg.prices,
                    &mut item_cache,
                    Some(&item_cache_path),
                )
                .context("Trade2 Wisdom-tab buyout scan failed")?
        };

        // Keep only current live IDs + persist cache atomically so unchanged items skip /fetch on rescan.
        let active_ids: HashSet<&str> = fetched.iter().map(|e| e.id.as_str()).collect();
        item_cache.retain(|k, _| active_ids.contains(k.as_str()));
        match serde_json::to_vec(&item_cache) {
            Ok(bytes) => {
                if let Err(e) = atomic_write_bytes(&item_cache_path, &bytes) {
                    tracing::warn!(
                        path = %item_cache_path.display(),
                        error = %e,
                        "failed to persist craft_stash_item_cache.json"
                    );
                }
            }
            Err(e) => {
                tracing::warn!(
                    path = %item_cache_path.display(),
                    error = %e,
                    "failed to serialize craft_stash_item_cache.json"
                );
            }
        }
        fetched
    };

    if entries.is_empty() {
        let rl_path = poe2_merchant::trade2_rate_limit_path(&league_dir);
        let cooldown = poe2_merchant::remaining_cooldown_secs(&rl_path);
        let (disc_tabs, disc_tags) =
            discover_cached_tabs_and_tags(&league_dir.join("merchant_item_cache.json"));
        let diag = format_empty_tab_diagnostic(
            "Craft Stash",
            &cfg.account,
            &opts.league,
            &cfg.prices_summary(),
            &disc_tabs,
            &disc_tags,
            (cooldown > 0).then_some(cooldown),
        );
        eprintln!("[craft-stash] {diag}");
    }

    let ninja = NinjaClient::new(opts.state_dir.join("ninja"));
    let book = ninja.load_cached_book(&opts.league);
    let solver_prices = solver_prices_from_book(&book);

    let sheet_path = craft_stash_sheet_path(&opts.state_dir, &opts.league);
    let meta_path = craft_stash_verdict_meta_path(&league_dir);
    let prev_sheet = CraftStashSheet::load(&sheet_path).ok();
    let prev_meta = load_verdict_meta(&meta_path);

    let existing_items: Option<HashMap<String, CraftStashItem>> =
        if !opts.from_cache_only && !opts.force_rescan {
            load_reusable_existing_items(&sheet_path, poe2db_path.as_deref(), &league_dir)
        } else {
            None
        };

    let now = Utc::now();
    let mut sheet = evaluate_trade_stash_entries_v3_at(
        entries,
        &opts.league,
        &league_dir,
        &cfg.account,
        &cfg.grid_override,
        &pdb,
        &solver_prices,
        existing_items.as_ref(),
        opts.min_craft_net_div,
        !opts.from_cache_only,
        poesessid.as_deref(),
        now,
    );

    let mut next_meta = load_verdict_meta(&meta_path);
    let (preserved, skip_overwrite) = reconcile_degraded_craft_stash_sheet(
        &mut sheet,
        prev_sheet.as_ref(),
        &prev_meta,
        &mut next_meta,
        now.timestamp(),
        &cfg.grid_override,
    );
    if preserved > 0 {
        save_verdict_meta(&meta_path, &next_meta);
    }

    if !skip_overwrite {
        sheet
            .save_atomic(&sheet_path)
            .with_context(|| format!("failed to save {}", sheet_path.display()))?;
    }

    let done_path = craft_stash_done_path(&opts.state_dir, &opts.league);
    let done = load_done_state_checked(&done_path)?;
    sheet.merge_done_state(&done);

    Ok(sheet)
}

fn path_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// Extract any known tab names and price tags from a cached JSON map (`merchant_item_cache.json`
/// or `craft_stash_item_cache.json`) so empty-tab diagnostics can report what WAS discovered.
pub(crate) fn discover_cached_tabs_and_tags(cache_path: &Path) -> (Vec<String>, Vec<String>) {
    let Ok(raw) = std::fs::read_to_string(cache_path) else {
        return (Vec::new(), Vec::new());
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return (Vec::new(), Vec::new());
    };
    let entries_obj = val
        .get("entries")
        .and_then(|e| e.as_object())
        .or_else(|| val.as_object());
    let Some(map) = entries_obj else {
        return (Vec::new(), Vec::new());
    };
    let mut tabs = Vec::new();
    let mut tags = Vec::new();
    for entry in map.values() {
        if let Some(t) = entry.get("tab").and_then(|v| v.as_str())
            && !t.trim().is_empty()
        {
            tabs.push(t.trim().to_string());
        }
        if let Some(p) = entry.get("price_tag").and_then(|v| v.as_str())
            && !p.trim().is_empty()
        {
            tags.push(p.trim().to_string());
        }
    }
    (tabs, tags)
}

/// Load existing `craft_stash_sheet.json` items for incremental reuse, invalidating the cache if
/// `poe2db_1_0.json`, `local_factor_model.json`, or `model_overrides.json` is newer than
/// `sheet_path`.
fn load_reusable_existing_items(
    sheet_path: &Path,
    poe2db_path: Option<&Path>,
    league_dir: &Path,
) -> Option<HashMap<String, CraftStashItem>> {
    let sheet_mtime = path_mtime(sheet_path)?;
    if let Some(pdb) = poe2db_path
        && let Some(pdb_mtime) = path_mtime(pdb)
        && pdb_mtime > sheet_mtime
    {
        return None;
    }
    let model_path = local_factor_model_path(league_dir);
    if let Some(model_mtime) = path_mtime(&model_path)
        && model_mtime > sheet_mtime
    {
        return None;
    }
    let overrides_path = model_overrides_path(league_dir);
    if let Some(overrides_mtime) = path_mtime(&overrides_path)
        && overrides_mtime > sheet_mtime
    {
        return None;
    }
    let sheet = match CraftStashSheet::load(sheet_path) {
        Ok(s) => s,
        Err(err) => {
            tracing::warn!(
                path = %sheet_path.display(),
                error = %err,
                "corrupt craft_stash_sheet.json; bypassing incremental verdict cache"
            );
            return None;
        }
    };
    let map: HashMap<String, CraftStashItem> = sheet
        .items
        .into_iter()
        .map(|it| (it.id.clone(), it))
        .collect();
    (!map.is_empty()).then_some(map)
}

/// Load `craft_stash_sheet.json` for `league` and merge `craft_stash_done.json` sidecar IDs.
pub fn load_craft_stash_sheet(state_dir: &Path, league: &str) -> Option<CraftStashSheet> {
    let mut sheet = CraftStashSheet::load_for_league(state_dir, league)?;
    let done_path = craft_stash_done_path(state_dir, league);
    match DoneState::load(&done_path) {
        Ok(done) => sheet.merge_done_state(&done),
        Err(err) => {
            tracing::warn!(
                path = %done_path.display(),
                error = %err,
                "corrupt craft_stash_done.json; returning sheet without done overlay"
            );
        }
    }
    Some(sheet)
}

/// Generate F7 Craft Stash overlay labels for a single tab, honoring a `min_gain_div` craft
/// cutoff so items below `min_gain_div` are never highlighted as `CRAFT` on the HUD (demoting to
/// `SELL` if sellable as-is, or a quiet dim `✕` if junk).
///
/// Returns `(labels, craft_cnt, sell_cnt, junk_cnt)`.
pub fn overlay_labels_with_min_gain(
    sheet: &CraftStashSheet,
    tab_name: &str,
    min_gain_div: f64,
) -> (Vec<HudLabel>, usize, usize, usize) {
    let grid_rect = sheet.grid_rect.unwrap_or_default();
    let grid_dim_u32 = sheet.grid_dim_for_tab(tab_name);
    let grid_dim = grid_dim_u32 as f64;
    let cpd = sheet.effective_cpd();
    let junk_floor_d = 2.0 / cpd;
    let eff_min_gain = if min_gain_div.is_finite() && min_gain_div > 0.0 {
        min_gain_div
    } else {
        0.0
    };

    let mut labels = Vec::new();
    let mut craft_cnt = 0usize;
    let mut sell_cnt = 0usize;
    let mut junk_cnt = 0usize;

    for it in sheet.items.iter().filter(|i| i.tab == tab_name) {
        if sheet.done_ids.contains(&it.id) {
            continue;
        }
        let rect = it.tile_rect_in_grid(grid_rect, grid_dim_u32);
        let x0 = rect.x.round() as i32;
        let y0 = rect.y.round() as i32;
        let x1 = (rect.x + rect.width).round() as i32;
        let y1 = (rect.y + rect.height).round() as i32;
        let bounds = PixelBox::new(x0, y0, (x1 - x0).max(16), (y1 - y0).max(16));

        let base_font = if grid_dim > 12.0 { 11.5 } else { 15.5 };
        let effective_verdict = match it.verdict {
            CraftVerdict::Craft if it.net_gain_d < eff_min_gain => {
                if it.as_is_d >= junk_floor_d {
                    CraftVerdict::Sell
                } else {
                    CraftVerdict::Junk
                }
            }
            other => other,
        };

        match effective_verdict {
            CraftVerdict::Junk => {
                junk_cnt += 1;
                labels.push(HudLabel {
                    bounds,
                    text: "✕".to_string(),
                    tier: PriceTier::Low,
                    mark: Some("JUNK".into()),
                    caption: Some(it.name.clone()),
                    highlight: false,
                    unit_hint: None,
                    show_div_icon: false,
                    color: Some("#A85C5C".into()),
                    font_size: Some(if grid_dim > 12.0 { 9.5 } else { 11.5 }),
                    dim: true,
                });
            }
            CraftVerdict::Craft => {
                craft_cnt += 1;
                let tag = if it.short_tag.trim().is_empty() {
                    "CRAFT".to_string()
                } else {
                    it.short_tag.clone()
                };
                let gain_hint = format_compact_signed(it.net_gain_d, cpd);
                let hex = if it.net_gain_d >= 1.0 {
                    "#4DF273"
                } else {
                    "#F0C850"
                };
                labels.push(HudLabel {
                    bounds,
                    text: tag,
                    tier: PriceTier::High,
                    mark: Some("CRAFT".into()),
                    caption: Some(it.best_move.clone()),
                    highlight: true,
                    unit_hint: Some(gain_hint),
                    show_div_icon: false,
                    color: Some(hex.into()),
                    font_size: Some(base_font),
                    dim: false,
                });
            }
            CraftVerdict::Sell => {
                if is_unavailable_or_check_verdict(it, None) && it.as_is_d <= 0.0 {
                    labels.push(HudLabel {
                        bounds,
                        text: "CHK".to_string(),
                        tier: PriceTier::Low,
                        mark: Some("CHECK".into()),
                        caption: Some(it.name.clone()),
                        highlight: false,
                        unit_hint: None,
                        show_div_icon: false,
                        color: Some("#F0C850".into()),
                        font_size: Some(if grid_dim > 12.0 { 10.5 } else { 13.5 }),
                        dim: false,
                    });
                } else {
                    sell_cnt += 1;
                    let price = format_listable_price(it.as_is_d, cpd);
                    labels.push(HudLabel {
                        bounds,
                        text: price,
                        tier: PriceTier::Normal,
                        mark: Some("SELL".into()),
                        caption: Some(it.name.clone()),
                        highlight: true,
                        unit_hint: Some("SELL".into()),
                        show_div_icon: false,
                        color: Some("#66B8FF".into()),
                        font_size: Some(if grid_dim > 12.0 { 11.0 } else { 14.5 }),
                        dim: false,
                    });
                }
            }
        }
    }

    (labels, craft_cnt, sell_cnt, junk_cnt)
}

/// Build a Direct2D `HudScene` overlaying a single Craft Stash (Wisdom) tab directly on PoE2's
/// stash grid (`F7`), applying a `min_gain_div` craft cutoff so filtered-out items do not display
/// as `CRAFT` on the HUD.
pub fn build_craft_stash_overlay_frame_with_min_gain(
    sheet: &CraftStashSheet,
    tab_name: &str,
    tab_idx: usize,
    tab_count: usize,
    screen: PixelBox,
    theme: &HudTheme,
    min_gain_div: f64,
) -> (HudScene, PixelBox) {
    let view = GameView::new(screen.width, screen.height);
    let grid_rect = sheet.grid_rect.unwrap_or_default();
    let (labels, craft_cnt, sell_cnt, junk_cnt) =
        overlay_labels_with_min_gain(sheet, tab_name, min_gain_div);

    let summary_line = if tab_count > 1 {
        format!(
            "Craft Stash \"{tab_name}\" · {craft_cnt} craft · {sell_cnt} sell · {junk_cnt} junk · F7 next ({}/{})",
            tab_idx + 1,
            tab_count
        )
    } else {
        format!(
            "Craft Stash \"{tab_name}\" · {craft_cnt} craft · {sell_cnt} sell · {junk_cnt} junk · F7 next"
        )
    };
    let summary_anchor = PixelBox::new(
        grid_rect.x.round() as i32,
        (grid_rect.y - 44.0).max(8.0).round() as i32,
        grid_rect.width.round() as i32,
        36,
    );

    let panel_x =
        ((grid_rect.x - 16.0).max(0.0) * view.scale).round() as i32 + view.crop_left + screen.x;
    let panel_y = ((grid_rect.y - 120.0).max(0.0) * view.scale).round() as i32 + screen.y;
    let panel_w = ((grid_rect.width + 64.0) * view.scale).round() as i32;
    let panel_h = ((grid_rect.height + 240.0) * view.scale).round() as i32;
    let panel_screen_rect = PixelBox::new(panel_x, panel_y, panel_w, panel_h);

    let scene = HudScene {
        screen,
        scale: view.scale,
        crop_left: view.crop_left,
        labels,
        summary_lines: vec![summary_line],
        summary_anchor: Some(summary_anchor),
        cutouts: Vec::new(),
        filter_badges: Vec::new(),
        upgrade_card: None,
        unveil_card: None,
        expedition_card: None,
        theme: theme.clone(),
    };
    (scene, panel_screen_rect)
}

/// Build a Direct2D `HudScene` overlaying a single Craft Stash (Wisdom) tab directly on PoE2's
/// stash grid (`F7`), plus the screen-space panel bounding box so clicks inside the stash do not
/// dismiss the overlay.
pub fn build_craft_stash_overlay_frame(
    sheet: &CraftStashSheet,
    tab_name: &str,
    tab_idx: usize,
    tab_count: usize,
    screen: PixelBox,
    theme: &HudTheme,
) -> (HudScene, PixelBox) {
    build_craft_stash_overlay_frame_with_min_gain(
        sheet, tab_name, tab_idx, tab_count, screen, theme, 0.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use poe2_merchant::{PriceReliability, V3PriceVerdict};

    fn sample_entry(id: &str, tab: &str, x: u32, y: u32) -> TradeStashEntry {
        TradeStashEntry {
            id: id.into(),
            tab: tab.into(),
            x,
            y,
            w: 2,
            h: 2,
            price_tag: "999 wisdom".into(),
            name: "Storm Stride".into(),
            base_type: "Sekhema Sandals".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            item_text: "Item Class: Boots\nRarity: Rare\nStorm Stride\nSekhema Sandals".into(),
        }
    }

    fn make_v3_report(
        fair_div: f64,
        move_id: &str,
        badge: &str,
        short_name: &str,
        ev_div: f64,
        cost_div: f64,
        source: V3PriceSource,
    ) -> CraftAdvisorReport {
        let net_div = if move_id == "stop" || move_id == "vendor" {
            0.0
        } else {
            ev_div - fair_div
        };
        let verdict = AdvisorMove {
            move_id: move_id.into(),
            short_name: short_name.into(),
            action_label: short_name.into(),
            badge: badge.into(),
            target_slot: String::new(),
            target_mod: String::new(),
            cost_div,
            ev_div,
            net_div,
            hit_prob: 0.75,
            expected_downside_div: 0.0,
            transparent_summary: format!("{short_name} (EV {ev_div:.2}d)"),
            outcomes: Vec::new(),
            plan_steps: Vec::new(),
            top_mod_odds: Vec::new(),
            ..Default::default()
        };
        CraftAdvisorReport {
            item_name: "Storm Stride".into(),
            base_type: "Sekhema Sandals".into(),
            slot_key: "Boots (INT)".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            quality: 20,
            sockets: 2,
            prefixes: 2,
            suffixes: 2,
            max_prefixes: 3,
            max_suffixes: 3,
            is_crafted: false,
            is_fractured: false,
            is_desecrated: false,
            is_corrupted: false,
            observed_es: 210,
            projected_es: 210,
            pricing: V3PriceVerdict {
                fair_div,
                fast_div: fair_div * 0.82,
                as_is_ml_div: fair_div,
                projected_ml_div: None,
                ml_estimate: None,
                live_comps: None,
                source,
                reliability: PriceReliability::Moderate,
                projected_es: Some(210),
                observed_es: Some(210),
                unfinished_finish_note: None,
                elapsed_ms: 5,
                ..Default::default()
            },
            verdict: verdict.clone(),
            alternatives: vec![verdict],
            warnings: Vec::new(),
            elapsed_ms: 10,
            depth: 2,
            search_depth_reached: 2,
            policy_states_explored: 1,
            confidence_score: 75,
            confidence_gated: false,
            confidence_error: None,
            auto_resolve_queued: false,
        }
    }

    #[test]
    fn classify_v3_advisor_item_distinguishes_junk_sell_and_craft() {
        let entry = sample_entry("e1", "Craft", 0, 0);
        let pr = SolverPrices::empty(20.0, 200.0);

        // < 2c (0.10d at 20c/d) -> JUNK
        let r_junk = make_v3_report(
            0.03,
            "vendor",
            "VENDOR",
            "Vendor for Gold",
            0.03,
            0.0,
            V3PriceSource::Vendor,
        );
        let junk = classify_v3_advisor_item(&entry, &r_junk, Some(&pr));
        assert_eq!(junk.verdict, CraftVerdict::Junk);
        assert_eq!(junk.orb_bucket, OrbBucket::Junk);
        assert_eq!(junk.short_tag, "JUNK");

        // STOP with >= 2c -> SELL
        let r_sell = make_v3_report(
            1.40,
            "stop",
            "STOP",
            "Sell As-Is",
            1.40,
            0.0,
            V3PriceSource::LiveCompsAndMl,
        );
        let sell = classify_v3_advisor_item(&entry, &r_sell, Some(&pr));
        assert_eq!(sell.verdict, CraftVerdict::Sell);
        assert_eq!(sell.orb_bucket, OrbBucket::SellAsIs);
        assert_eq!(sell.short_tag, "SELL");
        assert!(sell.summary_line.contains("[Live]"));

        // Positive net gain >= 0.05d -> CRAFT with matching orb bucket & short tag
        let r_craft = make_v3_report(
            1.20,
            "essence_horror",
            "HORROR",
            "Essence of Horror",
            3.40,
            0.80,
            V3PriceSource::LiveCompsAndMl,
        );
        let craft = classify_v3_advisor_item(&entry, &r_craft, Some(&pr));
        assert_eq!(craft.verdict, CraftVerdict::Craft);
        assert_eq!(craft.orb_bucket, OrbBucket::Essence);
        assert_eq!(craft.short_tag, "HORROR");
        assert!((craft.net_gain_d - 2.20).abs() < 1e-6);

        // Tiny net gain (< 0.05d) on sellable item -> SELL instead of churning clicks
        let r_tiny = make_v3_report(
            1.20,
            "exalt_open_p",
            "EXALT",
            "Greater Exalt",
            1.22,
            0.05,
            V3PriceSource::MlPrior,
        );
        let tiny = classify_v3_advisor_item(&entry, &r_tiny, Some(&pr));
        assert_eq!(tiny.verdict, CraftVerdict::Sell);
    }

    #[test]
    fn build_craft_stash_overlay_frame_renders_all_verdicts_and_f7_banner() {
        let pr = SolverPrices::empty(25.0, 250.0);
        let mut tabs = HashMap::new();
        tabs.insert(
            "Wisdom1".into(),
            CraftStashTabMeta {
                name: "Wisdom1".into(),
                grid: 12,
                total: 3,
                craft: 1,
                sell: 1,
                junk: 1,
            },
        );
        let sheet = CraftStashSheet {
            schema_version: CRAFT_STASH_SCHEMA_VERSION,
            at_utc: "2026-12-18T12:00:00Z".into(),
            league: "Conquerors of Wraeclast".into(),
            account: "TestExile#1234".into(),
            chaos_per_div: 25.0,
            grid_rect: None,
            tabs,
            items: vec![
                classify_v3_advisor_item(
                    &sample_entry("c1", "Wisdom1", 0, 0),
                    &make_v3_report(
                        1.0,
                        "bloodvial_eldra",
                        "CRAFT",
                        "Bloodvial of Eldra",
                        2.8,
                        0.4,
                        V3PriceSource::LiveCompsAndMl,
                    ),
                    Some(&pr),
                ),
                classify_v3_advisor_item(
                    &sample_entry("s1", "Wisdom1", 2, 0),
                    &make_v3_report(
                        1.4,
                        "stop",
                        "STOP",
                        "Sell As-Is",
                        1.4,
                        0.0,
                        V3PriceSource::MlPrior,
                    ),
                    Some(&pr),
                ),
                classify_v3_advisor_item(
                    &sample_entry("j1", "Wisdom1", 4, 0),
                    &make_v3_report(
                        0.02,
                        "vendor",
                        "VENDOR",
                        "Vendor for Gold",
                        0.02,
                        0.0,
                        V3PriceSource::Vendor,
                    ),
                    Some(&pr),
                ),
            ],
            done_ids: HashSet::new(),
        };

        let screen = PixelBox::new(0, 0, 2560, 1440);
        let (scene, panel) = build_craft_stash_overlay_frame(
            &sheet,
            "Wisdom1",
            0,
            3,
            screen,
            &HudTheme::default(),
        );
        assert_eq!(scene.labels.len(), 3);
        let craft_lbl = scene
            .labels
            .iter()
            .find(|l| l.text == "ELDRA")
            .expect("CRAFT ELDRA label");
        assert!(craft_lbl.highlight);
        assert_eq!(craft_lbl.unit_hint.as_deref(), Some("+1.80d"));
        assert_eq!(craft_lbl.bounds.x, 22);
        assert_eq!(craft_lbl.bounds.y, 168);

        let junk_lbl = scene
            .labels
            .iter()
            .find(|l| l.mark.as_deref() == Some("JUNK"))
            .expect("JUNK label");
        assert_eq!(junk_lbl.text, "✕");
        assert!(junk_lbl.dim);
        assert!(!junk_lbl.highlight);

        let sell_lbl = scene
            .labels
            .iter()
            .find(|l| l.unit_hint.as_deref() == Some("SELL"))
            .expect("SELL label");
        assert_eq!(sell_lbl.text, "35c");
        assert_eq!(sell_lbl.color.as_deref(), Some("#66B8FF"));

        let banner = &scene.summary_lines[0];
        assert!(banner.contains("Craft Stash \"Wisdom1\""));
        assert!(banner.contains("1 craft · 1 sell · 1 junk"));
        assert!(banner.contains("F7 next (1/3)"));
        assert!(panel.holds(400, 500));
        assert!(!panel.holds(1600, 500));

        // Min-gain cutoff filters sub-threshold CRAFT items out of CRAFT (demoting to SELL when valuable as-is)
        let (filtered_scene, _) = build_craft_stash_overlay_frame_with_min_gain(
            &sheet,
            "Wisdom1",
            0,
            3,
            screen,
            &HudTheme::default(),
            2.0,
        );
        assert!(
            filtered_scene
                .labels
                .iter()
                .all(|l| l.mark.as_deref() != Some("CRAFT")),
            "1.80d gain craft should not be flagged CRAFT under 2.0d min_gain cutoff"
        );
        assert_eq!(
            filtered_scene
                .labels
                .iter()
                .filter(|l| l.mark.as_deref() == Some("SELL"))
                .count(),
            2
        );
        assert!(filtered_scene.summary_lines[0].contains("0 craft · 2 sell · 1 junk"));
    }

    #[test]
    fn evaluate_v3_reuses_unchanged_cached_items_and_updates_coordinates() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_craft_stash_v3_cache_reuse_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut e0 = sample_entry("item-0", "Wisdom1", 0, 0);
        e0.item_text = "Item Class: Boots\nRarity: Rare\nStorm Stride\nSekhema Sandals\n--------\nItem Level: 82\n--------\n+30 to maximum Energy Shield".into();

        let mut cached_item = classify_v3_advisor_item(
            &e0,
            &make_v3_report(
                2.5,
                "stop",
                "STOP",
                "Sell As-Is",
                2.5,
                0.0,
                V3PriceSource::LiveCompsAndMl,
            ),
            Some(&SolverPrices::empty(25.0, 250.0)),
        );
        cached_item.summary_line = "CACHED_V3_SENTINEL".into();
        let mut cached_map = HashMap::new();
        cached_map.insert(cached_item.id.clone(), cached_item);

        // Move the item to a new tab & coordinates while keeping identical item_text
        let mut moved = e0.clone();
        moved.tab = "MovedTab".into();
        moved.x = 4;
        moved.y = 6;

        let pdb = Poe2Db::empty();
        let prices = SolverPrices::empty(25.0, 250.0);
        let sheet = evaluate_trade_stash_entries_v3(
            vec![moved],
            "Conquerors of Wraeclast",
            &dir,
            "TestExile#1234",
            &HashMap::new(),
            &pdb,
            &prices,
            Some(&cached_map),
            0.0,
            false,
            None,
        );

        assert_eq!(sheet.items.len(), 1);
        assert_eq!(sheet.items[0].summary_line, "CACHED_V3_SENTINEL");
        assert_eq!(sheet.items[0].tab, "MovedTab");
        assert_eq!((sheet.items[0].x, sheet.items[0].y), (4, 6));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn purge_corrupted_item_cache_evicts_dict_repr_unknown_class_and_stripped_magic() {
        let mk = |id: &str, rarity: &str, txt: &str| TradeStashEntry {
            id: id.into(),
            tab: "Craft".into(),
            x: 0,
            y: 0,
            w: 2,
            h: 2,
            price_tag: "999 wisdom".into(),
            name: String::new(),
            base_type: "Noble Circlet".into(),
            rarity: rarity.into(),
            ilvl: 82,
            item_text: txt.into(),
        };

        let mut cache = HashMap::new();
        cache.insert(
            "bad-dict".into(),
            mk(
                "bad-dict",
                "Magic",
                "Item Class: Helmets\nRarity: Magic\nNoble Circlet\n--------\nItem Level: 82\n--------\n{'description': '74% increased Energy Shield'}",
            ),
        );
        cache.insert(
            "bad-unknown".into(),
            mk(
                "bad-unknown",
                "Magic",
                "Item Class: Unknown\nRarity: Magic\nNoble Circlet\n--------\nItem Level: 82\n--------\n74% increased Energy Shield",
            ),
        );
        cache.insert(
            "bad-stripped-magic".into(),
            mk(
                "bad-stripped-magic",
                "Magic",
                "Item Class: Body Armours\nRarity: Magic\nGrand Conjurer Mantle\n--------\nArmour: 442 (augmented)\n--------\nItem Level: 81",
            ),
        );
        cache.insert(
            "good-magic".into(),
            mk(
                "good-magic",
                "Magic",
                "Item Class: Helmets\nRarity: Magic\nDauntless Noble Circlet\n--------\nEnergy Shield: 136 (augmented)\n--------\nItem Level: 82\n--------\n74% increased Energy Shield",
            ),
        );
        cache.insert(
            "good-normal".into(),
            mk(
                "good-normal",
                "Normal",
                "Item Class: Helmets\nRarity: Normal\nNoble Circlet\n--------\nItem Level: 82",
            ),
        );

        let purged = purge_corrupted_item_cache(&mut cache);
        assert_eq!(purged, 3);
        assert!(!cache.contains_key("bad-dict"));
        assert!(!cache.contains_key("bad-unknown"));
        assert!(!cache.contains_key("bad-stripped-magic"));
        assert!(cache.contains_key("good-magic"));
        assert!(cache.contains_key("good-normal"));
    }

    #[test]
    fn craft_stash_force_rescan_bypasses_listing_id_cache() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_craft_stash_force_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache_path = dir.join("craft_stash_item_cache.json");
        let mut entries: HashMap<String, TradeStashEntry> = HashMap::new();
        entries.insert("cs-1".into(), sample_entry("cs-1", "Wisdom1", 0, 0));
        std::fs::write(&cache_path, serde_json::to_vec(&entries).unwrap()).unwrap();

        let pdb = Poe2Db::empty();
        assert_eq!(load_craft_stash_item_cache(&cache_path, false, false, &pdb).len(), 1);
        assert!(
            load_craft_stash_item_cache(&cache_path, false, true, &pdb).is_empty(),
            "force_rescan=true must bypass craft_stash_item_cache.json"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn solver_prices_from_book_maps_forgemarks_and_rejects_zero_or_missing() {
        use crate::market::{Price, PriceBook};

        let mut book = PriceBook::new("Conquerors of Wraeclast");
        book.chaos_per_div = 26.13;
        book.ex_per_div = 260.0;
        book.by_name.insert(
            "Crimson Iron".into(),
            Price {
                divine: 0.00417,
                exalted: 1.08,
                chaos: 0.109,
                listings: None,
                category: "Forgemarks".into(),
                ..Default::default()
            },
        );
        book.by_name.insert(
            "Sanguine Iron".into(),
            Price {
                divine: 0.7895,
                exalted: 205.0,
                chaos: 0.0, // fallback to divine * cpd when chaos==0
                listings: None,
                category: "Forgemarks".into(),
                ..Default::default()
            },
        );
        book.by_name.insert(
            "Broken Zero Orb".into(),
            Price {
                divine: 0.0,
                exalted: 0.0,
                chaos: 0.0,
                listings: None,
                category: "Forgemarks".into(),
                ..Default::default()
            },
        );

        let pr = solver_prices_from_book(&book);
        assert!(
            (pr.price_chaos("Crimson Iron").unwrap() - 0.109).abs() < 1e-6,
            "Crimson Iron chaos price preserved"
        );
        assert!(
            (pr.price_chaos("Sanguine Iron").unwrap() - 0.7895 * 26.13).abs() < 1e-4,
            "Sanguine Iron falls back cleanly to divine * cpd"
        );
        assert!(
            pr.price_chaos("Broken Zero Orb").is_none(),
            "Zero-priced entries MUST NOT be inserted as 0.00d"
        );
        assert!(
            pr.price_chaos("Undying Hide").is_none(),
            "Missing entries MUST return None (never 0.00d)"
        );
    }

    #[test]
    fn non_gear_currency_and_keys_are_never_marked_junk() {
        let mut pr = SolverPrices::empty(25.0, 300.0);
        pr.insert("Bloodvial of Eldra", 55.0);

        let mut bloodvial = sample_entry("bv1", "~price 999 wisdom", 10, 19);
        bloodvial.name = String::new();
        bloodvial.base_type = "Bloodvial of Eldra".into();
        bloodvial.rarity = "Currency".into();
        let mut rep_empty_slot = make_v3_report(
            0.0,
            "vendor",
            "VENDOR",
            "Vendor for Gold",
            0.0,
            0.0,
            V3PriceSource::Vendor,
        );
        rep_empty_slot.slot_key = String::new();

        let item_bv = classify_v3_advisor_item(&bloodvial, &rep_empty_slot, Some(&pr));
        assert_eq!(item_bv.verdict, CraftVerdict::Sell);
        assert_eq!(item_bv.short_tag, "SELL");
        assert!((item_bv.as_is_d - 2.2).abs() < 0.05);

        let mut key = sample_entry("rk1", "~price 999 wisdom", 10, 3);
        key.name = String::new();
        key.base_type = "Twilight Reliquary Key".into();
        key.rarity = "Rare".into();
        let item_key = classify_v3_advisor_item(&key, &rep_empty_slot, Some(&pr));
        assert_eq!(item_key.verdict, CraftVerdict::Sell);
        assert_eq!(item_key.short_tag, "CHECK");
        assert!(!item_key.best_move.contains("Vendor"));
    }

    #[test]
    fn classify_v3_advisor_item_honors_min_craft_net_div_threshold() {
        let entry = sample_entry("e-min", "Craft", 0, 0);
        let pr = SolverPrices::empty(20.0, 200.0);

        // +0.15d net gain: CRAFT when threshold is 0.0, SELL when threshold is 1.0
        let rep_low = make_v3_report(
            2.0,
            "forgemark_2x",
            "HIDE",
            "2x Incurable Hide",
            2.15,
            0.70,
            V3PriceSource::LiveCompsAndMl,
        );
        let item_off = classify_v3_advisor_item_with_min_net(&entry, &rep_low, Some(&pr), 0.0);
        assert_eq!(item_off.verdict, CraftVerdict::Craft);

        let item_filtered = classify_v3_advisor_item_with_min_net(&entry, &rep_low, Some(&pr), 1.0);
        assert_eq!(item_filtered.verdict, CraftVerdict::Sell);
        assert_eq!(item_filtered.best_move, "Sell As-Is");
        assert!(
            item_filtered.summary_line.contains("+0.15d < 1.0d min"),
            "unexpected summary: {}",
            item_filtered.summary_line
        );

        // +5.0d net gain: stays CRAFT even with threshold 1.0
        let rep_hi = make_v3_report(
            2.0,
            "forgemark_2x",
            "HIDE",
            "2x Incurable Hide",
            7.0,
            0.70,
            V3PriceSource::LiveCompsAndMl,
        );
        let item_hi = classify_v3_advisor_item_with_min_net(&entry, &rep_hi, Some(&pr), 1.0);
        assert_eq!(item_hi.verdict, CraftVerdict::Craft);
    }

    #[test]
    fn high_roll_unique_never_marked_junk_and_gets_chk_tag_in_craft_stash() {
        let mut entry = sample_entry("u-hi", "Wisdom1", 0, 0);
        entry.name = "Wanderlust".into();
        entry.base_type = "Wrapped Sandals".into();
        entry.rarity = "Unique".into();
        entry.item_text = "\
Item Class: Boots
Rarity: Unique
Wanderlust
Wrapped Sandals
--------
Item Level: 75
--------
+19(10-20) to maximum Energy Shield
24(15-25)% increased Movement Speed"
            .into();

        // Even when advisor says VENDOR and fair_div=0.0, high-roll Unique must stay Sell + CHK!
        let rep_junk = make_v3_report(
            0.0,
            "vendor",
            "VENDOR",
            "Vendor for Gold",
            0.0,
            0.0,
            V3PriceSource::Vendor,
        );
        let classified = classify_v3_advisor_item(&entry, &rep_junk, None);
        assert_eq!(classified.verdict, CraftVerdict::Sell);
        assert_eq!(classified.short_tag, "CHK");
        assert!(
            classified.summary_line.contains("High-roll Unique")
                && classified.summary_line.contains("check Trade2"),
            "unexpected high-roll unique summary: {}",
            classified.summary_line
        );
    }

    #[test]
    fn empty_tab_diagnostic_reports_discovered_tabs_tags_and_rate_limits() {
        let with_tabs = format_empty_tab_diagnostic(
            "Craft Stash",
            "Exile#1234",
            "Conquerors of Wraeclast",
            "997/998/999 wisdom",
            &["Dump".into(), "Boots".into(), "Dump".into()],
            &["10 chaos".into(), "2 divine".into()],
            None,
        );
        assert!(with_tabs.contains("0 Craft Stash items"));
        assert!(with_tabs.contains("public tabs discovered: [Boots, Dump]"));
        assert!(with_tabs.contains("price tags seen: [10 chaos, 2 divine]"));
        assert!(with_tabs.contains("mismatched tab name or price-tag"));

        let no_tabs_rl = format_empty_tab_diagnostic(
            "Merchant",
            "Exile#1234",
            "Conquerors of Wraeclast",
            "public merchant buyouts",
            &[],
            &[],
            Some(42),
        );
        assert!(no_tabs_rl.contains("rate-limit cooldown (42s remaining)"));
        assert!(no_tabs_rl.contains("No public tabs or buyout price tags were discovered"));
    }

    #[test]
    fn cached_check_or_unavailable_verdicts_are_never_reused() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_craft_stash_no_reuse_check_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut e0 = sample_entry("item-check", "Wisdom1", 0, 0);
        e0.item_text = "Item Class: Boots\nRarity: Rare\nStorm Stride\nSekhema Sandals\n--------\nItem Level: 82\n--------\n+30 to maximum Energy Shield".into();

        // Simulate a cached verdict produced during an HTTP 429 / Unavailable failure.
        let mut check_item = classify_v3_advisor_item(
            &e0,
            &make_v3_report(
                0.0,
                "stop",
                "CHECK",
                "Check Manually",
                0.0,
                0.0,
                V3PriceSource::Unavailable,
            ),
            Some(&SolverPrices::empty(25.0, 250.0)),
        );
        check_item.summary_line = "STALE_CHECK_SENTINEL".into();
        assert!(is_unavailable_or_check_verdict(&check_item, None));

        let mut cached_map = HashMap::new();
        cached_map.insert(check_item.id.clone(), check_item);

        // Even with a fresh sidecar timestamp, `CHECK` / `Unavailable` MUST NOT be reused.
        let t0 = DateTime::parse_from_rfc3339("2026-12-26T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut meta = HashMap::new();
        meta.insert(
            "item-check".to_string(),
            CraftStashVerdictMeta {
                priced_at_epoch_s: t0.timestamp(),
                price_source: "Unavailable".to_string(),
                model_fingerprint: String::new(),
            },
        );
        save_verdict_meta(&craft_stash_verdict_meta_path(&dir), &meta);

        let pdb = Poe2Db::empty();
        let prices = SolverPrices::empty(25.0, 250.0);
        let sheet = evaluate_trade_stash_entries_v3_at(
            vec![e0],
            "Conquerors of Wraeclast",
            &dir,
            "TestExile#1234",
            &HashMap::new(),
            &pdb,
            &prices,
            Some(&cached_map),
            0.0,
            false,
            None,
            t0 + chrono::Duration::minutes(5),
        );

        assert_eq!(sheet.items.len(), 1);
        assert_ne!(
            sheet.items[0].summary_line, "STALE_CHECK_SENTINEL",
            "CHECK / Unavailable cached verdicts MUST be re-evaluated, never reused"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_verdicts_expire_after_6h_ttl_without_restamping_priced_at() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_craft_stash_ttl_6h_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut e0 = sample_entry("item-ttl", "Wisdom1", 0, 0);
        e0.item_text = "Item Class: Boots\nRarity: Rare\nStorm Stride\nSekhema Sandals\n--------\nItem Level: 82\n--------\n+30 to maximum Energy Shield".into();

        let mut cached_item = classify_v3_advisor_item(
            &e0,
            &make_v3_report(
                2.5,
                "stop",
                "STOP",
                "Sell As-Is",
                2.5,
                0.0,
                V3PriceSource::LiveCompsAndMl,
            ),
            Some(&SolverPrices::empty(25.0, 250.0)),
        );
        cached_item.summary_line = "CACHED_TTL_SENTINEL".into();
        let mut cached_map = HashMap::new();
        cached_map.insert(cached_item.id.clone(), cached_item);

        let t0 = DateTime::parse_from_rfc3339("2026-12-26T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let meta_path = craft_stash_verdict_meta_path(&dir);
        let mut initial_meta = HashMap::new();
        initial_meta.insert(
            "item-ttl".to_string(),
            CraftStashVerdictMeta {
                priced_at_epoch_s: t0.timestamp(),
                price_source: "LiveCompsAndMl".to_string(),
                model_fingerprint: String::new(),
            },
        );
        save_verdict_meta(&meta_path, &initial_meta);

        let pdb = Poe2Db::empty();
        let prices = SolverPrices::empty(25.0, 250.0);

        // At T0 + 4h (< 6h TTL): reused, AND sidecar MUST retain original `priced_at_epoch_s == T0`
        let t_4h = t0 + chrono::Duration::hours(4);
        let sheet_4h = evaluate_trade_stash_entries_v3_at(
            vec![e0.clone()],
            "Conquerors of Wraeclast",
            &dir,
            "TestExile#1234",
            &HashMap::new(),
            &pdb,
            &prices,
            Some(&cached_map),
            0.0,
            false,
            None,
            t_4h,
        );
        assert_eq!(sheet_4h.items[0].summary_line, "CACHED_TTL_SENTINEL");
        let meta_after_4h = load_verdict_meta(&meta_path);
        assert_eq!(
            meta_after_4h.get("item-ttl").map(|m| m.priced_at_epoch_s),
            Some(t0.timestamp()),
            "reusing a cached verdict MUST preserve original priced_at_epoch_s, not re-stamp T+4h"
        );

        // At T0 + 6h + 1s (>= 21_600s TTL from original T0, even though only 2h since T+4h scan!):
        // MUST expire and re-evaluate instead of reusing forever.
        let t_expired = t0 + chrono::Duration::seconds(CRAFT_STASH_VERDICT_TTL_SECS + 1);
        let sheet_expired = evaluate_trade_stash_entries_v3_at(
            vec![e0],
            "Conquerors of Wraeclast",
            &dir,
            "TestExile#1234",
            &HashMap::new(),
            &pdb,
            &prices,
            Some(&cached_map),
            0.0,
            false,
            None,
            t_expired,
        );
        assert_ne!(
            sheet_expired.items[0].summary_line, "CACHED_TTL_SENTINEL",
            "verdict older than 6h (21_600s) MUST expire and re-price"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_config_poe2db_and_done_files_propagate_errors() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_craft_stash_corrupt_files_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "CorruptTest";
        let lg_dir = league_state_dir(&dir, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        // 1. Corrupt craft_stash_config.json MUST NOT pretend "account is not configured"
        let cfg_path = craft_stash_config_path(&dir, league);
        std::fs::write(&cfg_path, "{ not valid json !!!").unwrap();
        let cfg_err = load_craft_stash_config_checked(&cfg_path)
            .expect_err("corrupt config must error");
        assert!(
            format!("{cfg_err:#}").contains("corrupt config"),
            "unexpected cfg err: {cfg_err:#}"
        );

        let opts_corrupt_cfg = CraftStashScanOptions {
            league: league.into(),
            state_dir: dir.clone(),
            data_dir: dir.join("data"),
            account_override: None,
            currency_override: None,
            prices_override: None,
            from_cache_only: true,
            force_rescan: false,
            min_craft_net_div: 0.0,
        };
        let scan_cfg_err = run_craft_stash_scan(&opts_corrupt_cfg, None)
            .expect_err("run_craft_stash_scan must fail on corrupt config");
        let scan_cfg_msg = format!("{scan_cfg_err:#}");
        assert!(
            scan_cfg_msg.contains("corrupt config") && !scan_cfg_msg.contains("not configured"),
            "must report corrupt config rather than 'not configured': {scan_cfg_msg}"
        );

        // 2. Corrupt poe2db_1_0.json MUST propagate error instead of silent empty Poe2Db
        let bad_pdb_path = lg_dir.join("poe2db_1_0.json");
        std::fs::write(&bad_pdb_path, "{ broken poe2db").unwrap();
        let pdb_err = load_poe2db_checked(Some(&bad_pdb_path))
            .expect_err("corrupt poe2db must error");
        assert!(
            format!("{pdb_err:#}").contains("poe2db_1_0.json"),
            "unexpected pdb err: {pdb_err:#}"
        );

        // 3. Corrupt craft_stash_done.json MUST propagate error instead of silent empty set
        let bad_done_path = craft_stash_done_path(&dir, league);
        std::fs::write(&bad_done_path, "[unclosed json").unwrap();
        let done_err = load_done_state_checked(&bad_done_path)
            .expect_err("corrupt done file must error");
        assert!(
            format!("{done_err:#}").contains("corrupt done-state"),
            "unexpected done err: {done_err:#}"
        );

        // Missing done file still returns empty DoneState cleanly
        let missing_done = lg_dir.join("missing_done.json");
        assert!(load_done_state_checked(&missing_done).unwrap().done_ids.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgemark_short_tag_is_hide_never_desec() {
        let entry = sample_entry("fm1", "Craft", 0, 0);
        let pr = SolverPrices::empty(25.0, 250.0);

        for (move_id, badge, short_name) in [
            ("forgemark_2x", "HIDE", "2x Incurable Hide"),
            ("forgemark_1x", "HIDE", "1x Incurable Hide"),
            ("forgemark_1x", "CRAFT", "Auric Gold"),
            ("forgemark_1x", "CRAFT", "Sanguine Iron"),
            ("custom_fm", "CRAFT", "2x Undying Hide"),
            ("custom_fm", "CRAFT", "Eternal Gold"),
            ("custom_fm", "CRAFT", "Sovereign Iron"),
        ] {
            let rep = make_v3_report(
                1.0,
                move_id,
                badge,
                short_name,
                4.5,
                0.7,
                V3PriceSource::LiveCompsAndMl,
            );
            let item = classify_v3_advisor_item(&entry, &rep, Some(&pr));
            assert_eq!(item.verdict, CraftVerdict::Craft);
            assert_eq!(
                item.short_tag, "HIDE",
                "Forgemark '{short_name}' (id={move_id}) MUST tag as HIDE, not DESEC (got {})",
                item.short_tag
            );
            assert_eq!(item.orb_bucket, OrbBucket::Desecrate);
        }

        // Genuine Abyssal Desecration (Preserved Rib) must still tag as DESEC.
        let rep_desec = make_v3_report(
            1.0,
            "desecrate_open_p",
            "DESECRATE",
            "Preserved Rib (Prefix)",
            3.5,
            0.3,
            V3PriceSource::LiveCompsAndMl,
        );
        let desec_item = classify_v3_advisor_item(&entry, &rep_desec, Some(&pr));
        assert_eq!(desec_item.verdict, CraftVerdict::Craft);
        assert_eq!(desec_item.short_tag, "DESEC");
    }

    #[test]
    fn unavailable_or_check_item_is_tagged_chk_and_excluded_from_sell_counts() {
        let entry = sample_entry("unavail-1", "Wisdom1", 0, 0);
        let pr = SolverPrices::empty(25.0, 250.0);
        let rep = make_v3_report(
            0.0,
            "stop",
            "CHECK",
            "Check Manually",
            0.0,
            0.0,
            V3PriceSource::Unavailable,
        );
        let item = classify_v3_advisor_item(&entry, &rep, Some(&pr));
        assert_eq!(item.short_tag, "CHK");
        assert_eq!(item.top_kind, "CHECK");
        assert_eq!(item.orb_bucket, OrbBucket::Other);
        assert!(is_unavailable_or_check_verdict(&item, None));

        // Tab summary & F7 overlay must NOT inflate SELL counts with unpriced 0.0d CHK items.
        let tabs = rebuild_craft_stash_tabs(std::slice::from_ref(&item), &HashMap::new());
        assert_eq!(tabs["Wisdom1"].sell, 0);
        assert_eq!(tabs["Wisdom1"].total, 1);

        let sheet = CraftStashSheet {
            schema_version: CRAFT_STASH_SCHEMA_VERSION,
            at_utc: "2026-12-26T12:00:00Z".into(),
            league: "Conquerors of Wraeclast".into(),
            account: "TestExile#1234".into(),
            chaos_per_div: 25.0,
            grid_rect: None,
            tabs,
            items: vec![item],
            done_ids: HashSet::new(),
        };
        let (labels, craft_cnt, sell_cnt, junk_cnt) =
            overlay_labels_with_min_gain(&sheet, "Wisdom1", 0.0);
        assert_eq!((craft_cnt, sell_cnt, junk_cnt), (0, 0, 0));
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].text, "CHK");
        assert_eq!(labels[0].mark.as_deref(), Some("CHECK"));
    }

    #[test]
    fn craft_stash_cached_runs_offline_and_preserves_existing_sheet_on_mass_unavailable() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_craft_stash_cached_preserve_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let league = "CachedPreserveLeague";
        let lg_dir = league_state_dir(&dir, league);
        std::fs::create_dir_all(&lg_dir).unwrap();

        CraftStashConfig {
            account: "TestExile#1234".into(),
            ..Default::default()
        }
        .save_atomic(&craft_stash_config_path(&dir, league))
        .unwrap();

        let pr = SolverPrices::empty(25.0, 250.0);
        let e1 = sample_entry("cs-1", "Wisdom1", 0, 0);
        let e2 = sample_entry("cs-2", "Wisdom1", 2, 0);
        let e3 = sample_entry("cs-3", "Wisdom1", 4, 0);

        let mut item_cache = HashMap::new();
        item_cache.insert(e1.id.clone(), e1.clone());
        item_cache.insert(e2.id.clone(), e2.clone());
        item_cache.insert(e3.id.clone(), e3.clone());
        std::fs::write(
            lg_dir.join("craft_stash_item_cache.json"),
            serde_json::to_vec(&item_cache).unwrap(),
        )
        .unwrap();

        // Seed an existing working craft_stash_sheet.json with 3 priced verdicts (1 CRAFT, 2 SELL).
        let prev_items = vec![
            classify_v3_advisor_item(
                &e1,
                &make_v3_report(
                    1.2,
                    "forgemark_2x",
                    "HIDE",
                    "2x Incurable Hide",
                    4.2,
                    0.7,
                    V3PriceSource::LiveCompsAndMl,
                ),
                Some(&pr),
            ),
            classify_v3_advisor_item(
                &e2,
                &make_v3_report(
                    2.5,
                    "stop",
                    "STOP",
                    "Sell As-Is",
                    2.5,
                    0.0,
                    V3PriceSource::LiveCompsAndMl,
                ),
                Some(&pr),
            ),
            classify_v3_advisor_item(
                &e3,
                &make_v3_report(
                    1.8,
                    "stop",
                    "STOP",
                    "Sell As-Is",
                    1.8,
                    0.0,
                    V3PriceSource::MlPrior,
                ),
                Some(&pr),
            ),
        ];
        let prev_sheet = CraftStashSheet {
            schema_version: CRAFT_STASH_SCHEMA_VERSION,
            at_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            league: league.into(),
            account: "TestExile#1234".into(),
            chaos_per_div: 25.0,
            grid_rect: None,
            tabs: rebuild_craft_stash_tabs(&prev_items, &HashMap::new()),
            items: prev_items,
            done_ids: HashSet::new(),
        };
        let sheet_path = craft_stash_sheet_path(&dir, league);
        prev_sheet.save_atomic(&sheet_path).unwrap();

        // Run `--cached` with empty poe2price cache -> offline evaluation gets Unavailable for all 3,
        // so mass-degradation guard MUST preserve all 3 prior priced verdicts on disk & in return value.
        let t0 = std::time::Instant::now();
        let opts = CraftStashScanOptions {
            league: league.into(),
            state_dir: dir.clone(),
            data_dir: dir.join("empty_data"),
            account_override: None,
            currency_override: None,
            prices_override: None,
            from_cache_only: true,
            force_rescan: false,
            min_craft_net_div: 0.0,
        };
        let sheet = run_craft_stash_scan(&opts, None).expect("cached craft-stash scan");
        assert!(
            t0.elapsed().as_secs_f64() < 5.0,
            "offline --cached scan must never spawn live poe2price storms (took {:?})",
            t0.elapsed()
        );
        assert_eq!(sheet.items.len(), 3);
        assert_eq!(sheet.tabs["Wisdom1"].craft, 1);
        assert_eq!(sheet.tabs["Wisdom1"].sell, 2);
        let c1 = sheet.items.iter().find(|i| i.id == "cs-1").unwrap();
        assert_eq!(c1.verdict, CraftVerdict::Craft);
        assert_eq!(c1.short_tag, "HIDE");

        let disk_sheet = CraftStashSheet::load(&sheet_path).expect("reload saved sheet");
        assert_eq!(disk_sheet.tabs["Wisdom1"].craft, 1);
        assert_eq!(disk_sheet.tabs["Wisdom1"].sell, 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn k27_map_advisor_move_to_kind_classifies_lords_bloodvial_mdp_light_and_catalyse() {
        let cases: &[(&str, &str, &str, &str, OrbBucket, &str)] = &[
            (
                "desecrate_sovereign_full_s",
                "DESECRATE",
                "Sovereign (Ulaman) + D.Necro",
                "LORD_DESEC",
                OrbBucket::Desecrate,
                "LORD",
            ),
            (
                "desecrate_blackblooded_open_p",
                "DESECRATE",
                "Blackblooded (Kurgal) Prefix",
                "LORD_DESEC",
                OrbBucket::Desecrate,
                "LORD",
            ),
            (
                "desecrate_liege_full_p",
                "DESECRATE",
                "Liege (Amanamu) + S.Necro",
                "LORD_DESEC",
                OrbBucket::Desecrate,
                "LORD",
            ),
            (
                "forgemark_plus_bloodvial",
                "HIDE",
                "Incurable Hide + Bloodvial of Eldra",
                "ELDRA",
                OrbBucket::ExaltOmen,
                "ELDRA",
            ),
            (
                "mdp_restart_3to1",
                "MDP",
                "3-to-1 Reforge",
                "REFORGE_3TO1",
                OrbBucket::TransmuteAug,
                "3:1",
            ),
            (
                "mdp_fracturing_orb",
                "MDP",
                "Fracturing Orb",
                "FRACTURE",
                OrbBucket::ExaltOmen,
                "FRAC",
            ),
            (
                "mdp_orb_of_alchemy",
                "MDP",
                "Orb of Alchemy",
                "ALCHEMY",
                OrbBucket::TransmuteAug,
                "ALCH",
            ),
            (
                "omen_of_light_annul",
                "LIGHT",
                "Light + Annul",
                "OMEN_LIGHT",
                OrbBucket::ExaltOmen,
                "LIGHT",
            ),
            (
                "finish_catalyse",
                "FINISH",
                "Adaptive Catalyst Q20%",
                "CATALYSE",
                OrbBucket::ExaltOmen,
                "CATAL",
            ),
        ];

        for &(move_id, badge, short_name, exp_kind, exp_bucket, exp_tag) in cases {
            let mv = AdvisorMove {
                move_id: move_id.into(),
                badge: badge.into(),
                short_name: short_name.into(),
                ..Default::default()
            };
            let kind = map_advisor_move_to_kind(&mv);
            assert_eq!(kind, exp_kind, "move_id={move_id} mapped to wrong kind");
            assert_ne!(kind, "CRAFT", "move_id={move_id} must not fall through to CRAFT");
            let bucket = OrbBucket::classify(CraftVerdict::Craft, kind, short_name);
            assert_eq!(bucket, exp_bucket, "move_id={move_id} mapped to wrong OrbBucket");
            assert_ne!(
                bucket,
                OrbBucket::Other,
                "move_id={move_id} must not fall through to OrbBucket::Other"
            );
            let tag = short_tag_for_move(CraftVerdict::Craft, kind, short_name);
            assert_eq!(tag, exp_tag, "move_id={move_id} mapped to wrong short tag");
        }
    }

    #[test]
    fn k27_verdict_cache_invalidates_when_local_model_or_overrides_mtime_advances() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_craft_stash_model_mtime_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let model_path = local_factor_model_path(&dir);
        let overrides_path = model_overrides_path(&dir);
        std::fs::write(&model_path, "{}").unwrap();
        std::fs::write(&overrides_path, "{}").unwrap();

        let base_time = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_766_700_000);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&model_path)
            .unwrap()
            .set_modified(base_time)
            .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&overrides_path)
            .unwrap()
            .set_modified(base_time)
            .unwrap();

        let (fp_initial, _) = current_model_mtime_state(&dir);

        let mut e0 = sample_entry("item-mtime", "Wisdom1", 0, 0);
        e0.item_text = "Item Class: Boots\nRarity: Rare\nStorm Stride\nSekhema Sandals\n--------\nItem Level: 82\n--------\n+30 to maximum Energy Shield".into();

        let mut cached_item = classify_v3_advisor_item(
            &e0,
            &make_v3_report(
                2.5,
                "stop",
                "STOP",
                "Sell As-Is",
                2.5,
                0.0,
                V3PriceSource::LocalModel,
            ),
            Some(&SolverPrices::empty(25.0, 250.0)),
        );
        cached_item.summary_line = "CACHED_MODEL_SENTINEL".into();
        let mut cached_map = HashMap::new();
        cached_map.insert(cached_item.id.clone(), cached_item);

        let t0 = DateTime::parse_from_rfc3339("2026-12-26T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let meta_path = craft_stash_verdict_meta_path(&dir);
        let mut initial_meta = HashMap::new();
        initial_meta.insert(
            "item-mtime".to_string(),
            CraftStashVerdictMeta {
                priced_at_epoch_s: t0.timestamp(),
                price_source: "LocalModel".to_string(),
                model_fingerprint: fp_initial,
            },
        );
        save_verdict_meta(&meta_path, &initial_meta);

        let pdb = Poe2Db::empty();
        let prices = SolverPrices::empty(25.0, 250.0);

        // 1. Unchanged model & overrides within 6h TTL -> reused
        let sheet_same = evaluate_trade_stash_entries_v3_at(
            vec![e0.clone()],
            "Conquerors of Wraeclast",
            &dir,
            "TestExile#1234",
            &HashMap::new(),
            &pdb,
            &prices,
            Some(&cached_map),
            0.0,
            false,
            None,
            t0 + chrono::Duration::minutes(10),
        );
        assert_eq!(sheet_same.items[0].summary_line, "CACHED_MODEL_SENTINEL");

        // 2. Advance `local_factor_model.json` mtime -> MUST invalidate immediately even at T0+15m
        std::fs::OpenOptions::new()
            .write(true)
            .open(&model_path)
            .unwrap()
            .set_modified(base_time + std::time::Duration::from_secs(60))
            .unwrap();
        let sheet_after_model = evaluate_trade_stash_entries_v3_at(
            vec![e0.clone()],
            "Conquerors of Wraeclast",
            &dir,
            "TestExile#1234",
            &HashMap::new(),
            &pdb,
            &prices,
            Some(&cached_map),
            0.0,
            false,
            None,
            t0 + chrono::Duration::minutes(15),
        );
        assert_ne!(
            sheet_after_model.items[0].summary_line, "CACHED_MODEL_SENTINEL",
            "advancing local_factor_model.json mtime MUST invalidate cached 6h verdict"
        );

        // 3. Re-seed sidecar with post-model fingerprint, then advance `model_overrides.json` mtime
        let (fp_post_model, _) = current_model_mtime_state(&dir);
        let mut meta_post_model = HashMap::new();
        meta_post_model.insert(
            "item-mtime".to_string(),
            CraftStashVerdictMeta {
                priced_at_epoch_s: t0.timestamp(),
                price_source: "LocalModel".to_string(),
                model_fingerprint: fp_post_model,
            },
        );
        save_verdict_meta(&meta_path, &meta_post_model);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&overrides_path)
            .unwrap()
            .set_modified(base_time + std::time::Duration::from_secs(120))
            .unwrap();
        let sheet_after_overrides = evaluate_trade_stash_entries_v3_at(
            vec![e0],
            "Conquerors of Wraeclast",
            &dir,
            "TestExile#1234",
            &HashMap::new(),
            &pdb,
            &prices,
            Some(&cached_map),
            0.0,
            false,
            None,
            t0 + chrono::Duration::minutes(20),
        );
        assert_ne!(
            sheet_after_overrides.items[0].summary_line, "CACHED_MODEL_SENTINEL",
            "advancing model_overrides.json mtime MUST invalidate cached 6h verdict"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
