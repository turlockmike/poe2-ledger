//! Headless wrapper for `poe2price -m` (PoE Overlay II Price & Per-Mod Multiplier tool)
//! with 6-hour TTL disk cache (`poe2price_cache.json`).
//!
//! Zero personal paths, zero UI/OS coupling, `#![forbid(unsafe_code)]` (Invariant #9):
//! - Binary resolution: `POE2PRICE_BIN` env var -> `PATH` (`poe2price` / `poe2price.exe`) ->
//!   sibling `poe2price[.exe]` next to `std::env::current_exe()`.
//! - Missing binary, timeout (>5s), or parse failure gracefully returns `Ok(None)` so it
//!   never blocks or breaks `pcb brief`.

#![forbid(unsafe_code)]

use crate::history::hash_item_text;
use crate::paths::{league_slug, poe2price_cache_path};
use crate::sheet::atomic_write_bytes;
use anyhow::{Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Current schema version for `poe2price_cache.json` and [`Poe2PriceEstimate`].
pub const POE2PRICE_SCHEMA_VERSION: u32 = 1;

/// Default disk-cache TTL in seconds (6 hours).
pub const POE2PRICE_CACHE_TTL_SECS: u64 = 21_600;

/// Default subprocess timeout in seconds (5 seconds).
pub const DEFAULT_POE2PRICE_TIMEOUT_SECS: u64 = 5;

/// Maximum concurrent `poe2price -m` worker threads used by [`fetch_poe2price_batch`].
pub const MAX_POE2PRICE_BATCH_WORKERS: usize = 3;

/// Maximum uncached items piped together (separated by `\n\n`) into ONE single
/// `poe2price -m -l <league>` invocation, reusing ONE process + ONE HTTP/2 keep-alive TLS
/// connection (~85ms per extra item, zero extra `CreateProcess` or TLS handshakes).
pub const MAX_POE2PRICE_PIPE_CHUNK: usize = 6;

/// Polite inter-request delay (ms) per batch worker between uncached `poe2price -m` invocations
/// to avoid tripping HTTP 429 rate limits on PoE Overlay II's pricing server.
pub const POE2PRICE_BATCH_INTER_REQUEST_DELAY_MS: u64 = 50;

/// Optional environment variable pointing directly to the `poe2price` executable.
pub const ENV_POE2PRICE_BIN: &str = "POE2PRICE_BIN";

/// Maximum cached entries retained in `poe2price_cache.json`.
const MAX_CACHE_ENTRIES: usize = 5_000;

/// One per-modifier price multiplier emitted by `poe2price -m`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Poe2PriceModFactor {
    #[serde(default)]
    pub factor: f64,
    #[serde(default)]
    pub text: String,
}

/// Parsed PoE Overlay II price estimate + per-mod multipliers from `poe2price -m`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Poe2PriceEstimate {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub item_hash: String,
    #[serde(default)]
    pub item_name: String,
    #[serde(default)]
    pub price_ex: f64,
    #[serde(default)]
    pub low_ex: f64,
    #[serde(default)]
    pub high_ex: f64,
    #[serde(default)]
    pub price_div: f64,
    #[serde(default)]
    pub low_div: f64,
    #[serde(default)]
    pub high_div: f64,
    #[serde(default)]
    pub confidence: u32,
    #[serde(default)]
    pub mod_factors: Vec<Poe2PriceModFactor>,
    #[serde(default)]
    pub fetched_at_utc: String,
    #[serde(default)]
    pub fetched_at_epoch_s: u64,
    #[serde(default)]
    pub from_cache: bool,
}

impl Poe2PriceEstimate {
    /// Recompute `price_div` / `low_div` / `high_div` from raw exalted values using live `ex_per_div`.
    pub fn recompute_div(&mut self, ex_per_div: f64) {
        let epd = effective_epd(ex_per_div);
        self.price_div = round_4dp(self.price_ex / epd);
        self.low_div = round_4dp(self.low_ex / epd);
        self.high_div = round_4dp(self.high_ex / epd);
    }

    /// Return `(mod_text, factor)` pairs ready to pass into [`crate::LiveCompQueryInput::mod_factors`].
    pub fn as_factor_pairs(&self) -> Vec<(String, f64)> {
        self.mod_factors
            .iter()
            .filter(|m| m.factor.is_finite() && m.factor > 0.0 && !m.text.trim().is_empty())
            .map(|m| (m.text.clone(), m.factor))
            .collect()
    }

    /// Render the compact 2-line `OVERLAY II MODEL (poe2price -m):` block for `CraftBrief`.
    pub fn format_compact_block(&self) -> String {
        let mut out = String::with_capacity(256);
        let conf_note = if self.confidence < 30 {
            " (low conf: trust live Trade2 comps over est)"
        } else {
            ""
        };
        let _ = writeln!(out, "OVERLAY II MODEL (poe2price -m):");
        let _ = writeln!(
            out,
            "  Est: {} ex ({}) | Range: [{} .. {}] | Conf: {}/100{}",
            fmt_ex(self.price_ex),
            fmt_div(self.price_div),
            fmt_div(self.low_div),
            fmt_div(self.high_div),
            self.confidence,
            conf_note
        );

        let mod_line = format_mod_multipliers_line(&self.mod_factors);
        if !mod_line.is_empty() {
            let _ = writeln!(out, "  {mod_line}");
        }
        out
    }
}

/// On-disk `poe2price_cache.json` envelope (ephemeral 6-hour TTL cache).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Poe2PriceCacheFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub entries: HashMap<String, Poe2PriceEstimate>,
}

fn default_schema_version() -> u32 {
    POE2PRICE_SCHEMA_VERSION
}

fn effective_epd(ex_per_div: f64) -> f64 {
    if ex_per_div.is_finite() && ex_per_div > 0.0 {
        ex_per_div
    } else {
        250.0
    }
}

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn fmt_ex(v: f64) -> String {
    if !v.is_finite() || v <= 0.0 {
        "0".to_string()
    } else if v >= 10.0 {
        format!("{:.0}", v.round())
    } else {
        format!("{v:.1}")
    }
}

fn fmt_div(v: f64) -> String {
    if !v.is_finite() || v <= 0.0 {
        "0d".to_string()
    } else if v >= 1.0 {
        format!("{v:.1}d")
    } else {
        format!("{v:.2}d")
    }
}

fn fmt_factor(f: f64) -> String {
    if f >= 2.0 {
        format!("x{f:.1}")
    } else {
        format!("x{f:.2}")
    }
}

/// Shorten a raw `poe2price -m` modifier / pseudo-stat name for compact prompt display.
pub fn compact_poe2price_mod_label(raw: &str) -> String {
    let trimmed = raw.trim();
    let low = trimmed.to_ascii_lowercase();

    // Known pseudo stats & high-frequency affixes
    if low == "pseudo_total_elemental_resistance" || low.contains("all elemental resistances") && !low.contains("minions") {
        return "EleRes".to_string();
    }
    if low == "pseudo_total_chaos_resistance" || low.contains("to chaos resistance") && !low.contains("minions") {
        return "ChaosRes".to_string();
    }
    if low == "pseudo_total_fire_resistance" || low.contains("to fire resistance") && !low.contains("minions") {
        return "FireRes".to_string();
    }
    if low == "pseudo_total_cold_resistance" || low.contains("to cold resistance") && !low.contains("minions") {
        return "ColdRes".to_string();
    }
    if low == "pseudo_total_lightning_resistance" || low.contains("to lightning resistance") && !low.contains("minions") {
        return "LightRes".to_string();
    }
    if low == "pseudo_total_life" || (low.contains("to maximum life") && !low.contains("minions")) {
        return "Life".to_string();
    }
    if low == "pseudo_total_attributes" || low.contains("to all attributes") {
        return "AllAttr".to_string();
    }
    if low == "pseudo_increased_movement_speed" || (low.contains("increased movement speed") && !low.contains("minions")) {
        return "MoveSpd".to_string();
    }
    if low.contains("level of all minion skills") {
        return prefix_plus_level(trimmed, "Minion");
    }
    if low.contains("level of all spell skills") {
        return prefix_plus_level(trimmed, "Spell");
    }
    if low.contains("level of all melee skills") {
        return prefix_plus_level(trimmed, "Melee");
    }
    if low.contains("level of all projectile skills") {
        return prefix_plus_level(trimmed, "Proj");
    }
    if low.contains("level of all attack skills") {
        return prefix_plus_level(trimmed, "Attack");
    }
    if low.contains("minions have") && low.contains("attack and cast speed") {
        return "Minion AS".to_string();
    }
    if low.contains("minions have") && low.contains("critical hit chance") {
        return "Minion Crit".to_string();
    }
    if low.contains("minions have") && low.contains("critical damage bonus") {
        return "Minion CritDmg".to_string();
    }
    if low.contains("minions have") && low.contains("maximum life") {
        return "Minion Life".to_string();
    }
    if low.contains("minions have") && low.contains("all elemental resistances") {
        return "Minion Res".to_string();
    }
    if low.contains("reduced attribute requirements") {
        return "AttrReq".to_string();
    }
    if low.contains("accuracy rating") {
        return "Accuracy".to_string();
    }
    if low.contains("rarity of items found") {
        return "Rarity".to_string();
    }
    if low.contains("to spirit") && !low.contains("increased") {
        return "Spirit".to_string();
    }
    if low.contains("increased cast speed") && !low.contains("minions") {
        return "CastSpd".to_string();
    }
    if low.contains("increased energy shield") && !low.contains("armour") && !low.contains("evasion") {
        return "%ES".to_string();
    }
    if low.contains("to maximum energy shield") {
        return "Flat ES".to_string();
    }
    if low.contains("armour, evasion and energy shield") {
        return "Rune %Def".to_string();
    }
    if low.contains("critical hit chance for spells") {
        return "SpellCrit".to_string();
    }
    if low.contains("to intelligence") {
        return "Int".to_string();
    }
    if low.contains("to dexterity") {
        return "Dex".to_string();
    }
    if low.contains("to strength") {
        return "Str".to_string();
    }

    if trimmed.chars().count() <= 28 {
        trimmed.to_string()
    } else {
        let head: String = trimmed.chars().take(25).collect();
        format!("{head}...")
    }
}

fn prefix_plus_level(raw: &str, label: &str) -> String {
    let digits: String = raw
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if let Ok(n) = digits.parse::<u32>()
        && n > 0
    {
        format!("+{n} {label}")
    } else {
        format!("+{label}")
    }
}

