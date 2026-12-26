//! Headless wrapper for `poe2price -m` (PoE Overlay II Price & Per-Mod Multiplier tool)
//! with 20-minute TTL disk cache (`poe2price_cache.json`).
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
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Current schema version for `poe2price_cache.json` and [`Poe2PriceEstimate`].
pub const POE2PRICE_SCHEMA_VERSION: u32 = 1;

/// Default disk-cache TTL in seconds (20 minutes).
pub const POE2PRICE_CACHE_TTL_SECS: u64 = 1200;

/// Default subprocess timeout in seconds (5 seconds).
pub const DEFAULT_POE2PRICE_TIMEOUT_SECS: u64 = 5;

/// Optional environment variable pointing directly to the `poe2price` executable.
pub const ENV_POE2PRICE_BIN: &str = "POE2PRICE_BIN";

/// Maximum cached entries retained in `poe2price_cache.json`.
const MAX_CACHE_ENTRIES: usize = 300;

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

/// On-disk `poe2price_cache.json` envelope (ephemeral 20-minute TTL cache).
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

    // 1) POE2PRICE_BIN env var
    if let Some(raw) = get_env(ENV_POE2PRICE_BIN) {
        let s = raw.to_string_lossy();
        let trimmed = s.trim();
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

/// Look up a cached [`Poe2PriceEstimate`] from `poe2price_cache.json` within `ttl_secs`.
pub fn lookup_cached_poe2price(
    cache_path: &Path,
    item_hash: &str,
    league: &str,
    now_epoch_s: u64,
    ttl_secs: u64,
    ex_per_div: f64,
) -> Option<Poe2PriceEstimate> {
    let raw = fs::read_to_string(cache_path).ok()?;
    let cache: Poe2PriceCacheFile = serde_json::from_str(&raw).ok()?;
    let key = poe2price_cache_key(item_hash, league);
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

/// Atomically save/update a [`Poe2PriceEstimate`] in `poe2price_cache.json`.
pub fn save_cached_poe2price_atomic(
    cache_path: &Path,
    estimate: &Poe2PriceEstimate,
) -> Result<()> {
    let mut cache: Poe2PriceCacheFile = fs::read_to_string(cache_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| Poe2PriceCacheFile {
            schema_version: POE2PRICE_SCHEMA_VERSION,
            entries: HashMap::new(),
        });
    cache.schema_version = POE2PRICE_SCHEMA_VERSION;
    let key = poe2price_cache_key(&estimate.item_hash, &estimate.league);
    cache.entries.insert(key, estimate.clone());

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

    let bytes = serde_json::to_vec_pretty(&cache).context("serialize poe2price_cache.json")?;
    atomic_write_bytes(cache_path, &bytes)
}

/// Spawn `poe2price -m [-l <league>]`, pipe `item_text` to stdin, and read stdout with a clean
/// timeout (`DEFAULT_POE2PRICE_TIMEOUT_SECS`). Returns `None` on timeout or non-zero exit.
fn invoke_poe2price_process(
    bin: &Path,
    item_text: &str,
    league: &str,
    timeout_secs: u64,
) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.arg("-m");
    let lg = league.trim();
    if !lg.is_empty() {
        cmd.args(["-l", lg]);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    let mut stdout = child.stdout.take()?;

    // Write item text and close stdin immediately so poe2price sees EOF
    let input_bytes = item_text.as_bytes().to_vec();
    let _ = std::thread::Builder::new()
        .name("poe2price-stdin".into())
        .spawn(move || {
            let _ = stdin.write_all(&input_bytes);
            let _ = stdin.flush();
        });

    let (tx, rx) = mpsc::channel::<std::io::Result<String>>();
    let _ = std::thread::Builder::new()
        .name("poe2price-stdout".into())
        .spawn(move || {
            let mut buf = String::new();
            let res = stdout.read_to_string(&mut buf).map(|_| buf);
            let _ = tx.send(res);
        });

    let timeout = Duration::from_secs(timeout_secs.clamp(1, 30));
    match rx.recv_timeout(timeout) {
        Ok(Ok(out)) => {
            let status = child.wait().ok()?;
            if status.success() && !out.trim().is_empty() {
                Some(out)
            } else {
                None
            }
        }
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

/// Normalize PoE2 `Ctrl+Alt+C` Catalyst-scaled modifier blocks (`{ ... — NN% Increased }`)
/// into their true in-game catalyzed values before passing to `poe2price.exe`.
///
/// In `Ctrl+Alt+C` advanced tooltips, GGG prints unscaled base rolls on the modifier body line
/// (e.g. `+3 to Level of all Minion Skills` with `— 34% Increased`, or `35(29-36)%` with
/// `— 60% Increased`), whereas `poe2price.exe` strips `{ ... }` headers and reads only the raw
/// numbers — causing it to underprice Q34 `+4 Minion` Amulets as `+3` and Q60 Breach Rings as Q0!
/// Fast-paths with zero allocation (`Cow::Borrowed`) when no `% Increased` header is present.
pub fn normalize_ctrl_alt_c_for_poe2price(item_text: &str) -> std::borrow::Cow<'_, str> {
    if !item_text.to_ascii_lowercase().contains("% increased") {
        return std::borrow::Cow::Borrowed(item_text);
    }
    let mut out = String::with_capacity(item_text.len());
    let mut q_inc: u32 = 0;
    let mut any_scaled = false;
    for (idx, line) in item_text.lines().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let trimmed = line.trim();
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            let low = trimmed.to_ascii_lowercase();
            q_inc = 0;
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
            if q_inc > 0 {
                // Strip the trailing `— NN% Increased` clause from the header so poe2price sees
                // clean standard formatting alongside the scaled body value.
                let mut clean_hdr = line.to_string();
                if let Some(p) = clean_hdr.to_ascii_lowercase().rfind("% increased") {
                    let prefix = &clean_hdr[..p];
                    let cut = prefix
                        .rfind('—')
                        .or_else(|| prefix.rfind('–'))
                        .or_else(|| prefix.rfind(" - "));
                    if let Some(cpos) = cut {
                        let tail = &clean_hdr[p + "% increased".len()..];
                        clean_hdr = format!("{}{}", clean_hdr[..cpos].trim_end(), tail);
                    }
                }
                out.push_str(&clean_hdr);
                any_scaled = true;
            } else {
                out.push_str(line);
            }
        } else if trimmed.is_empty() || trimmed.starts_with("--------") {
            q_inc = 0;
            out.push_str(line);
        } else if q_inc > 0 {
            let mult = 1.0 + (q_inc as f64) * 0.01;
            let scaled = scale_mod_line_for_poe2price(line, mult);
            out.push_str(&scaled);
            any_scaled = true;
        } else {
            out.push_str(line);
        }
    }
    if any_scaled {
        std::borrow::Cow::Owned(out)
    } else {
        std::borrow::Cow::Borrowed(item_text)
    }
}

fn scale_mod_line_for_poe2price(line: &str, mult: f64) -> String {
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut i = 0usize;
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
            if let Ok(v) = num_str.parse::<f64>() {
                let sv = (v * mult).floor() as i64;
                out.push_str(&sv.to_string());
                // Drop any trailing `(lo-hi)` range immediately after the rolled value so
                // poe2price reads the clean catalyzed value directly.
                if i < n
                    && bytes[i] == b'('
                    && let Some(rel_end) = line[i..].find(')')
                {
                    i += rel_end + 1;
                }
            } else {
                out.push_str(num_str);
            }
        } else {
            let ch = line[i..].chars().next().unwrap();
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

    let Some(bin) = resolve_poe2price_binary(bin_override) else {
        return Ok(None);
    };

    let Some(stdout) =
        invoke_poe2price_process(&bin, &normalized, league, DEFAULT_POE2PRICE_TIMEOUT_SECS)
    else {
        return Ok(None);
    };

    let Some(est) = parse_poe2price_tsv(&stdout, league, &item_hash, ex_per_div) else {
        return Ok(None);
    };

    let _ = save_cached_poe2price_atomic(&cache_path, &est);
    Ok(Some(est))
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

        // Save estimate into 20m disk cache
        let mut est = parse_poe2price_tsv(SAMPLE_EAGLE_WEAVER_TSV, league, &item_hash, 250.0)
            .expect("parse sample");
        est.fetched_at_epoch_s = 1_700_000_000;
        save_cached_poe2price_atomic(&cache_path, &est).expect("save cache");

        // Hit 15 minutes later (within 20m TTL) and recomputes div with updated ex_per_div
        let hit = lookup_cached_poe2price(
            &cache_path,
            &item_hash,
            league,
            1_700_000_900,
            POE2PRICE_CACHE_TTL_SECS,
            200.0,
        )
        .expect("expected cache hit within 20m");
        assert!(hit.from_cache);
        assert!((hit.price_div - 5.4035).abs() < 1e-4);

        // Miss 21 minutes later (expired)
        let miss = lookup_cached_poe2price(
            &cache_path,
            &item_hash,
            league,
            1_700_001_260,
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
    fn normalize_ctrl_alt_c_scales_q34_brimstone_torc_and_q60_storm_whorl_for_poe2price() {
        let plain = "Item Class: Amulets\nRarity: Rare\nPlain\nGold Amulet\n--------\n+3 to Level of all Minion Skills";
        assert!(matches!(
            normalize_ctrl_alt_c_for_poe2price(plain),
            std::borrow::Cow::Borrowed(_)
        ));

        let brimstone_q34 = concat!(
            "Item Class: Amulets\nRarity: Rare\nBrimstone Torc\nBloodstone Amulet\n--------\n",
            "Quality (Minion Modifiers): +34% (augmented)\n--------\n",
            "{ Prefix Modifier \"Marchioness'\" (Tier: 2) }\n+45(43-46) to Spirit\n",
            "{ Suffix Modifier \"of the Overseer\" (Tier: 1) — Minion, Gem — 34% Increased }\n",
            "+3 to Level of all Minion Skills\n",
            "{ Desecrated Suffix Modifier \"of Ulaman\" (Tier: 1) — Speed }\n",
            "4(3-6)% increased Skill Speed\n"
        );
        let norm_bt = normalize_ctrl_alt_c_for_poe2price(brimstone_q34);
        assert!(
            norm_bt.contains("+4 to Level of all Minion Skills"),
            "Q34 +3 Minion must scale to +4 for poe2price, got:\n{norm_bt}"
        );
        assert!(
            norm_bt.contains("+45(43-46) to Spirit"),
            "Unscaled Spirit line must stay untouched, got:\n{norm_bt}"
        );
        assert!(
            norm_bt.contains("4(3-6)% increased Skill Speed"),
            "Subsequent unscaled mod must not inherit 34% scaling, got:\n{norm_bt}"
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
            "+33(31-33) to Dexterity\n"
        );
        let norm_sw = normalize_ctrl_alt_c_for_poe2price(storm_q60);
        assert!(norm_sw.contains("Minions deal 27% increased Damage"), "got:\n{norm_sw}");
        assert!(norm_sw.contains("Minions have 56% increased Critical Hit Chance"), "got:\n{norm_sw}");
        assert!(norm_sw.contains("Minions have 32% increased Critical Damage Bonus"), "got:\n{norm_sw}");
        assert!(norm_sw.contains("+33(31-33) to Dexterity"), "got:\n{norm_sw}");
    }
}