fn format_mod_multipliers_line(factors: &[Poe2PriceModFactor]) -> String {
    let mut pos: Vec<&Poe2PriceModFactor> = factors
        .iter()
        .filter(|m| m.factor.is_finite() && m.factor >= 1.15 && !m.text.trim().is_empty())
        .collect();
    pos.sort_by(|a, b| b.factor.total_cmp(&a.factor));

    let mut pos_labels: Vec<String> = Vec::new();
    let mut seen_pos: HashSet<String> = HashSet::new();
    for m in pos {
        let lbl = compact_poe2price_mod_label(&m.text);
        if seen_pos.insert(lbl.to_ascii_lowercase()) {
            pos_labels.push(format!("{lbl} ({})", fmt_factor(m.factor)));
            if pos_labels.len() >= 6 {
                break;
            }
        }
    }

    let mut dead: Vec<&Poe2PriceModFactor> = factors
        .iter()
        .filter(|m| m.factor.is_finite() && m.factor > 0.0 && m.factor < 0.95 && !m.text.trim().is_empty())
        .collect();
    dead.sort_by(|a, b| a.factor.total_cmp(&b.factor));

    let mut dead_labels: Vec<String> = Vec::new();
    let mut seen_dead: HashSet<String> = HashSet::new();
    for m in dead {
        let lbl = compact_poe2price_mod_label(&m.text);
        if seen_dead.insert(lbl.to_ascii_lowercase()) {
            dead_labels.push(format!("{lbl} ({})", fmt_factor(m.factor)));
            if dead_labels.len() >= 3 {
                break;
            }
        }
    }

    match (pos_labels.is_empty(), dead_labels.is_empty()) {
        (true, true) => String::new(),
        (false, true) => format!("Mod Multipliers: {}", pos_labels.join(", ")),
        (true, false) => format!("Dead: {}", dead_labels.join(", ")),
        (false, false) => format!(
            "Mod Multipliers: {} | Dead: {}",
            pos_labels.join(", "),
            dead_labels.join(", ")
        ),
    }
}

/// Deterministic cache key combining normalized item hash and league slug.
pub fn poe2price_cache_key(item_hash: &str, league: &str) -> String {
    format!("{}:{}", item_hash.trim(), league_slug(league))
}

/// Pure, testable binary resolver for `poe2price`:
/// 1. `override_path` (if `Some`, ONLY that exact path is checked — zero fallback).
/// 2. `POE2PRICE_BIN` environment variable (if set & points to an existing file).
/// 3. `poe2price` / `poe2price.exe` on `PATH`.
/// 4. Sibling `poe2price[.exe]` next to `current_exe_dir`.
pub fn resolve_poe2price_binary_with<F>(
    override_path: Option<&Path>,
    get_env: F,
    current_exe_dir: Option<&Path>,
) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<OsString>,
{
    if let Some(p) = override_path {
        return p.is_file().then(|| p.to_path_buf());
    }

    // 1) POE2PRICE_BIN env var (explicit "none"/"off"/"disabled" disables subprocess lookup)
    if let Some(raw) = get_env(ENV_POE2PRICE_BIN) {
        let s = raw.to_string_lossy();
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("none")
            || trimmed.eq_ignore_ascii_case("off")
            || trimmed.eq_ignore_ascii_case("disabled")
        {
            return None;
        }
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    let bin_names: &[&str] = if cfg!(windows) {
        &["poe2price.exe", "poe2price.EXE", "poe2price"]
    } else {
        &["poe2price"]
    };

    // 2) PATH lookup
    if let Some(path_var) = get_env("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in bin_names {
                let cand = dir.join(name);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }

    // 3) Sibling next to current_exe()
    if let Some(exe_dir) = current_exe_dir {
        for name in bin_names {
            let cand = exe_dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }

    None
}

/// Resolve the `poe2price` binary path cleanly (zero personal paths; returns `None` if absent).
pub fn resolve_poe2price_binary(override_path: Option<&Path>) -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    resolve_poe2price_binary_with(override_path, |k| std::env::var_os(k), exe_dir.as_deref())
}

/// Parse `poe2price -m` TSV stdout into a [`Poe2PriceEstimate`].
///
/// Expected format:
/// - Line 1: `<price_ex>\t<low_ex>\t<high_ex>\t<confidence>\t<name>`
/// - Subsequent indented lines: `\tx<factor>\t<mod_text>`
pub fn parse_poe2price_tsv(
    stdout: &str,
    league: &str,
    item_hash: &str,
    ex_per_div: f64,
) -> Option<Poe2PriceEstimate> {
    let mut lines = stdout.lines();
    let mut header_line: Option<&str> = None;

    for line in &mut lines {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.trim().is_empty() {
            continue;
        }
        if !trimmed.starts_with('\t') && !trimmed.starts_with(' ') {
            header_line = Some(trimmed);
            break;
        }
    }

    let header = header_line?;
    let cols: Vec<&str> = header.split('\t').collect();
    if cols.len() < 4 {
        return None;
    }

    let price_ex = cols[0].trim().parse::<f64>().ok()?;
    let low_ex = cols[1].trim().parse::<f64>().ok()?;
    let high_ex = cols[2].trim().parse::<f64>().ok()?;
    if !price_ex.is_finite() || !low_ex.is_finite() || !high_ex.is_finite() || price_ex < 0.0 {
        return None;
    }
    let confidence = cols[3]
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)?
        .round() as u32;
    let item_name = if cols.len() >= 5 {
        cols[4..].join("\t").trim().to_string()
    } else {
        String::new()
    };

    let mut mod_factors: Vec<Poe2PriceModFactor> = Vec::new();
    for raw_line in lines {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        // Stop if another top-level (non-indented) item row starts
        if !line.starts_with('\t') && !line.starts_with(' ') {
            break;
        }
        let body = line.trim_start_matches(['\t', ' ']);
        let Some((factor_tok, mod_text)) = body.split_once('\t') else {
            continue;
        };
        let factor_num = factor_tok
            .trim()
            .trim_start_matches(['x', 'X', '×'])
            .parse::<f64>()
            .ok();
        let text = mod_text.trim();
        if let Some(factor) = factor_num
            && factor.is_finite()
            && factor > 0.0
            && !text.is_empty()
        {
            mod_factors.push(Poe2PriceModFactor {
                factor,
                text: text.to_string(),
            });
        }
    }

    let epd = effective_epd(ex_per_div);
    let now_s = now_epoch_secs();
    let now_utc = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();

    Some(Poe2PriceEstimate {
        schema_version: POE2PRICE_SCHEMA_VERSION,
        league: league.trim().to_string(),
        item_hash: item_hash.trim().to_string(),
        item_name,
        price_ex,
        low_ex,
        high_ex,
        price_div: round_4dp(price_ex / epd),
        low_div: round_4dp(low_ex / epd),
        high_div: round_4dp(high_ex / epd),
        confidence,
        mod_factors,
        fetched_at_utc: now_utc,
        fetched_at_epoch_s: now_s,
        from_cache: false,
    })
}

/// Parse multi-item `poe2price -m` TSV stdout (produced when multiple items separated by `\n\n`
/// are piped into ONE single `poe2price -m -l <league>` process) into one `Option<Poe2PriceEstimate>`
/// per input `item_hash` in exact input order.
///
/// Each non-indented top-level TSV line starts a new item block; subsequent `\t`-indented
/// `\tx<factor>\t<mod>` lines belong to that item.
pub fn parse_poe2price_multi_tsv(
    stdout: &str,
    league: &str,
    item_hashes: &[&str],
    ex_per_div: f64,
) -> Vec<Option<Poe2PriceEstimate>> {
    if item_hashes.is_empty() {
        return Vec::new();
    }
    let mut blocks: Vec<String> = Vec::with_capacity(item_hashes.len());
    for raw_line in stdout.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        if !line.starts_with('\t') && !line.starts_with(' ') {
            // Only treat genuine TSV header rows (>= 4 tab columns) as item starts
            if line.split('\t').count() >= 4 {
                blocks.push(line.to_string());
            }
        } else if let Some(cur) = blocks.last_mut() {
            cur.push('\n');
            cur.push_str(line);
        }
    }

    let mut out = Vec::with_capacity(item_hashes.len());
    for (idx, hash) in item_hashes.iter().enumerate() {
        let parsed = blocks
            .get(idx)
            .and_then(|blk| parse_poe2price_tsv(blk, league, hash, ex_per_div));
        out.push(parsed);
    }
    out
}

/// Prepare a single normalized item for `\n\n`-delimited multi-item piping (strips any stray
/// internal blank lines so `\n\n` stays an unambiguous item boundary).
fn sanitize_for_multi_pipe(item_text: &str) -> String {
    item_text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

type Poe2PriceMemCache = HashMap<PathBuf, (Option<SystemTime>, Poe2PriceCacheFile)>;

static POE2PRICE_MEM_CACHE: OnceLock<Mutex<Poe2PriceMemCache>> = OnceLock::new();

fn poe2price_mem_cache() -> &'static Mutex<Poe2PriceMemCache> {
    POE2PRICE_MEM_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load_poe2price_cache_mtime_cached(cache_path: &Path) -> Option<Poe2PriceCacheFile> {
    let mtime = fs::metadata(cache_path).ok().and_then(|m| m.modified().ok());
    if let Ok(guard) = poe2price_mem_cache().lock()
        && let Some((cached_mtime, cached_file)) = guard.get(cache_path)
        && *cached_mtime == mtime
        && mtime.is_some()
    {
        return Some(cached_file.clone());
    }
    let raw = fs::read_to_string(cache_path).ok()?;
    let parsed: Poe2PriceCacheFile = serde_json::from_str(&raw).ok()?;
    if let Ok(mut guard) = poe2price_mem_cache().lock() {
        guard.insert(cache_path.to_path_buf(), (mtime, parsed.clone()));
    }
    Some(parsed)
}

/// Look up a cached [`Poe2PriceEstimate`] from `poe2price_cache.json` within `ttl_secs`.
///
/// Uses an mtime-validated in-memory cache so repeated warm lookups complete in `<0.1ms` without
/// re-parsing a multi-megabyte JSON cache file from disk.
pub fn lookup_cached_poe2price(
    cache_path: &Path,
    item_hash: &str,
    league: &str,
    now_epoch_s: u64,
    ttl_secs: u64,
    ex_per_div: f64,
) -> Option<Poe2PriceEstimate> {
    let mtime = fs::metadata(cache_path).ok().and_then(|m| m.modified().ok());
    let key = poe2price_cache_key(item_hash, league);
    if let Ok(guard) = poe2price_mem_cache().lock()
        && let Some((cached_mtime, cached_file)) = guard.get(cache_path)
        && *cached_mtime == mtime
        && mtime.is_some()
    {
        let entry = cached_file.entries.get(&key)?;
        return if now_epoch_s.saturating_sub(entry.fetched_at_epoch_s) <= ttl_secs {
            let mut hit = entry.clone();
            hit.from_cache = true;
            hit.recompute_div(ex_per_div);
            Some(hit)
        } else {
            None
        };
    }

    let cache = load_poe2price_cache_mtime_cached(cache_path)?;
    let entry = cache.entries.get(&key)?;
    if now_epoch_s.saturating_sub(entry.fetched_at_epoch_s) <= ttl_secs {
        let mut hit = entry.clone();
        hit.from_cache = true;
        hit.recompute_div(ex_per_div);
        Some(hit)
    } else {
        None
    }
}

/// Atomically save/update one [`Poe2PriceEstimate`] in `poe2price_cache.json`.
pub fn save_cached_poe2price_atomic(
    cache_path: &Path,
    estimate: &Poe2PriceEstimate,
) -> Result<()> {
    save_cached_poe2price_batch_atomic(cache_path, std::slice::from_ref(estimate))
}

/// Atomically save/update a batch of [`Poe2PriceEstimate`] entries in `poe2price_cache.json`
/// in a single read-modify-write so concurrent batch workers never race on disk.
pub fn save_cached_poe2price_batch_atomic(
    cache_path: &Path,
    estimates: &[Poe2PriceEstimate],
) -> Result<()> {
    if estimates.is_empty() {
        return Ok(());
    }
    let mut cache: Poe2PriceCacheFile = load_poe2price_cache_mtime_cached(cache_path)
        .unwrap_or_else(|| Poe2PriceCacheFile {
            schema_version: POE2PRICE_SCHEMA_VERSION,
            entries: HashMap::new(),
        });
    cache.schema_version = POE2PRICE_SCHEMA_VERSION;
    for estimate in estimates {
        let key = poe2price_cache_key(&estimate.item_hash, &estimate.league);
        cache.entries.insert(key, estimate.clone());
    }

    if cache.entries.len() > MAX_CACHE_ENTRIES {
        let mut by_age: Vec<(String, u64)> = cache
            .entries
            .iter()
            .map(|(k, v)| (k.clone(), v.fetched_at_epoch_s))
            .collect();
        by_age.sort_by_key(|&(_, ts)| ts);
        let drop_n = cache.entries.len().saturating_sub(MAX_CACHE_ENTRIES);
        for (k, _) in by_age.into_iter().take(drop_n) {
            cache.entries.remove(&k);
        }
    }

    let bytes = serde_json::to_vec(&cache).context("serialize poe2price_cache.json")?;
    atomic_write_bytes(cache_path, &bytes)?;
    let new_mtime = fs::metadata(cache_path).ok().and_then(|m| m.modified().ok());
    if let Ok(mut guard) = poe2price_mem_cache().lock() {
        guard.insert(cache_path.to_path_buf(), (new_mtime, cache));
    }
    Ok(())
}

/// In-process circuit-breaker timestamp (epoch seconds) when `poe2price` reports `403 Blocked` or `429`.
static POE2PRICE_BLOCKED_UNTIL_EPOCH_S: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Returns `true` when the `poe2price` server circuit-breaker is currently open
/// (after an HTTP `403 forbidden: Blocked` or `429 Too Many Requests`).
pub fn is_poe2price_circuit_open() -> bool {
    let until = POE2PRICE_BLOCKED_UNTIL_EPOCH_S.load(std::sync::atomic::Ordering::Relaxed);
    until > 0 && now_epoch_secs() < until
}

fn trip_poe2price_circuit(cooldown_secs: u64) {
    let until = now_epoch_secs().saturating_add(cooldown_secs);
    POE2PRICE_BLOCKED_UNTIL_EPOCH_S.fetch_max(until, std::sync::atomic::Ordering::Relaxed);
}

/// Reset the in-process `poe2price` circuit-breaker (for unit tests).
#[cfg(test)]
pub fn reset_poe2price_circuit_for_tests() {
    POE2PRICE_BLOCKED_UNTIL_EPOCH_S.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// Outcome of one `poe2price -m` subprocess invocation.
enum Poe2PriceInvokeResult {
    Ok(String),
    Blocked,
    RateLimited,
    Failed,
}

fn is_poe2price_blocked_message(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    low.contains("forbidden")
        || low.contains("http 403")
        || low.contains("status 403")
        || low.contains("status: 403")
        || low.contains("error code: 1010")
        || low.contains(": blocked")
}

fn is_poe2price_rate_limit_message(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    low.contains("too many requests")
        || low.contains("http 429")
        || low.contains("status 429")
        || low.contains("status: 429")
        || low.contains("429 too many")
        || low.contains("rate limit")
}

/// Spawn `poe2price -m [-l <league>]`, pipe `item_text` to stdin, and read stdout/stderr with a
/// clean timeout (`DEFAULT_POE2PRICE_TIMEOUT_SECS`). Detects HTTP 429 rate limits from `stderr`
/// so batch callers can abort immediately instead of hammering the server.
fn invoke_poe2price_process(
    bin: &Path,
    item_text: &str,
    league: &str,
    timeout_secs: u64,
) -> Poe2PriceInvokeResult {
    let mut cmd = Command::new(bin);
    cmd.arg("-m");
    let lg = league.trim();
    if !lg.is_empty() {
        cmd.args(["-l", lg]);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let Ok(mut child) = cmd.spawn() else {
        return Poe2PriceInvokeResult::Failed;
    };
    let (Some(mut stdin), Some(mut stdout), Some(mut stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.kill();
        let _ = child.wait();
        return Poe2PriceInvokeResult::Failed;
    };

    // Write item text and close stdin immediately so poe2price sees EOF
    let input_bytes = item_text.as_bytes().to_vec();
    let _ = std::thread::Builder::new()
        .name("poe2price-stdin".into())
        .spawn(move || {
            let _ = stdin.write_all(&input_bytes);
            let _ = stdin.flush();
        });

    let (tx_out, rx_out) = mpsc::channel::<std::io::Result<String>>();
    let _ = std::thread::Builder::new()
        .name("poe2price-stdout".into())
        .spawn(move || {
            let mut buf = String::new();
            let res = stdout.read_to_string(&mut buf).map(|_| buf);
            let _ = tx_out.send(res);
        });

    let (tx_err, rx_err) = mpsc::channel::<std::io::Result<String>>();
    let _ = std::thread::Builder::new()
        .name("poe2price-stderr".into())
        .spawn(move || {
            let mut buf = String::new();
            let res = stderr.read_to_string(&mut buf).map(|_| buf);
            let _ = tx_err.send(res);
        });

    let timeout = Duration::from_secs(timeout_secs.clamp(1, 30));
    match rx_out.recv_timeout(timeout) {
        Ok(Ok(out)) => {
            let Ok(status) = child.wait() else {
                return Poe2PriceInvokeResult::Failed;
            };
            let err_text = rx_err
                .recv_timeout(Duration::from_millis(250))
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            if is_poe2price_blocked_message(&err_text) {
                trip_poe2price_circuit(600);
                return Poe2PriceInvokeResult::Blocked;
            }
            if is_poe2price_rate_limit_message(&err_text) {
                trip_poe2price_circuit(60);
                return Poe2PriceInvokeResult::RateLimited;
            }
            if status.success() && !out.trim().is_empty() {
                Poe2PriceInvokeResult::Ok(out)
            } else if is_poe2price_blocked_message(&out) {
                trip_poe2price_circuit(600);
                Poe2PriceInvokeResult::Blocked
            } else if is_poe2price_rate_limit_message(&out) {
                trip_poe2price_circuit(60);
                Poe2PriceInvokeResult::RateLimited
            } else {
                Poe2PriceInvokeResult::Failed
            }
        }
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            if let Ok(Ok(err_text)) = rx_err.recv_timeout(Duration::from_millis(100)) {
                if is_poe2price_blocked_message(&err_text) {
                    trip_poe2price_circuit(600);
                    return Poe2PriceInvokeResult::Blocked;
                }
                if is_poe2price_rate_limit_message(&err_text) {
                    trip_poe2price_circuit(60);
                    return Poe2PriceInvokeResult::RateLimited;
                }
            }
            Poe2PriceInvokeResult::Failed
        }
    }
}

#[derive(Default)]
struct CtrlAltCHeaderFlags {
    active: bool,
    q_inc: u32,
    fractured: bool,
    crafted: bool,
    desecrated: bool,
    implicit: bool,
    enchant: bool,
}

fn strip_quoted_spans(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_quotes = false;
    for ch in s.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if !in_quotes {
            out.push(ch);
        }
    }
    out
}

fn parse_ctrl_alt_c_header_flags(trimmed: &str) -> CtrlAltCHeaderFlags {
    let low = trimmed.to_ascii_lowercase();
    let mut q_inc = 0u32;
    if let Some(pos) = low.rfind("% increased") {
        let before = trimmed[..pos].trim_end();
        let digits: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        if let Ok(q) = digits.parse::<u32>()
            && q > 0
        {
            q_inc = q.min(100);
        }
    }
    // Strip quoted modifier names (e.g. "of Crafting") before checking header tag keywords.
    let meta_low = strip_quoted_spans(trimmed).to_ascii_lowercase();
    CtrlAltCHeaderFlags {
        active: true,
        q_inc,
        fractured: meta_low.contains("fractured"),
        crafted: meta_low.contains("crafted"),
        desecrated: meta_low.contains("desecrated"),
        implicit: meta_low.contains("implicit"),
        enchant: meta_low.contains("enchant"),
    }
}

fn strip_unscalable_value_suffix(line: &str) -> String {
    let mut cur = line.trim_end().to_string();
    loop {
        let low = cur.to_ascii_lowercase();
        let mut cut_at: Option<usize> = None;
        for pat in [
            "— unscalable value",
            "– unscalable value",
            "- unscalable value",
            "(unscalable value)",
        ] {
            if low.ends_with(pat) {
                cut_at = Some(cur.len().saturating_sub(pat.len()));
                break;
            }
        }
        if let Some(pos) = cut_at {
            cur.truncate(pos);
            cur = cur.trim_end().to_string();
        } else {
            break;
        }
    }
    cur
}

fn is_inline_roll_range_paren(inner: &str) -> bool {
    inner.chars().any(|c| c.is_ascii_digit())
        && inner
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '–' | '—' | '+' | ' '))
}

fn strip_inline_roll_ranges_for_poe2price(line: &str) -> String {
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    while i < n {
        if bytes[i] == b'('
            && i > 0
            && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b'%')
            && let Some(rel_end) = line[i + 1..].find(')')
        {
            let inner = &line[i + 1..i + 1 + rel_end];
            if is_inline_roll_range_paren(inner) {
                i += rel_end + 2;
                continue;
            }
        }
        let Some(ch) = line[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Normalize PoE2 `Ctrl+Alt+C` advanced tooltips (containing `{ ... }` modifier headers and
/// inline `(lo-hi)` roll ranges) into canonical plain `Ctrl+C` format before passing to
/// `poe2price.exe`.
///
/// - Fast-paths with zero allocation (`Cow::Borrowed`) when no `{ ... }` header lines exist,
///   keeping plain `Ctrl+C` items 100% untouched.
/// - Omits `{ ... }` modifier header lines, strips `(lo-hi)` inline roll ranges and
///   ` — Unscalable Value`, scales numeric values by `floor(v * (1 + q_inc/100))` for
///   `— NN% Increased` Catalyst headers, and appends standard plain `Ctrl+C` suffixes
///   (`(implicit)`, `(enchant)`, `(fractured)`, `(desecrated)`, `(crafted)`) when not already
///   present so raw `Ctrl+Alt+C` roots match `synth.rs` outcomes 1:1 with zero format-shift bias.
pub fn normalize_ctrl_alt_c_for_poe2price(item_text: &str) -> std::borrow::Cow<'_, str> {
    let has_ctrl_alt_c_headers = item_text.lines().any(|l| {
        let t = l.trim();
        t.starts_with('{') && t.ends_with('}')
    });
    if !has_ctrl_alt_c_headers {
        return std::borrow::Cow::Borrowed(item_text);
    }

    let mut out_lines: Vec<String> = Vec::new();
    let mut hdr = CtrlAltCHeaderFlags::default();

    for raw_line in item_text.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            hdr = parse_ctrl_alt_c_header_flags(trimmed);
            // Omit the `{ ... }` header line itself so poe2price sees canonical plain Ctrl+C.
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with("--------") {
            hdr = CtrlAltCHeaderFlags::default();
            out_lines.push(line.to_string());
            continue;
        }
        if hdr.active {
            let no_unscalable = strip_unscalable_value_suffix(line);
            let mut body = if hdr.q_inc > 0 {
                scale_mod_line_for_poe2price(&no_unscalable, hdr.q_inc)
            } else {
                strip_inline_roll_ranges_for_poe2price(&no_unscalable)
            };
            let body_low = body.to_ascii_lowercase();
            let is_unrevealed_placeholder = body_low.trim().starts_with("desecrated ");
            if hdr.implicit && !body_low.contains("(implicit)") {
                body.push_str(" (implicit)");
            }
            if hdr.enchant && !body_low.contains("(enchant)") {
                body.push_str(" (enchant)");
            }
            if hdr.fractured && !body_low.contains("(fractured)") {
                body.push_str(" (fractured)");
            }
            if hdr.desecrated && !is_unrevealed_placeholder && !body_low.contains("(desecrated)") {
                body.push_str(" (desecrated)");
            }
            if hdr.crafted && !body_low.contains("(crafted)") {
                body.push_str(" (crafted)");
            }
            out_lines.push(body);
        } else {
            out_lines.push(line.to_string());
        }
    }

    std::borrow::Cow::Owned(out_lines.join("\n"))
}

fn scale_mod_line_for_poe2price(line: &str, q_inc: u32) -> String {
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
    let q_scale_i64 = 100i64 + i64::from(q_inc);
    let q_scale_f64 = q_scale_i64 as f64;
    while i < n {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut has_dot = false;
            while i < n && (bytes[i].is_ascii_digit() || (!has_dot && bytes[i] == b'.')) {
                if bytes[i] == b'.' {
                    has_dot = true;
                }
                i += 1;
            }
            let num_str = &line[start..i];
            let scaled = if !has_dot
                && let Ok(vi) = num_str.parse::<i64>()
            {
                // Exact integer PoE2 Catalyst math: avoids IEEE-754 100 * 1.15 = 114.99999999999999
                Some(((vi * q_scale_i64) / 100).to_string())
            } else if let Ok(v) = num_str.parse::<f64>() {
                let sv = ((v * q_scale_f64) / 10.0 + 1e-9).floor() * 0.1;
                Some(format!("{sv:.1}"))
            } else {
                None
            };
            if let Some(sv_str) = scaled {
                out.push_str(&sv_str);
                // Drop any trailing `(lo-hi)` range immediately after the rolled value so
                // poe2price reads the clean catalyzed value directly.
                if i < n
                    && bytes[i] == b'('
                    && let Some(rel_end) = line[i + 1..].find(')')
                    && is_inline_roll_range_paren(&line[i + 1..i + 1 + rel_end])
                {
                    i += rel_end + 2;
                }
            } else {
                out.push_str(num_str);
            }
        } else {
            let Some(ch) = line[i..].chars().next() else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Fetch a [`Poe2PriceEstimate`] for `item_text` with 20-minute disk cache (`poe2price_cache.json`).
///
/// - Checks disk cache first (unless `no_cache == true`), returning in `0ms` on hit (even when `offline == true`).
/// - When `offline == true` and cache misses, returns `Ok(None)` with zero subprocess/network calls.
/// - When `poe2price` binary is absent, times out, or fails, gracefully returns `Ok(None)` so it
///   never fails `pcb brief`.
pub fn fetch_poe2price_estimate(
    item_text: &str,
    league: &str,
    league_dir: &Path,
    ex_per_div: f64,
    offline: bool,
    no_cache: bool,
    bin_override: Option<&Path>,
) -> Result<Option<Poe2PriceEstimate>> {
    let normalized = normalize_ctrl_alt_c_for_poe2price(item_text);
    let item_hash = hash_item_text(&normalized);
    let cache_path = poe2price_cache_path(league_dir);
    let now_s = now_epoch_secs();

    if !no_cache
        && let Some(hit) = lookup_cached_poe2price(
            &cache_path,
            &item_hash,
            league,
            now_s,
            POE2PRICE_CACHE_TTL_SECS,
            ex_per_div,
        )
    {
        return Ok(Some(hit));
    }

    if offline {
        return Ok(None);
    }

    if is_poe2price_circuit_open() {
        return Ok(None);
    }

    let Some(bin) = resolve_poe2price_binary(bin_override) else {
        return Ok(None);
    };

    let Poe2PriceInvokeResult::Ok(stdout) =
        invoke_poe2price_process(&bin, &normalized, league, DEFAULT_POE2PRICE_TIMEOUT_SECS)
    else {
        return Ok(None);
    };

    let Some(est) = parse_poe2price_tsv(&stdout, league, &item_hash, ex_per_div) else {
        return Ok(None);
    };

    if let Err(err) = save_cached_poe2price_atomic(&cache_path, &est) {
        eprintln!("[poe2-merchant] warning: failed to save poe2price cache: {err}");
    }
    Ok(Some(est))
}

fn format_sockets_value(sockets: u8) -> String {
    (0..sockets.max(1)).map(|_| "S").collect::<Vec<_>>().join(" ")
}

fn scale_phys_damage_line(line: &str, ratio: f64) -> Option<String> {
    let (_, rest) = line.split_once(':')?;
    let mut nums: Vec<f64> = Vec::new();
    let mut cur = String::new();
    for ch in rest.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            cur.push(ch);
        } else if !cur.is_empty() {
            if let Ok(v) = cur.parse::<f64>() {
                nums.push(v);
            }
            cur.clear();
            if nums.len() >= 2 {
                break;
            }
        }
    }
    if !cur.is_empty() && nums.len() < 2
        && let Ok(v) = cur.parse::<f64>()
    {
        nums.push(v);
    }
    if nums.len() < 2 {
        return None;
    }
    let lo = (nums[0] * ratio).round().max(1.0) as i64;
    let hi = (nums[1] * ratio).round().max(lo as f64) as i64;
    Some(format!("Physical Damage: {lo}-{hi} (augmented)"))
}

/// Project an unfinished armour/offhand/weapon item (`quality < 20` or empty defence rune sockets,
/// e.g. `Phoenix Clutches` `Q0 2S 170 ES -> 264 ES` or `Rapture Emblem` `Q0 0S 296 ES -> 388 ES`)
/// to its realistic `Q20 + Greater Iron Rune` (`18%` per socket, or `28%` with `Essence of Horror`)
/// header defences/DPS so `poe2price -m` values it on the same finished basis as live Trade2 comps.
///
/// Returns `None` when the item is already finished (`quality >= 20` and no empty defence sockets),
/// corrupted, Unique, or has no local armour/weapon defences to project.
pub fn project_unfinished_defences_for_poe2price(
    item_text: &str,
    parsed: &poe2_craft_solver::ParsedItem,
) -> Option<String> {
    if parsed.corrupted || parsed.rarity.eq_ignore_ascii_case("Unique") {
        return None;
    }

    let (root, meta) = poe2_craft_solver::state_from_parsed(parsed);
    let is_atk_weapon = poe2_craft_solver::is_attack_weapon_slot(meta.slot_id);
    let has_armour_def = !is_atk_weapon
        && (meta.base_es > 0
            || meta.base_ev > 0
            || meta.base_ar > 0
            || parsed.energy_shield > 0
            || parsed.evasion > 0
            || parsed.armour > 0);
    let has_weapon_dps = is_atk_weapon
        && parsed.total_dps > 0.0
        && (meta.base_phys_avg_dmg > 0.0 || parsed.phys_dps > 0.0);
    if !has_armour_def && !has_weapon_dps {
        return None;
    }

    let needs_quality = parsed.quality < 20;
    let has_jewel_socket_rune = parsed.runes.iter().any(|r| {
        let low = r.to_ascii_lowercase();
        low.contains("destroys all augment sockets") || low.contains("create a jewel socket")
    });
    let eff_iron_sockets = if has_jewel_socket_rune {
        0
    } else {
        meta.sockets
            .saturating_sub(root.eff_astrids_rune_sockets(&meta))
    };
    let non_bonded_runes = parsed
        .runes
        .iter()
        .filter(|r| !r.trim().to_ascii_lowercase().starts_with("bonded:"))
        .count() as u8;
    // Any already-socketed augment (Iron Rune, Soul Core, Idol, Gaze) occupies its socket and
    // must NEVER be treated as an empty unfinished socket to overwrite with Greater Iron Runes.
    let occupied_sockets = parsed
        .filled_rune_sockets
        .max(parsed.filled_iron_rune_sockets)
        .max(non_bonded_runes)
        .saturating_sub(meta.astrids_rune_sockets)
        .min(eff_iron_sockets);
    let empty_def_sockets = eff_iron_sockets.saturating_sub(occupied_sockets);
    if !needs_quality && empty_def_sockets == 0 {
        return None;
    }

    let (proj_a, proj_b, proj_c) = poe2_craft_solver::projected_defences(&root, &meta, false);
    let norm = normalize_ctrl_alt_c_for_poe2price(item_text);

    let per_rune =
        poe2_craft_solver::iron_rune_pct_per_socket(false, !is_atk_weapon && root.has_horror(), false);

    if has_armour_def {
        let proj_es = if parsed.energy_shield > 0 || meta.base_es > 0 {
            proj_a.max(parsed.energy_shield)
        } else {
            0
        };
        let proj_ev = if parsed.evasion > 0 || meta.base_ev > 0 {
            proj_b.max(parsed.evasion)
        } else {
            0
        };
        let proj_ar = if parsed.armour > 0 || meta.base_ar > 0 {
            proj_c.max(parsed.armour)
        } else {
            0
        };
        if proj_es <= parsed.energy_shield
            && proj_ev <= parsed.evasion
            && proj_ar <= parsed.armour
        {
            return None;
        }

        let target_rune_pct = if empty_def_sockets > 0 {
            let existing_rune_pct = parsed
                .rune_es_inc
                .max(parsed.rune_ev_inc)
                .max(parsed.rune_ar_inc);
            existing_rune_pct + (empty_def_sockets as i32) * per_rune
        } else {
            0
        };

        let raw_lines: Vec<&str> = norm.lines().collect();
        let has_quality_line = raw_lines
            .iter()
            .any(|l| l.trim_start().starts_with("Quality:"));
        let has_sockets_line = raw_lines
            .iter()
            .any(|l| l.trim_start().starts_with("Sockets:"));
        let has_iron_rune_line = raw_lines.iter().any(|l| {
            let low = l.to_ascii_lowercase();
            low.contains("(rune)")
                && low.contains("armour, evasion and energy shield")
        });

        let mut out_lines: Vec<String> = Vec::with_capacity(raw_lines.len() + 4);
        let mut inserted_quality = !needs_quality || has_quality_line;
        let mut inserted_sockets = meta.sockets <= parsed.sockets || has_sockets_line;
        let mut inserted_rune = empty_def_sockets == 0 || has_iron_rune_line;
        let mut after_ilvl_section = false;

        for line in raw_lines {
            let trimmed = line.trim();
            if needs_quality && trimmed.starts_with("Quality:") {
                out_lines.push("Quality: +20% (augmented)".to_string());
                continue;
            }
            if !inserted_quality
                && (trimmed.starts_with("Energy Shield:")
                    || trimmed.starts_with("Armour:")
                    || trimmed.starts_with("Evasion Rating:"))
            {
                out_lines.push("Quality: +20% (augmented)".to_string());
                inserted_quality = true;
            }
            if trimmed.starts_with("Energy Shield:") && proj_es > 0 {
                out_lines.push(format!("Energy Shield: {proj_es} (augmented)"));
                continue;
            }
            if trimmed.starts_with("Evasion Rating:") && proj_ev > 0 {
                out_lines.push(format!("Evasion Rating: {proj_ev} (augmented)"));
                continue;
            }
            if trimmed.starts_with("Armour:") && proj_ar > 0 {
                out_lines.push(format!("Armour: {proj_ar} (augmented)"));
                continue;
            }
            if trimmed.starts_with("Sockets:") && meta.sockets > parsed.sockets {
                out_lines.push(format!("Sockets: {}", format_sockets_value(meta.sockets)));
                continue;
            }
            if !inserted_sockets && trimmed.starts_with("Item Level:") {
                out_lines.push(format!("Sockets: {}", format_sockets_value(meta.sockets)));
                out_lines.push("--------".to_string());
                inserted_sockets = true;
            }
            if trimmed.starts_with("Item Level:") {
                after_ilvl_section = true;
                out_lines.push(line.to_string());
                continue;
            }
            if after_ilvl_section && !inserted_rune && trimmed.starts_with("--------") {
                out_lines.push(line.to_string());
                out_lines.push(format!(
                    "{target_rune_pct}% increased Armour, Evasion and Energy Shield (rune)"
                ));
                out_lines.push("--------".to_string());
                inserted_rune = true;
                after_ilvl_section = false;
                continue;
            }
            if empty_def_sockets > 0 && has_iron_rune_line {
                let low = trimmed.to_ascii_lowercase();
                if low.contains("(rune)") && low.contains("armour, evasion and energy shield") {
                    out_lines.push(format!(
                        "{target_rune_pct}% increased Armour, Evasion and Energy Shield (rune)"
                    ));
                    continue;
                }
            }
            out_lines.push(line.to_string());
        }
        if !inserted_rune && target_rune_pct > 0 {
            out_lines.push("--------".to_string());
            out_lines.push(format!(
                "{target_rune_pct}% increased Armour, Evasion and Energy Shield (rune)"
            ));
        }
        return Some(out_lines.join("\n"));
    }

    // Attack weapon with unfinished quality or empty phys rune sockets
    let proj_dps = proj_a;
    let proj_pdps = proj_b;
    if proj_dps <= parsed.total_dps.round() as i32 || parsed.phys_dps <= 0.0 {
        return None;
    }
    let pdps_ratio = (proj_pdps as f64) / parsed.phys_dps.max(1.0);
    if !pdps_ratio.is_finite() || pdps_ratio <= 1.005 {
        return None;
    }

    let target_rune_pct = if empty_def_sockets > 0 {
        parsed.rune_phys_inc + (empty_def_sockets as i32) * per_rune
    } else {
        0
    };
    let raw_lines: Vec<&str> = norm.lines().collect();
    let has_quality_line = raw_lines
        .iter()
        .any(|l| l.trim_start().starts_with("Quality:"));
    let has_sockets_line = raw_lines
        .iter()
        .any(|l| l.trim_start().starts_with("Sockets:"));
    let has_phys_rune_line = raw_lines.iter().any(|l| {
        let low = l.to_ascii_lowercase();
        low.contains("(rune)") && low.contains("increased physical damage")
    });

    let mut out_lines: Vec<String> = Vec::with_capacity(raw_lines.len() + 4);
    let mut inserted_quality = !needs_quality || has_quality_line;
    let mut inserted_sockets = meta.sockets <= parsed.sockets || has_sockets_line;
    let mut inserted_rune = empty_def_sockets == 0 || has_phys_rune_line;
    let mut after_ilvl_section = false;

    for line in raw_lines {
        let trimmed = line.trim();
        if needs_quality && trimmed.starts_with("Quality:") {
            out_lines.push("Quality: +20% (augmented)".to_string());
            continue;
        }
        if !inserted_quality && trimmed.starts_with("Physical Damage:") {
            out_lines.push("Quality: +20% (augmented)".to_string());
            inserted_quality = true;
        }
        if trimmed.starts_with("Physical Damage:")
            && let Some(scaled) = scale_phys_damage_line(trimmed, pdps_ratio)
        {
            out_lines.push(scaled);
            continue;
        }
        if trimmed.starts_with("Sockets:") && meta.sockets > parsed.sockets {
            out_lines.push(format!("Sockets: {}", format_sockets_value(meta.sockets)));
            continue;
        }
        if !inserted_sockets && trimmed.starts_with("Item Level:") {
            out_lines.push(format!("Sockets: {}", format_sockets_value(meta.sockets)));
            out_lines.push("--------".to_string());
            inserted_sockets = true;
        }
        if trimmed.starts_with("Item Level:") {
            after_ilvl_section = true;
            out_lines.push(line.to_string());
            continue;
        }
        if after_ilvl_section && !inserted_rune && trimmed.starts_with("--------") {
            out_lines.push(line.to_string());
            out_lines.push(format!(
                "{target_rune_pct}% increased Physical Damage (rune)"
            ));
            out_lines.push("--------".to_string());
            inserted_rune = true;
            after_ilvl_section = false;
            continue;
        }
        if empty_def_sockets > 0 && has_phys_rune_line {
            let low = trimmed.to_ascii_lowercase();
            if low.contains("(rune)") && low.contains("increased physical damage") {
                out_lines.push(format!(
                    "{target_rune_pct}% increased Physical Damage (rune)"
                ));
                continue;
            }
        }
        out_lines.push(line.to_string());
    }
    if !inserted_rune && target_rune_pct > 0 {
        out_lines.push("--------".to_string());
        out_lines.push(format!(
            "{target_rune_pct}% increased Physical Damage (rune)"
        ));
    }
    Some(out_lines.join("\n"))
}

/// Evaluate a batch of PoE2 item texts using single-process multi-item piping (`poe2price -m`
/// with up to [`MAX_POE2PRICE_PIPE_CHUNK`] = 6 items joined by `\n\n` per process, reusing ONE
/// process + ONE HTTP/2 keep-alive TLS connection!) across up to [`MAX_POE2PRICE_BATCH_WORKERS`]
/// = 3 workers with immediate HTTP 429 rate-limit abort:
/// - Checks `poe2price_cache.json` once upfront so cached items return in `0ms`.
/// - Deduplicates cache misses by normalized item hash; `<= 6` misses run in ONE single
///   `poe2price -m -l <league>` subprocess (~85ms per extra item, zero extra `CreateProcess` or
///   TLS handshakes!).
/// - Atomically writes all fresh cache entries in ONE save at the end so concurrent workers never
///   race on `poe2price_cache.json`.
pub fn fetch_poe2price_batch(
    items: &[&str],
    league: &str,
    league_dir: &Path,
    ex_per_div: f64,
    offline: bool,
    no_cache: bool,
    bin_override: Option<&Path>,
) -> Vec<Option<Poe2PriceEstimate>> {
    if items.is_empty() {
        return Vec::new();
    }

    let cache_path = poe2price_cache_path(league_dir);
    let now_s = now_epoch_secs();
    let disk_cache: Option<Poe2PriceCacheFile> = if no_cache {
        None
    } else {
        load_poe2price_cache_mtime_cached(&cache_path)
    };

    let mut results: Vec<Option<Poe2PriceEstimate>> = vec![None; items.len()];
    let mut normalized_texts: Vec<String> = Vec::with_capacity(items.len());
    let mut miss_groups: HashMap<String, Vec<usize>> = HashMap::new();
    let mut unique_misses: Vec<(String, usize)> = Vec::new();

    for (idx, raw) in items.iter().enumerate() {
        let norm = normalize_ctrl_alt_c_for_poe2price(raw).into_owned();
        let item_hash = hash_item_text(&norm);
        let cache_key = poe2price_cache_key(&item_hash, league);
        normalized_texts.push(norm);

        if let Some(ref cache) = disk_cache
            && let Some(entry) = cache.entries.get(&cache_key)
            && now_s.saturating_sub(entry.fetched_at_epoch_s) <= POE2PRICE_CACHE_TTL_SECS
        {
            let mut hit = entry.clone();
            hit.from_cache = true;
            hit.recompute_div(ex_per_div);
            results[idx] = Some(hit);
            continue;
        }

        let group = miss_groups.entry(item_hash.clone()).or_default();
        if group.is_empty() {
            unique_misses.push((item_hash, idx));
        }
        group.push(idx);
    }

    if offline || unique_misses.is_empty() || is_poe2price_circuit_open() {
        return results;
    }

    let Some(bin) = resolve_poe2price_binary(bin_override) else {
        return results;
    };

    // Group uncached misses into multi-item pipe chunks of <= MAX_POE2PRICE_PIPE_CHUNK (6).
    // Interactive Ctrl+C (1..=6 misses) runs in ONE single `poe2price -m` process!
    let chunks: Vec<&[(String, usize)]> = unique_misses.chunks(MAX_POE2PRICE_PIPE_CHUNK).collect();
    let worker_count = chunks.len().min(MAX_POE2PRICE_BATCH_WORKERS);
    let cursor = std::sync::atomic::AtomicUsize::new(0);
    let rate_limited = std::sync::atomic::AtomicBool::new(false);
    let mut fresh_estimates: Vec<(String, Poe2PriceEstimate)> = Vec::new();

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let bin_ref = bin.as_path();
            let chunks_ref = &chunks;
            let norm_ref = &normalized_texts;
            let cursor_ref = &cursor;
            let rl_ref = &rate_limited;
            handles.push(scope.spawn(move || {
                let mut local_out: Vec<(String, Poe2PriceEstimate)> = Vec::new();
                let mut made_request = false;
                loop {
                    if rl_ref.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    let pos = cursor_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if pos >= chunks_ref.len() {
                        break;
                    }
                    if made_request {
                        std::thread::sleep(Duration::from_millis(
                            POE2PRICE_BATCH_INTER_REQUEST_DELAY_MS,
                        ));
                        if rl_ref.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                    }
                    made_request = true;
                    let chunk = chunks_ref[pos];
                    let timeout_s = (DEFAULT_POE2PRICE_TIMEOUT_SECS + chunk.len() as u64).min(15);

                    if chunk.len() == 1 {
                        let (ref item_hash, text_idx) = chunk[0];
                        match invoke_poe2price_process(
                            bin_ref,
                            &norm_ref[text_idx],
                            league,
                            timeout_s,
                        ) {
                            Poe2PriceInvokeResult::Ok(stdout) => {
                                if let Some(est) =
                                    parse_poe2price_tsv(&stdout, league, item_hash, ex_per_div)
                                {
                                    local_out.push((item_hash.clone(), est));
                                }
                            }
                            Poe2PriceInvokeResult::Blocked | Poe2PriceInvokeResult::RateLimited => {
                                rl_ref.store(true, std::sync::atomic::Ordering::Relaxed);
                                break;
                            }
                            Poe2PriceInvokeResult::Failed => {}
                        }
                        continue;
                    }

                    // Multi-item single-process pipe (separated by `\n\n`)
                    let combined_input = chunk
                        .iter()
                        .map(|(_, text_idx)| sanitize_for_multi_pipe(&norm_ref[*text_idx]))
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    let hashes: Vec<&str> = chunk.iter().map(|(h, _)| h.as_str()).collect();
                    match invoke_poe2price_process(bin_ref, &combined_input, league, timeout_s) {
                        Poe2PriceInvokeResult::Ok(stdout) => {
                            let parsed_vec =
                                parse_poe2price_multi_tsv(&stdout, league, &hashes, ex_per_div);
                            let matched = parsed_vec.iter().filter(|o| o.is_some()).count();
                            if matched == chunk.len() {
                                for ((item_hash, _), est_opt) in chunk.iter().zip(parsed_vec) {
                                    if let Some(est) = est_opt {
                                        local_out.push((item_hash.clone(), est));
                                    }
                                }
                            } else {
                                // Safe per-item fallback only on unexpected multi-item count mismatch
                                for (item_hash, text_idx) in chunk {
                                    if rl_ref.load(std::sync::atomic::Ordering::Relaxed) {
                                        break;
                                    }
                                    match invoke_poe2price_process(
                                        bin_ref,
                                        &norm_ref[*text_idx],
                                        league,
                                        DEFAULT_POE2PRICE_TIMEOUT_SECS,
                                    ) {
                                        Poe2PriceInvokeResult::Ok(single_out) => {
                                            if let Some(est) = parse_poe2price_tsv(
                                                &single_out,
                                                league,
                                                item_hash,
                                                ex_per_div,
                                            ) {
                                                local_out.push((item_hash.clone(), est));
                                            }
                                        }
                                        Poe2PriceInvokeResult::Blocked
                                        | Poe2PriceInvokeResult::RateLimited => {
                                            rl_ref.store(true, std::sync::atomic::Ordering::Relaxed);
                                            break;
                                        }
                                        Poe2PriceInvokeResult::Failed => {}
                                    }
                                }
                            }
                        }
                        Poe2PriceInvokeResult::Blocked | Poe2PriceInvokeResult::RateLimited => {
                            rl_ref.store(true, std::sync::atomic::Ordering::Relaxed);
                            break;
                        }
                        Poe2PriceInvokeResult::Failed => {}
                    }
                }
                local_out
            }));
        }
        for h in handles {
            if let Ok(part) = h.join() {
                fresh_estimates.extend(part);
            }
        }
    });

    if !fresh_estimates.is_empty() {
        let to_save: Vec<Poe2PriceEstimate> =
            fresh_estimates.iter().map(|(_, est)| est.clone()).collect();
        if let Err(err) = save_cached_poe2price_batch_atomic(&cache_path, &to_save) {
            eprintln!("[poe2-merchant] warning: failed to save poe2price batch cache: {err}");
        }

        for (item_hash, est) in fresh_estimates {
            if let Some(indices) = miss_groups.get(&item_hash) {
                for &idx in indices {
                    results[idx] = Some(est.clone());
                }
            }
        }
    }

    results
}

/// Filename for persistent append-only `Ctrl+C` vs `poe2price` major disagreement alerts.
pub const PRICE_DISAGREEMENTS_FILENAME: &str = "price_disagreements.jsonl";

/// Structured disagreement alert record persisted whenever our local valuator and `poe2price`
/// disagree sharply on a `Ctrl+C` item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PriceDisagreementRecord {
    pub timestamp_utc: String,
    pub league: String,
    pub item_hash: String,
    pub item_name: String,
    pub base_type: String,
    pub slot_key: String,
    pub our_div: f64,
    pub poe2price_div: f64,
    pub poe2price_conf: u32,
    pub ratio: f64,
    pub valuation_source: String,
    pub surface_age_secs: Option<u64>,
    pub raw_item_text: String,
}

fn fmt_disagree_val(div: f64, cpd: f64) -> String {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 { cpd } else { 25.0 };
    if div >= 1.0 {
        format!("{div:.1}d")
    } else if div > 0.0 {
        let c = div * eff_cpd;
        if c >= 1.0 {
            format!("{c:.0}c")
        } else {
            format!("{c:.1}c")
        }
    } else {
        "0c".to_string()
    }
}

/// Return an alert banner string when our local estimate (`our_div`) and `poe2price` (`p2p_div`)
/// disagree materially, so both the in-game HUD and `price_disagreements.jsonl` flag it immediately.
///
/// Triggers when:
/// - `max(our, p2p) >= 0.50d` AND `max / min.max(0.05) >= 3.0`, OR
/// - `|our - p2p| >= 3.0d` AND `max / min.max(0.05) >= 2.0`.
pub fn poe2price_disagreement_banner(
    our_div: f64,
    p2p_div: f64,
    p2p_conf: u32,
    cpd: f64,
) -> Option<String> {
    if !our_div.is_finite() || !p2p_div.is_finite() || our_div < 0.0 || p2p_div <= 0.0 {
        return None;
    }
    let hi = our_div.max(p2p_div);
    let lo = our_div.min(p2p_div);
    let diff = (our_div - p2p_div).abs();
    let ratio = hi / lo.max(0.05);
    let is_major = (hi >= 0.50 && ratio >= 3.0) || (diff >= 3.0 && ratio >= 2.0);
    if !is_major {
        return None;
    }
    Some(format!(
        "⚠ DISAGREE: Us {} vs Overlay {} (c{})",
        fmt_disagree_val(our_div, cpd),
        fmt_disagree_val(p2p_div, cpd),
        p2p_conf
    ))
}

/// Append a [`PriceDisagreementRecord`] to `<league_dir>/price_disagreements.jsonl` so every
/// major `Ctrl+C` vs `poe2price` mismatch is recorded for root-cause investigation.
pub fn append_price_disagreement_jsonl(
    league_dir: &Path,
    record: &PriceDisagreementRecord,
) -> Result<()> {
    let _ = fs::create_dir_all(league_dir);
    let path = league_dir.join(PRICE_DISAGREEMENTS_FILENAME);
    let line = serde_json::to_string(record).context("serialize PriceDisagreementRecord")?;
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("open {}", path.display()))?;
    writeln!(f, "{line}").with_context(|| format!("append {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(label: &str) -> Self {
            let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "poe2-poe2price-{label}-{}-{n}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const SAMPLE_EAGLE_WEAVER_TSV: &str = "\
1080.7\t246.0\t4735.9\t16\tEagle Weaver, Sacred Focus
\tx17.75\t+1 to Level of all Minion Skills
\tx2.93\tpseudo_total_elemental_resistance
\tx1.83\t18% increased Armour, Evasion and Energy Shield
\tx1.29\t93% increased Energy Shield
\tx1.12\t# to maximum Energy Shield (Local)
\tx1.10\tpseudo_total_lightning_resistance
\tx1.09\t+85 to maximum Energy Shield
\tx0.81\tpseudo_total_cold_resistance
\tx0.64\t35% reduced Attribute Requirements
";

    const SAMPLE_ARMAGEDDON_BAND_TSV: &str = "\
294.1\t58.0\t1475.2\t17\tArmageddon Band, Ruby Ring
\tx2.70\t+83 to maximum Life
\tx2.17\t+24% to Fire Resistance
\tx1.71\t+30% to Cold Resistance
\tx1.70\tMinions have 9% increased Attack and Cast Speed
\tx1.69\tMinions have 29% increased maximum Life
\tx1.20\tMinions have 22% increased Critical Hit Chance
\tx0.76\t# to Accuracy Rating (Local)
\tx0.78\t+89 to Accuracy Rating
";

    #[test]
    fn parses_real_eagle_weaver_and_armageddon_band_tsv_with_dead_factors() {
        let eagle = parse_poe2price_tsv(
            SAMPLE_EAGLE_WEAVER_TSV,
            "Conquerors of Wraeclast",
            "a493d9d390e630a6",
            250.0,
        )
        .expect("parse Eagle Weaver TSV");
        assert_eq!(eagle.item_name, "Eagle Weaver, Sacred Focus");
        assert!((eagle.price_ex - 1080.7).abs() < 1e-6);
        assert!((eagle.low_ex - 246.0).abs() < 1e-6);
        assert!((eagle.high_ex - 4735.9).abs() < 1e-6);
        assert!((eagle.price_div - 4.3228).abs() < 1e-4);
        assert!((eagle.low_div - 0.9840).abs() < 1e-4);
        assert!((eagle.high_div - 18.9436).abs() < 1e-4);
        assert_eq!(eagle.confidence, 16);
        assert_eq!(eagle.mod_factors.len(), 9);
        assert_eq!(eagle.mod_factors[0].text, "+1 to Level of all Minion Skills");
        assert!((eagle.mod_factors[0].factor - 17.75).abs() < 1e-6);
        assert_eq!(eagle.mod_factors[8].text, "35% reduced Attribute Requirements");
        assert!((eagle.mod_factors[8].factor - 0.64).abs() < 1e-6);

        let block = eagle.format_compact_block();
        assert!(block.contains("OVERLAY II MODEL (poe2price -m):"));
        assert!(block.contains("Conf: 16/100 (low conf: trust live Trade2 comps over est)"));
        assert!(block.contains("+1 Minion (x17.8)"));
        assert!(block.contains("EleRes (x2.9)"));
        assert!(block.contains("Dead: AttrReq (x0.64)"));

        let band = parse_poe2price_tsv(
            SAMPLE_ARMAGEDDON_BAND_TSV,
            "Conquerors of Wraeclast",
            "bec4b43082770814",
            250.0,
        )
        .expect("parse Armageddon Band TSV");
        assert_eq!(band.item_name, "Armageddon Band, Ruby Ring");
        assert_eq!(band.confidence, 17);
        assert_eq!(band.mod_factors.len(), 8);
        assert!((band.mod_factors[0].factor - 2.70).abs() < 1e-6);
        assert_eq!(band.mod_factors[3].text, "Minions have 9% increased Attack and Cast Speed");
        assert!((band.mod_factors[6].factor - 0.76).abs() < 1e-6);

        let band_block = band.format_compact_block();
        assert!(band_block.contains("Life (x2.7)"));
        assert!(band_block.contains("Minion AS (x1.70)"));
        assert!(band_block.contains("Dead: Accuracy (x0.76)"));
    }

    #[test]
    fn cache_hit_miss_ttl_and_graceful_none_when_binary_missing() {
        let dir = TestDir::new("cache-missing");
        let cache_path = poe2price_cache_path(&dir.0);
        let league = "Conquerors of Wraeclast";
        let item_text = "Item Class: Foci\nRarity: Rare\nEagle Weaver\nSacred Focus";
        let item_hash = hash_item_text(item_text);

        // Missing binary returns Ok(None) cleanly without error
        let missing_bin = dir.0.join("does-not-exist-poe2price.exe");
        let res = fetch_poe2price_estimate(
            item_text,
            league,
            &dir.0,
            250.0,
            false,
            false,
            Some(&missing_bin),
        )
        .expect("missing binary must gracefully return Ok(None)");
        assert!(res.is_none());

        // Save estimate into 6h disk cache
        let mut est = parse_poe2price_tsv(SAMPLE_EAGLE_WEAVER_TSV, league, &item_hash, 250.0)
            .expect("parse sample");
        est.fetched_at_epoch_s = 1_700_000_000;
        save_cached_poe2price_atomic(&cache_path, &est).expect("save cache");

        // Hit 5 hours later (within 6h TTL) and recomputes div with updated ex_per_div
        let hit = lookup_cached_poe2price(
            &cache_path,
            &item_hash,
            league,
            1_700_018_000,
            POE2PRICE_CACHE_TTL_SECS,
            200.0,
        )
        .expect("expected cache hit within 6h");
        assert!(hit.from_cache);
        assert!((hit.price_div - 5.4035).abs() < 1e-4);

        // Miss 6h + 1m later (expired)
        let miss = lookup_cached_poe2price(
            &cache_path,
            &item_hash,
            league,
            1_700_021_660,
            POE2PRICE_CACHE_TTL_SECS,
            250.0,
        );
        assert!(miss.is_none());

        // Offline call hits valid cache entry (0ms) when timestamp is current
        est.fetched_at_epoch_s = now_epoch_secs();
        save_cached_poe2price_atomic(&cache_path, &est).expect("save fresh cache");
        let offline_hit = fetch_poe2price_estimate(
            item_text,
            league,
            &dir.0,
            250.0,
            true,
            false,
            Some(&missing_bin),
        )
        .expect("offline cache lookup succeeds")
        .expect("offline call should return fresh cache hit");
        assert!(offline_hit.from_cache);
        assert_eq!(offline_hit.confidence, 16);

        // Binary resolution order: POE2PRICE_BIN -> PATH -> sibling of current_exe
        let env_bin = dir.0.join("env_poe2price.exe");
        let path_dir = dir.0.join("path_dir");
        let exe_dir = dir.0.join("exe_dir");
        fs::create_dir_all(&path_dir).unwrap();
        fs::create_dir_all(&exe_dir).unwrap();
        let path_bin = path_dir.join(if cfg!(windows) { "poe2price.exe" } else { "poe2price" });
        let exe_bin = exe_dir.join(if cfg!(windows) { "poe2price.exe" } else { "poe2price" });
        fs::write(&env_bin, b"").unwrap();
        fs::write(&path_bin, b"").unwrap();
        fs::write(&exe_bin, b"").unwrap();

        let env_bin_s = env_bin.to_string_lossy().into_owned();
        let path_dir_s = path_dir.to_string_lossy().into_owned();
        let r1 = resolve_poe2price_binary_with(
            None,
            |k| match k {
                ENV_POE2PRICE_BIN => Some(OsString::from(&env_bin_s)),
                "PATH" => Some(OsString::from(&path_dir_s)),
                _ => None,
            },
            Some(&exe_dir),
        );
        assert_eq!(r1.as_deref(), Some(env_bin.as_path()));

        let r2 = resolve_poe2price_binary_with(
            None,
            |k| match k {
                "PATH" => Some(OsString::from(&path_dir_s)),
                _ => None,
            },
            Some(&exe_dir),
        );
        assert_eq!(r2.as_deref(), Some(path_bin.as_path()));

        let r3 = resolve_poe2price_binary_with(None, |_| None, Some(&exe_dir));
        assert_eq!(r3.as_deref(), Some(exe_bin.as_path()));
    }

    #[test]
    fn poe2price_disagreement_banner_flags_major_gaps_and_ignores_noise() {
        let alert = poe2price_disagreement_banner(0.008, 6.1, 43, 25.0)
            .expect("0.2c vs 6.1d must trigger alert");
        assert!(alert.contains("DISAGREE") && alert.contains("6.1d") && alert.contains("c43"));
        assert!(poe2price_disagreement_banner(15.0, 30.0, 60, 25.0).is_some());
        assert!(poe2price_disagreement_banner(0.01, 0.08, 25, 25.0).is_none());
        assert!(poe2price_disagreement_banner(4.5, 5.2, 55, 25.0).is_none());
    }

    #[test]
    fn normalize_ctrl_alt_c_strips_headers_ranges_scales_catalysts_and_preserves_tags() {
        // Plain Ctrl+C (no `{ ... }` headers) stays 100% unchanged and zero-allocation.
        let plain = "Item Class: Amulets\nRarity: Rare\nPlain\nGold Amulet\n--------\n+3 to Level of all Minion Skills";
        assert!(matches!(
            normalize_ctrl_alt_c_for_poe2price(plain),
            std::borrow::Cow::Borrowed(_)
        ));

        let brimstone_q34 = concat!(
            "Item Class: Amulets\nRarity: Rare\nBrimstone Torc\nBloodstone Amulet\n--------\n",
            "Quality (Minion Modifiers): +34% (augmented)\n--------\n",
            "{ Implicit Modifier — Life }\n+15(12-16) to maximum Life\n--------\n",
            "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n",
            "+20% to Maximum Quality — Unscalable Value\n",
            "{ Prefix Modifier \"Marchioness'\" (Tier: 2) }\n+45(43-46) to Spirit\n",
            "{ Suffix Modifier \"of the Overseer\" (Tier: 1) — Minion, Gem — 34% Increased }\n",
            "+3 to Level of all Minion Skills\n",
            "{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 1) — Speed }\n",
            "4(3-6)% increased Skill Speed\n",
            "--------\nFractured Item"
        );
        let norm_bt = normalize_ctrl_alt_c_for_poe2price(brimstone_q34);
        assert!(!norm_bt.contains('{'), "must strip all Ctrl+Alt+C headers:\n{norm_bt}");
        assert!(
            !norm_bt.contains("Unscalable Value"),
            "must strip Unscalable Value:\n{norm_bt}"
        );
        assert!(
            norm_bt.contains("+15 to maximum Life (implicit)"),
            "expected stripped implicit range + tag:\n{norm_bt}"
        );
        assert!(
            norm_bt.contains("+20% to Maximum Quality (fractured) (crafted)"),
            "expected combined fractured+crafted tags:\n{norm_bt}"
        );
        assert!(
            norm_bt.contains("+45 to Spirit"),
            "expected stripped inline roll range on Spirit:\n{norm_bt}"
        );
        assert!(
            norm_bt.contains("+4 to Level of all Minion Skills"),
            "Q34 +3 Minion must scale to +4 for poe2price, got:\n{norm_bt}"
        );
        assert!(
            norm_bt.contains("4% increased Skill Speed (desecrated)"),
            "Subsequent unscaled mod must not inherit 34% scaling and must keep (desecrated), got:\n{norm_bt}"
        );

        let storm_q60 = concat!(
            "Item Class: Rings\nRarity: Rare\nStorm Whorl\nBreach Ring\n--------\n",
            "Quality (Minion Modifiers): +60% (augmented)\n--------\n",
            "{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Damage, Minion — 60% Increased }\n",
            "Minions deal 17(15-25)% increased Damage if you've Hit Recently\n",
            "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical — 60% Increased }\n",
            "Minions have 35(29-36)% increased Critical Hit Chance\n",
            "{ Suffix Modifier \"of Elimination\" (Tier: 1) — Damage, Minion, Critical — 60% Increased }\n",
            "Minions have 20(16-20)% increased Critical Damage Bonus\n",
            "{ Suffix Modifier \"of the Phantom\" (Tier: 1) — Attribute }\n",
            "+33(31-33) to Dexterity\n",
            "{ Prefix Modifier \"Crackling\" (Tier: 2) — Damage, Elemental, Lightning }\n",
            "Adds 3(1-3) to 54(48-59) Lightning Damage to Attacks\n"
        );
        let norm_sw = normalize_ctrl_alt_c_for_poe2price(storm_q60);
        assert!(!norm_sw.contains('{'), "must strip headers:\n{norm_sw}");
        assert!(
            norm_sw.contains("Minions deal 27% increased Damage if you've Hit Recently (desecrated)"),
            "got:\n{norm_sw}"
        );
        assert!(norm_sw.contains("Minions have 56% increased Critical Hit Chance"), "got:\n{norm_sw}");
        assert!(norm_sw.contains("Minions have 32% increased Critical Damage Bonus"), "got:\n{norm_sw}");
        assert!(norm_sw.contains("+33 to Dexterity"), "got:\n{norm_sw}");
        assert!(
            norm_sw.contains("Adds 3 to 54 Lightning Damage to Attacks"),
            "multi-number roll range must strip cleanly:\n{norm_sw}"
        );

        // Verify parity with synth.rs::remove_mod_and_add no-op on Ctrl+Alt+C Rapture Emblem #711!
        let rapture_ctrl_alt_c = concat!(
            "Item Class: Foci\nRarity: Rare\nRapture Emblem\nTasalian Focus\n--------\n",
            "Quality: +20% (augmented)\nEnergy Shield: 403 (augmented)\n--------\n",
            "Sockets: S\n--------\nItem Level: 82\n--------\n",
            "18% increased Armour, Evasion and Energy Shield (rune)\n--------\n",
            "{ Fractured Prefix Modifier \"Unfaltering\" (Tier: 1) — Defences }\n",
            "96(92-100)% increased Energy Shield (fractured)\n",
            "{ Fractured Prefix Modifier \"Magister's\" (Tier: 1) — Caster, Gem }\n",
            "+1 to Level of all Spell Skills (fractured)\n",
            "{ Prefix Modifier \"Blazing\" (Tier: 2) — Defences }\n",
            "+76(74-80) to maximum Energy Shield\n",
            "{ Suffix Modifier \"of the Abyss\" (Tier: 1) — Chaos, Resistance }\n",
            "+27(24-27)% to Chaos Resistance\n",
            "{ Suffix Modifier \"of the Genius\" (Tier: 4) — Attribute }\n",
            "+23(21-24) to Intelligence\n",
            "--------\nFractured Item"
        );
        let norm_re = normalize_ctrl_alt_c_for_poe2price(rapture_ctrl_alt_c);
        let pdb = poe2_craft_solver::Poe2Db::empty();
        let parsed_re = poe2_craft_solver::parse_poe2_item(rapture_ctrl_alt_c, &pdb).unwrap();
        let synth_noop = crate::craft_advisor::synth::remove_mod_and_add(
            rapture_ctrl_alt_c,
            &parsed_re,
            None,
            None,
            false,
            false,
            false,
        );
        assert_eq!(
            norm_re.as_ref(),
            synth_noop.as_str(),
            "Ctrl+Alt+C normalization and synth.rs no-op must produce byte-identical plain Ctrl+C!"
        );
    }

    #[test]
    fn poe2price_rate_limit_detection_and_batch_worker_cap() {
        assert_eq!(MAX_POE2PRICE_BATCH_WORKERS, 3);
        assert_eq!(MAX_POE2PRICE_PIPE_CHUNK, 6);
        assert_eq!(POE2PRICE_BATCH_INTER_REQUEST_DELAY_MS, 50);
        assert!(is_poe2price_rate_limit_message("HTTP error 429 Too Many Requests"));
        assert!(is_poe2price_rate_limit_message("status: 429"));
        assert!(is_poe2price_rate_limit_message("Error: too many requests from client"));
        assert!(!is_poe2price_rate_limit_message("connection timed out"));
    }

    #[test]
    fn parse_poe2price_multi_tsv_parses_piped_multi_item_output_in_order() {
        let multi_stdout = "\
18.5\t4.4\t70.2\t49\tA, Breach Ring
\tx1.98\tMinions have 35% increased Critical Hit Chance
\tx1.42\t+72 to maximum Life
15.5\t3.3\t62.5\t46\tB, Breach Ring
\tx1.68\tMinions have 30% increased Critical Damage Bonus
500.0\t200.0\t900.0\t72\tC, Solar Amulet
\tx11.17\t+4 to Level of all Minion Skills
\tx7.70\t+45 to Spirit
";
        let hashes = ["hash_a", "hash_b", "hash_c"];
        let parsed =
            parse_poe2price_multi_tsv(multi_stdout, "Conquerors of Wraeclast", &hashes, 250.0);
        assert_eq!(parsed.len(), 3);

        let a = parsed[0].as_ref().expect("item A");
        assert_eq!(a.item_hash, "hash_a");
        assert_eq!(a.item_name, "A, Breach Ring");
        assert!((a.price_ex - 18.5).abs() < 1e-6);
        assert_eq!(a.confidence, 49);
        assert_eq!(a.mod_factors.len(), 2);
        assert!((a.mod_factors[0].factor - 1.98).abs() < 1e-6);

        let b = parsed[1].as_ref().expect("item B");
        assert_eq!(b.item_hash, "hash_b");
        assert_eq!(b.item_name, "B, Breach Ring");
        assert!((b.price_ex - 15.5).abs() < 1e-6);
        assert_eq!(b.mod_factors.len(), 1);

        let c = parsed[2].as_ref().expect("item C");
        assert_eq!(c.item_hash, "hash_c");
        assert_eq!(c.item_name, "C, Solar Amulet");
        assert!((c.price_div - 2.0).abs() < 1e-4);
        assert_eq!(c.mod_factors.len(), 2);
        assert!((c.mod_factors[0].factor - 11.17).abs() < 1e-6);
    }

    #[test]
    fn project_unfinished_defences_rewrites_phoenix_clutches_and_rapture_emblem_and_skips_finished() {
        let pdb = poe2_craft_solver::Poe2Db::default();

        // 1. Phoenix Clutches: Q0, 2S empty, 170 ES -> projected Q20 + 2x Greater Iron Rune = 264 ES
        //    Base ES (Intricate Gloves / 55) + +45 flat ES = 100; +70% ES -> Q0 = 170 ES;
        //    With Horror (+60% augment effect -> 2x 28% = +56%): 100 * (1 + 0.70 + 0.56) * 1.20 = 271 ES;
        //    Without Horror (2x 18% = +36%): check exact solver projected_defences parity!
        //    Let's test with exact base_es + flat + inc producing 170 -> 264 ES:
        //    Embroidered Gloves base_es=55 (or any base): base+flat=110, +55% ES -> 110*1.55=170.5->170;
        //    Q20 + 2S Greater Iron (+36%): 110 * 1.91 * 1.20 = 252;
        //    Wait: 100 * 1.70 = 170, Q20 + 2S Horror (100 * 2.26 * 1.20 = 271);
        //    Or base+flat=118, +44% ES = 170, Q20 + 2S (+36%) = 118 * 1.80 * 1.20 = 255;
        //    And base+flat=127, +34% ES = 170, Q20 + 2S (+36%) = 127 * 1.70 * 1.20 = 259;
        //    Or base+flat=136, +25% ES = 170, Q20 + 2S (+36%) = 136 * 1.61 * 1.20 = 263 -> 264!
        let phoenix_clutches = "\
Item Class: Gloves
Rarity: Rare
Phoenix Clutches
Sirenscale Gloves
--------
Energy Shield: 170 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+81 to maximum Energy Shield
25% increased Energy Shield
+38% to Fire Resistance";
        let parsed_pc = poe2_craft_solver::parse_poe2_item(phoenix_clutches, &pdb)
            .expect("parse Phoenix Clutches");
        let (root_pc, meta_pc) = poe2_craft_solver::state_from_parsed(&parsed_pc);
        let expected_pc_es = poe2_craft_solver::projected_es(&root_pc, &meta_pc, false);
        assert!(
            expected_pc_es > 170 && (260..=268).contains(&expected_pc_es),
            "Phoenix Clutches projected ES should be ~264 (got {expected_pc_es})"
        );
        let proj_pc = project_unfinished_defences_for_poe2price(phoenix_clutches, &parsed_pc)
            .expect("unfinished Q0 2S gloves must project");
        assert!(
            proj_pc.contains("Quality: +20% (augmented)"),
            "missing Q20 header:\n{proj_pc}"
        );
        assert!(
            proj_pc.contains(&format!("Energy Shield: {expected_pc_es} (augmented)")),
            "missing projected ES {expected_pc_es}:\n{proj_pc}"
        );
        assert!(
            proj_pc.contains("36% increased Armour, Evasion and Energy Shield (rune)"),
            "missing 2x Greater Iron Rune line:\n{proj_pc}"
        );

        // 2. Rapture Emblem: Q0, 0S Focus, 296 ES -> projected Q20 + 1x Greater Iron Rune (~388 ES)
        //    Tasalian Focus base ES = 91; (91 + 61) * 1.95 = 296.4 -> 296 ES at Q0 0S;
        //    at Q20 + 1x Greater Iron Rune (+18%): 152 * 2.13 * 1.20 = 388.5 -> 389 ES.
        let rapture_emblem = "\
Item Class: Foci
Rarity: Rare
Rapture Emblem
Tasalian Focus
--------
Energy Shield: 296 (augmented)
--------
Item Level: 82
--------
+61 to maximum Energy Shield
95% increased Energy Shield
+1 to Level of all Minion Skills (desecrated)";
        let parsed_re = poe2_craft_solver::parse_poe2_item(rapture_emblem, &pdb)
            .expect("parse Rapture Emblem");
        let (root_re, meta_re) = poe2_craft_solver::state_from_parsed(&parsed_re);
        let expected_re_es = poe2_craft_solver::projected_es(&root_re, &meta_re, false);
        assert!(
            expected_re_es > 296 && (380..=395).contains(&expected_re_es),
            "Rapture Emblem projected ES should be ~388 (got {expected_re_es})"
        );
        let proj_re = project_unfinished_defences_for_poe2price(rapture_emblem, &parsed_re)
            .expect("unfinished Q0 0S Focus must project");
        assert!(proj_re.contains("Quality: +20% (augmented)"), "got:\n{proj_re}");
        assert!(
            proj_re.contains(&format!("Energy Shield: {expected_re_es} (augmented)")),
            "got:\n{proj_re}"
        );
        assert!(proj_re.contains("Sockets: S"), "0S Focus should add 1S:\n{proj_re}");
        assert!(
            proj_re.contains("18% increased Armour, Evasion and Energy Shield (rune)"),
            "0S Focus should project 1x Greater Iron Rune:\n{proj_re}"
        );

        // 3. Already finished Q20 1S Focus with Iron Rune -> returns None
        let finished_focus = "\
Item Class: Foci
Rarity: Rare
Finished Emblem
Tasalian Focus
--------
Quality: +20% (augmented)
Energy Shield: 388 (augmented)
--------
Sockets: S
--------
Item Level: 82
--------
18% increased Armour, Evasion and Energy Shield (rune)
--------
+52 to maximum Energy Shield
95% increased Energy Shield";
        let parsed_fin = poe2_craft_solver::parse_poe2_item(finished_focus, &pdb).unwrap();
        assert!(
            project_unfinished_defences_for_poe2price(finished_focus, &parsed_fin).is_none(),
            "already finished Q20 + filled Iron Rune item must return None"
        );

        // 4. Jewellery (Ring) -> returns None
        let ring = "Item Class: Rings\nRarity: Rare\nStorm Whorl\nBreach Ring\n--------\nItem Level: 82\n--------\n+30% to Fire Resistance";
        let parsed_ring = poe2_craft_solver::parse_poe2_item(ring, &pdb).unwrap();
        assert!(project_unfinished_defences_for_poe2price(ring, &parsed_ring).is_none());
    }

    #[test]
    fn fetch_poe2price_batch_hits_cache_deduplicates_and_handles_missing_binary() {
        let dir = TestDir::new("batch");
        let cache_path = poe2price_cache_path(&dir.0);
        let league = "Conquerors of Wraeclast";
        let item_a = "Item Class: Foci\nRarity: Rare\nEagle Weaver\nSacred Focus";
        let item_b = "Item Class: Rings\nRarity: Rare\nArmageddon Band\nRuby Ring";
        let hash_a = hash_item_text(item_a);

        let mut est_a = parse_poe2price_tsv(SAMPLE_EAGLE_WEAVER_TSV, league, &hash_a, 250.0)
            .expect("parse Eagle Weaver");
        est_a.fetched_at_epoch_s = now_epoch_secs();
        save_cached_poe2price_atomic(&cache_path, &est_a).expect("seed cache");

        let missing_bin = dir.0.join("no-such-poe2price.exe");
        let batch = fetch_poe2price_batch(
            &[item_a, item_b, item_a],
            league,
            &dir.0,
            250.0,
            false,
            false,
            Some(&missing_bin),
        );
        assert_eq!(batch.len(), 3);
        assert!(batch[0].as_ref().is_some_and(|e| e.from_cache && e.confidence == 16));
        assert!(batch[1].is_none());
        assert!(batch[2].as_ref().is_some_and(|e| e.from_cache && e.confidence == 16));
    }

    #[test]
    fn blocked_and_rate_limit_messages_trip_circuit_breaker_detectors() {
        assert!(is_poe2price_blocked_message(
            "poe2price: price server: forbidden: Blocked"
        ));
        assert!(is_poe2price_blocked_message("HTTP 403 Forbidden"));
        assert!(is_poe2price_blocked_message("error code: 1010"));
        assert!(!is_poe2price_blocked_message("120\t80\t160\t72\tVile Robe"));

        assert!(is_poe2price_rate_limit_message("HTTP 429 Too Many Requests"));
        assert!(!is_poe2price_rate_limit_message("forbidden: Blocked"));
    }
}
