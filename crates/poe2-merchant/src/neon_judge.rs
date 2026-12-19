//! Headless `agy` Gemini Neon Judge (`pcb judge`), 20-minute disk cache,
//! and self-contained recalibration journals (`neon_decisions.jsonl`, `judge_eval.jsonl`).
//!
//! Invariant #9 (Data Outlives Software):
//! - Ephemeral 20-minute TTL verdict cache (`neon_verdict_cache.json`) keyed by `(item_hash, model)`.
//! - Durable, human/LLM-readable append-only decision journal (`neon_decisions.jsonl`) and flagged
//!   eval log (`judge_eval.jsonl`) preserving full item mods, flags, live Trade2 comps, top legal
//!   moves, verdict, model, and latency so Gemini Neon can audit & recalibrate daily in one pass.
//! - Zero UI coupling, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::brief::{BriefCompSummary, BriefItemFlags, CraftBrief};
use crate::paths::{
    judge_eval_path, neon_decisions_path, neon_verdict_cache_path, trades_path_in_league_dir,
};
use crate::sheet::atomic_write_bytes;
use crate::trades::{TradeSide, read_trades};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Default Gemini Neon model for fast interactive judging.
pub const DEFAULT_NEON_MODEL: &str = "gemini-4-neon-low";

/// Ultra-fast Gemini Hydrogen model ID (`~3.3s` warm).
pub const NEON_MODEL_FAST: &str = "gemini-4-hydrogen-low";

/// Fast Low-effort Gemini Neon model ID (`~6s` warm).
pub const NEON_MODEL_LOW: &str = "gemini-4-neon-low";

/// Deeper Medium-effort Gemini Neon model ID.
pub const NEON_MODEL_MEDIUM: &str = "gemini-4-neon-medium";

/// Default verdict cache TTL in seconds (20 minutes).
pub const NEON_CACHE_TTL_SECS: u64 = 1200;

/// Default `agy --print-timeout` duration in seconds (45s covers cold CLI server start).
pub const DEFAULT_NEON_TIMEOUT_SECS: u64 = 45;

/// Recycle a warm `agy --input-format stream-json` worker after this many turns.
pub const WARM_AGY_MAX_TURNS: u32 = 10;

/// Schema version for `neon_verdict_cache.json`, `neon_decisions.jsonl`, and `judge_eval.jsonl`.
pub const NEON_JUDGE_SCHEMA_VERSION: u32 = 1;

/// Maximum entries retained in `neon_verdict_cache.json`.
const MAX_VERDICT_CACHE_ENTRIES: usize = 200;

/// Maximum legal moves recorded in `top_legal_moves` on each decision journal row.
const MAX_LOGGED_LEGAL_MOVES: usize = 5;

/// Strict JSON schema enforced by `agy --json-schema <path>` for [`NeonVerdict`].
pub const NEON_VERDICT_JSON_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "verdict": {
      "type": "string",
      "enum": ["CRAFT", "WHITTLE", "LIST", "VENDOR", "HOLD"]
    },
    "recommended_move": {
      "type": "string"
    },
    "omen": {
      "type": ["string", "null"]
    },
    "currency": {
      "type": ["string", "null"]
    },
    "list_price": {
      "type": "string"
    },
    "target_exit": {
      "type": ["string", "null"]
    },
    "confidence": {
      "type": "string",
      "enum": ["HIGH", "MEDIUM", "LOW"]
    },
    "reason": {
      "type": "string"
    },
    "live_comps_summary": {
      "type": "string"
    }
  },
  "required": [
    "verdict",
    "recommended_move",
    "omen",
    "currency",
    "list_price",
    "target_exit",
    "confidence",
    "reason",
    "live_comps_summary"
  ]
}"#;

/// Strict structured verdict returned by Gemini Neon via `agy`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeonVerdict {
    /// `"CRAFT" | "WHITTLE" | "LIST" | "VENDOR" | "HOLD"`
    #[serde(default)]
    pub verdict: String,
    /// Human-readable recommended action (e.g. `"Sell As-Is"`, `"Vendor"`, `"Omen of Whittling + Perfect Chaos Orb"`).
    #[serde(default)]
    pub recommended_move: String,
    /// Canonical PoE2 Omen name for icon lookup, or `None`.
    #[serde(default)]
    pub omen: Option<String>,
    /// Canonical PoE2 Currency/Essence/Bone name for icon lookup, or `None`.
    #[serde(default)]
    pub currency: Option<String>,
    /// Strictly valid integer PoE2 buyout (e.g. `"25d"`, `"4c"`, `"0c"`).
    #[serde(default)]
    pub list_price: String,
    /// Optional integer buyout after crafting (e.g. `"49d"`).
    #[serde(default)]
    pub target_exit: Option<String>,
    /// `"HIGH" | "MEDIUM" | "LOW"`
    #[serde(default)]
    pub confidence: String,
    /// Crisp 1-sentence justification citing live comps & legality.
    #[serde(default)]
    pub reason: String,
    /// Short summary of As-Is / Outcome live comps cited.
    #[serde(default)]
    pub live_comps_summary: String,
}

impl NeonVerdict {
    /// Canonicalize enum casing, strip blank optionals, and sanitize buyout formatting.
    pub fn normalize(&mut self) {
        self.verdict = match self.verdict.trim().to_ascii_uppercase().as_str() {
            "CRAFT" => "CRAFT".to_string(),
            "WHITTLE" => "WHITTLE".to_string(),
            "LIST" | "SELL" | "STOP" => "LIST".to_string(),
            "VENDOR" | "JUNK" => "VENDOR".to_string(),
            "HOLD" => "HOLD".to_string(),
            other if !other.is_empty() => other.to_string(),
            _ => "LIST".to_string(),
        };
        self.confidence = match self.confidence.trim().to_ascii_uppercase().as_str() {
            "HIGH" => "HIGH".to_string(),
            "MEDIUM" | "MED" => "MEDIUM".to_string(),
            "LOW" => "LOW".to_string(),
            _ => "MEDIUM".to_string(),
        };
        self.recommended_move = self.recommended_move.trim().to_string();
        if self.recommended_move.is_empty() {
            self.recommended_move = match self.verdict.as_str() {
                "VENDOR" => "Vendor".to_string(),
                "HOLD" => "Hold".to_string(),
                _ => "Sell As-Is".to_string(),
            };
        }
        self.omen = normalize_optional_item_name(self.omen.take());
        self.currency = normalize_optional_item_name(self.currency.take());
        self.list_price = normalize_integer_buyout(&self.list_price, self.verdict == "VENDOR");
        self.target_exit = self
            .target_exit
            .take()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null") && !s.eq_ignore_ascii_case("none"))
            .map(|s| normalize_integer_buyout(&s, false));
        self.reason = self.reason.trim().to_string();
        self.live_comps_summary = self.live_comps_summary.trim().to_string();
    }

    pub fn is_craft_action(&self) -> bool {
        matches!(self.verdict.as_str(), "CRAFT" | "WHITTLE")
    }

    pub fn is_vendor(&self) -> bool {
        self.verdict == "VENDOR"
    }
}

fn normalize_optional_item_name(raw: Option<String>) -> Option<String> {
    let s = raw?.trim().to_string();
    if s.is_empty()
        || s.eq_ignore_ascii_case("none")
        || s.eq_ignore_ascii_case("null")
        || s.eq_ignore_ascii_case("n/a")
        || s == "-"
        || s == "—"
    {
        None
    } else {
        Some(s)
    }
}

/// Ensure a PoE2 Trade2 buyout string is a valid integer buyout (`"25d"`, `"4c"`, `"0c"`).
pub fn normalize_integer_buyout(raw: &str, is_vendor: bool) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return if is_vendor {
            "0c".to_string()
        } else {
            "1c".to_string()
        };
    }
    let low = s.to_ascii_lowercase();
    let unit = if low.contains("div") || low.ends_with('d') {
        "d"
    } else if low.contains("ex") {
        "ex"
    } else {
        "c"
    };
    let num_str: String = low
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    if let Ok(val) = num_str.parse::<f64>()
        && val.is_finite()
        && val >= 0.0
    {
        let rounded = val.round() as u64;
        if rounded == 0 && !is_vendor && unit == "d" {
            return "1d".to_string();
        }
        return format!("{rounded}{unit}");
    }
    if is_vendor {
        "0c".to_string()
    } else {
        s.to_string()
    }
}

/// Complete result returned by [`judge_with_neon`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeonJudgeResult {
    pub verdict: NeonVerdict,
    pub model: String,
    pub from_cache: bool,
    pub latency_ms: u64,
    pub judged_at_utc: String,
    pub item_hash: String,
}

/// Options for [`judge_with_neon`].
#[derive(Clone, Debug)]
pub struct NeonJudgeOptions {
    pub league_dir: PathBuf,
    pub model: String,
    pub no_cache: bool,
    pub timeout_secs: u64,
    /// Optional explicit path to `agy` / `agy.exe` (when `Some`, bypasses PATH lookup).
    pub agy_path_override: Option<PathBuf>,
}

impl NeonJudgeOptions {
    pub fn new(league_dir: PathBuf) -> Self {
        Self {
            league_dir,
            model: DEFAULT_NEON_MODEL.to_string(),
            no_cache: false,
            timeout_secs: DEFAULT_NEON_TIMEOUT_SECS,
            agy_path_override: None,
        }
    }
}

/// Cached entry stored inside `neon_verdict_cache.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedNeonVerdict {
    pub verdict: NeonVerdict,
    pub model: String,
    pub item_hash: String,
    pub judged_at_utc: String,
    pub judged_at_epoch_s: u64,
}

/// Ephemeral 20-minute TTL disk cache (`neon_verdict_cache.json`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct NeonVerdictCacheFile {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub entries: HashMap<String, CachedNeonVerdict>,
}

/// Rich, self-contained decision record appended to `neon_decisions.jsonl`
/// so humans and Gemini Neon can audit & recalibrate daily in one pass.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NeonDecisionRecord {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub timestamp_utc: String,
    #[serde(default)]
    pub item_hash: String,
    #[serde(default)]
    pub item_name: String,
    #[serde(default)]
    pub base_type: String,
    #[serde(default)]
    pub slot: String,
    #[serde(default)]
    pub rarity: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub mods: Vec<String>,
    #[serde(default)]
    pub flags: BriefItemFlags,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_as_is_comps: Option<BriefCompSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_outcome_comps: Option<BriefCompSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comps_note: Option<String>,
    #[serde(default)]
    pub chaos_per_div: f64,
    #[serde(default)]
    pub ex_per_div: f64,
    #[serde(default)]
    pub legal_moves_count: usize,
    #[serde(default)]
    pub top_legal_moves: Vec<String>,
    #[serde(default)]
    pub verdict: NeonVerdict,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub latency_ms: u64,
}

/// Rich, self-contained flagged evaluation record appended to `judge_eval.jsonl`
/// for daily recalibration when the user flags a verdict (`👎 Flag`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JudgeEvalRecord {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub timestamp_utc: String,
    #[serde(default)]
    pub item_hash: String,
    #[serde(default)]
    pub item_name: String,
    #[serde(default)]
    pub base_type: String,
    #[serde(default)]
    pub slot: String,
    #[serde(default)]
    pub rarity: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub mods: Vec<String>,
    #[serde(default)]
    pub flags: BriefItemFlags,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_as_is_comps: Option<BriefCompSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_outcome_comps: Option<BriefCompSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comps_note: Option<String>,
    #[serde(default)]
    pub chaos_per_div: f64,
    #[serde(default)]
    pub ex_per_div: f64,
    #[serde(default)]
    pub legal_moves_count: usize,
    #[serde(default)]
    pub top_legal_moves: Vec<String>,
    #[serde(default)]
    pub verdict: NeonVerdict,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub latency_ms: u64,
    #[serde(default)]
    pub user_note: String,
    #[serde(default)]
    pub raw_item_text: String,
    #[serde(default)]
    pub brief_prompt: String,
}

fn default_schema_version() -> u32 {
    NEON_JUDGE_SCHEMA_VERSION
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Cache key combining canonical item hash and model ID.
pub fn verdict_cache_key(item_hash: &str, model: &str) -> String {
    format!("{}:{}", item_hash.trim(), model.trim())
}

/// Resolve the `agy` / `agy.exe` CLI binary path cleanly without panicking.
///
/// When `override_path` is `Some`, ONLY that exact path is checked (no fallback),
/// allowing deterministic offline/missing-binary testing.
pub fn resolve_agy_binary(override_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = override_path {
        return p.is_file().then(|| p.to_path_buf());
    }

    // 1) Check PATH
    let bin_names: &[&str] = if cfg!(windows) {
        &["agy.exe", "agy.EXE", "agy.cmd", "agy"]
    } else {
        &["agy"]
    };
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in bin_names {
                let cand = dir.join(name);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }

    // 2) Windows fallback locations (%LOCALAPPDATA%\antigravity\bin\agy.exe + WinGet Packages)
    #[cfg(windows)]
    if let Some(local_app) = std::env::var_os("LOCALAPPDATA") {
        let base = PathBuf::from(local_app);
        let direct = base.join("antigravity").join("bin").join("agy.exe");
        if direct.is_file() {
            return Some(direct);
        }
        let winget_pkgs = base.join("Microsoft").join("WinGet").join("Packages");
        if let Ok(entries) = fs::read_dir(&winget_pkgs) {
            for entry in entries.flatten() {
                let fname = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if fname.starts_with("google.antigravitycli") {
                    for name in ["agy.exe", "agy.EXE"] {
                        let cand = entry.path().join(name);
                        if cand.is_file() {
                            return Some(cand);
                        }
                    }
                }
            }
        }
    }

    None
}

/// Look up a cached [`NeonJudgeResult`] from `neon_verdict_cache.json` within `ttl_secs`.
pub fn lookup_cached_neon_verdict(
    cache_path: &Path,
    item_hash: &str,
    model: &str,
    now_epoch_s: u64,
    ttl_secs: u64,
) -> Option<NeonJudgeResult> {
    let raw = fs::read_to_string(cache_path).ok()?;
    let cache: NeonVerdictCacheFile = serde_json::from_str(&raw).ok()?;
    let key = verdict_cache_key(item_hash, model);
    let entry = cache.entries.get(&key)?;
    if now_epoch_s.saturating_sub(entry.judged_at_epoch_s) <= ttl_secs {
        Some(NeonJudgeResult {
            verdict: entry.verdict.clone(),
            model: entry.model.clone(),
            from_cache: true,
            latency_ms: 0,
            judged_at_utc: entry.judged_at_utc.clone(),
            item_hash: entry.item_hash.clone(),
        })
    } else {
        None
    }
}

/// Atomically persist a fresh verdict into `neon_verdict_cache.json`.
pub fn save_cached_neon_verdict_atomic(
    cache_path: &Path,
    result: &NeonJudgeResult,
    now_epoch_s: u64,
) -> Result<()> {
    let mut cache: NeonVerdictCacheFile = fs::read_to_string(cache_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| NeonVerdictCacheFile {
            schema_version: NEON_JUDGE_SCHEMA_VERSION,
            entries: HashMap::new(),
        });
    cache.schema_version = NEON_JUDGE_SCHEMA_VERSION;
    let key = verdict_cache_key(&result.item_hash, &result.model);
    cache.entries.insert(
        key,
        CachedNeonVerdict {
            verdict: result.verdict.clone(),
            model: result.model.clone(),
            item_hash: result.item_hash.clone(),
            judged_at_utc: result.judged_at_utc.clone(),
            judged_at_epoch_s: now_epoch_s,
        },
    );

    if cache.entries.len() > MAX_VERDICT_CACHE_ENTRIES {
        let mut by_age: Vec<(String, u64)> = cache
            .entries
            .iter()
            .map(|(k, v)| (k.clone(), v.judged_at_epoch_s))
            .collect();
        by_age.sort_by_key(|&(_, ts)| ts);
        let drop_n = cache.entries.len().saturating_sub(MAX_VERDICT_CACHE_ENTRIES);
        for (k, _) in by_age.into_iter().take(drop_n) {
            cache.entries.remove(&k);
        }
    }

    let bytes = serde_json::to_vec_pretty(&cache).context("serialize neon_verdict_cache.json")?;
    atomic_write_bytes(cache_path, &bytes)
}

/// Parse a [`NeonVerdict`] from either:
/// 1. `agy --output-format json --json-schema ...` envelope (`structured_output` or `response`), OR
/// 2. Direct raw JSON matching [`NeonVerdict`].
pub fn parse_agy_verdict_output(raw_stdout: &str) -> Result<NeonVerdict> {
    let trimmed = raw_stdout.trim();
    if trimmed.is_empty() {
        bail!("agy returned empty stdout");
    }

    // Try parsing the full stdout as a JSON Value (handles both agy envelope and raw NeonVerdict)
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        // Check agy error status if present
        if let Some(status) = val.get("status").and_then(|s| s.as_str())
            && !status.eq_ignore_ascii_case("SUCCESS")
            && val.get("structured_output").is_none()
        {
            let err_msg = val
                .get("error")
                .or_else(|| val.get("message"))
                .and_then(|v| v.as_str())
                .unwrap_or("unknown error");
            bail!("agy returned status={status}: {err_msg}");
        }

        // 1) Preferred path: agy `structured_output` object
        if let Some(so) = val.get("structured_output")
            && !so.is_null()
        {
            let mut v: NeonVerdict = serde_json::from_value(so.clone())
                .context("deserialize NeonVerdict from agy structured_output")?;
            v.normalize();
            return Ok(v);
        }

        // 2) Direct raw NeonVerdict JSON
        if val.get("verdict").is_some() && val.get("list_price").is_some() {
            let mut v: NeonVerdict =
                serde_json::from_value(val).context("deserialize direct NeonVerdict JSON")?;
            v.normalize();
            return Ok(v);
        }

        // 3) Fallback: extract JSON object from `response` string
        if let Some(resp_str) = val.get("response").and_then(|r| r.as_str())
            && let Some(mut v) = extract_verdict_from_text(resp_str)
        {
            v.normalize();
            return Ok(v);
        }
    }

    // 4) Last resort: scan raw stdout for embedded JSON object (e.g. noisy log prefix lines)
    if let Some(mut v) = extract_verdict_from_text(trimmed) {
        v.normalize();
        return Ok(v);
    }

    let preview: String = trimmed.chars().take(240).collect();
    bail!("Could not parse NeonVerdict from agy output: {preview}")
}

fn extract_verdict_from_text(text: &str) -> Option<NeonVerdict> {
    // Try each `{ ... }` candidate from the end backwards (final JSON object is usually the structured one)
    let bytes = text.as_bytes();
    let mut ends: Vec<usize> = Vec::new();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'}' {
            ends.push(i);
        }
    }
    for &end in ends.iter().rev() {
        for (start, &b) in bytes[..=end].iter().enumerate() {
            if b == b'{'
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text[start..=end])
            {
                if let Some(so) = val.get("structured_output")
                    && !so.is_null()
                    && let Ok(v) = serde_json::from_value::<NeonVerdict>(so.clone())
                {
                    return Some(v);
                }
                if val.get("verdict").is_some()
                    && val.get("recommended_move").is_some()
                    && let Ok(v) = serde_json::from_value::<NeonVerdict>(val)
                {
                    return Some(v);
                }
            }
        }
    }
    None
}

/// Build the complete judge prompt piped via stdin into `agy`.
pub fn build_neon_judge_prompt(brief: &CraftBrief) -> String {
    let mut out = String::with_capacity(3072);
    out.push_str(
        "You are the PoE2 1.0 (Conquerors of Wraeclast) Crafting & Pricing Judge.\n\
DO NOT call any tools, read files, or run commands. Everything you need is in the Craft Brief below.\n\
Return ONLY a single raw JSON object with NO markdown fences, NO commentary, and NO extra text, matching these exact keys:\n\
{\"verdict\":\"CRAFT\"|\"WHITTLE\"|\"LIST\"|\"VENDOR\"|\"HOLD\",\"recommended_move\":\"...\",\"omen\":null|\"...\",\"currency\":null|\"...\",\"list_price\":\"25d\"|\"4c\"|\"0c\",\"target_exit\":null|\"49d\",\"confidence\":\"HIGH\"|\"MEDIUM\"|\"LOW\",\"reason\":\"1 crisp sentence citing live comps and legality\",\"live_comps_summary\":\"short summary of As-Is / Outcome comps\"}\n\
HARD RULES:\n\
1. NEVER recommend any blocked/illegal move from BLOCKED / ILLEGAL.\n\
2. Only pick a move from LEGAL MOVES (or Sell As-Is / Vendor / Hold).\n\
3. `omen` and `currency` MUST be canonical PoE2 item names for icon lookup (e.g. \"Omen of Whittling\", \"Perfect Chaos Orb\", \"Perfect Essence of Haste\", \"Divine Orb\", \"Chaos Orb\") or null.\n\
4. `list_price` and `target_exit` MUST be strictly valid integer PoE2 buyouts (e.g. \"25d\", \"4c\", \"0c\" — never decimals like \"1.5d\").\n\
5. Ground pricing strictly in LIVE TRADE2 COMPS + finishing cost + recent sales + active slot lessons + playbook traps.\n\
6. If expected craft profit after orb/omen cost and risk does not clearly beat selling as-is, choose LIST (or VENDOR if < 2c).\n\n",
    );
    out.push_str(&brief.to_compact_prompt());
    out
}

/// Returns `true` when `brief` suffered a Trade2 HTTP 429 rate-limit failure (`as_is_comps` is
/// `None` and `comps_note` mentions `429`), so callers know NOT to cache the degraded verdict.
pub fn is_429_degraded_brief(brief: &CraftBrief) -> bool {
    brief.as_is_comps.is_none()
        && brief
            .comps_note
            .as_deref()
            .is_some_and(|n| n.contains("429"))
}

/// Parse one NDJSON `result` line emitted by `agy --input-format stream-json --output-format stream-json`.
/// Returns `Ok(Some(verdict))` on a terminal `result` event, `Ok(None)` on intermediate events
/// (`init`, `step_update`, etc.), or `Err(...)` if the terminal `result` indicates failure/unparseable output.
pub fn parse_stream_json_line(line: &str) -> Result<Option<NeonVerdict>> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return Ok(None);
    };
    if val.get("event").and_then(|e| e.as_str()) != Some("result") {
        return Ok(None);
    }
    let res_obj = val.get("result").unwrap_or(&val);
    let serialized = serde_json::to_string(res_obj).context("serialize stream-json result")?;
    parse_agy_verdict_output(&serialized).map(Some)
}

/// Persistent warm `agy --print= --input-format stream-json --output-format stream-json` process
/// for low-latency interactive judging in the desktop daemon (`~6s` Neon-Low / `~3.3s` Hydrogen-Low).
///
/// Automatically recycles cleanly every [`WARM_AGY_MAX_TURNS`] turns, on model change, or on any error.
pub struct WarmAgySession {
    model: String,
    turns: u32,
    child: Child,
    stdin: ChildStdin,
    lines_rx: mpsc::Receiver<std::io::Result<String>>,
}

impl WarmAgySession {
    /// Spawn a new persistent warm `agy` stream-json process pinned to `model` in `temp_dir()`.
    pub fn spawn(agy_bin: &Path, model: &str) -> Result<Self> {
        let mut cmd = Command::new(agy_bin);
        cmd.current_dir(std::env::temp_dir())
            .args([
                "--print=",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--disable-slash-commands",
                "--model",
                model,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn warm agy binary {}", agy_bin.display()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("warm agy child missing stdin pipe"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("warm agy child missing stdout pipe"))?;

        let (tx, rx) = mpsc::channel::<std::io::Result<String>>();
        let _ = std::thread::Builder::new()
            .name("poe2-agy-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            if tx.send(Ok(line)).is_err() {
                                break;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            break;
                        }
                    }
                }
            });

        Ok(Self {
            model: model.to_string(),
            turns: 0,
            child,
            stdin,
            lines_rx: rx,
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn should_recycle(&self, target_model: &str) -> bool {
        self.model != target_model || self.turns >= WARM_AGY_MAX_TURNS
    }

    /// Send one prompt turn as NDJSON and wait up to `timeout_secs` for the `result` event.
    pub fn judge_prompt(&mut self, prompt: &str, timeout_secs: u64) -> Result<NeonVerdict> {
        let payload = serde_json::json!({
            "event": "user",
            "message": { "content": prompt }
        });
        let line = serde_json::to_string(&payload).context("serialize stream-json user event")?;
        writeln!(self.stdin, "{line}").context("write prompt to warm agy stdin")?;
        self.stdin.flush().context("flush warm agy stdin")?;

        let deadline = Instant::now() + Duration::from_secs(timeout_secs.clamp(5, 180));
        loop {
            let now = Instant::now();
            if now >= deadline {
                bail!("warm agy timed out after {timeout_secs}s");
            }
            let rem = deadline.saturating_duration_since(now);
            match self.lines_rx.recv_timeout(rem) {
                Ok(Ok(raw_line)) => {
                    if let Some(verdict) = parse_stream_json_line(&raw_line)? {
                        self.turns = self.turns.saturating_add(1);
                        return Ok(verdict);
                    }
                }
                Ok(Err(e)) => bail!("warm agy stdout read error: {e}"),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    bail!("warm agy timed out after {timeout_secs}s")
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("warm agy process exited before returning a result")
                }
            }
        }
    }
}

impl Drop for WarmAgySession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn build_decision_record(
    brief: &CraftBrief,
    verdict: &NeonVerdict,
    model: &str,
    latency_ms: u64,
    timestamp_utc: String,
) -> NeonDecisionRecord {
    let cpd = if brief.chaos_per_div > 0.0 {
        brief.chaos_per_div
    } else {
        22.5
    };
    let mods = brief.item.mods.iter().map(|m| m.compact_label()).collect();
    let top_legal_moves = brief
        .legal_moves
        .iter()
        .take(MAX_LOGGED_LEGAL_MOVES)
        .map(|m| {
            let cost_str = if m.step_cost_d <= 1e-6 {
                "0c".to_string()
            } else if m.step_cost_d < 0.85 {
                format!("{:.0}c", m.step_cost_d * cpd)
            } else {
                format!("{:.2}d", m.step_cost_d)
            };
            format!("{} ({cost_str})", m.name)
        })
        .collect();

    NeonDecisionRecord {
        schema_version: NEON_JUDGE_SCHEMA_VERSION,
        timestamp_utc,
        item_hash: brief.item_hash.clone(),
        item_name: brief.item.name.clone(),
        base_type: brief.item.base_type.clone(),
        slot: brief.item.slot_key.clone(),
        rarity: brief.item.rarity.clone(),
        ilvl: brief.item.ilvl,
        mods,
        flags: brief.item.flags.clone(),
        live_as_is_comps: brief.as_is_comps.clone(),
        live_outcome_comps: brief.outcome_comps.clone(),
        comps_note: brief.comps_note.clone(),
        chaos_per_div: cpd,
        ex_per_div: if brief.ex_per_div > 0.0 {
            brief.ex_per_div
        } else {
            250.0
        },
        legal_moves_count: brief.legal_moves.len(),
        top_legal_moves,
        verdict: verdict.clone(),
        model: model.to_string(),
        latency_ms,
    }
}

/// Append a rich [`NeonDecisionRecord`] line to `neon_decisions.jsonl`.
pub fn append_neon_decision(league_dir: &Path, record: &NeonDecisionRecord) -> Result<()> {
    let path = neon_decisions_path(league_dir);
    append_jsonl_line(&path, record)
}

/// Append a rich flagged evaluation case to `judge_eval.jsonl` for Mike's daily recalibration loop.
pub fn append_judge_eval_case(
    league_dir: &Path,
    item_text: &str,
    brief: &CraftBrief,
    verdict: &NeonVerdict,
    model: &str,
    latency_ms: u64,
    user_note: &str,
) -> Result<()> {
    let now_utc = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let dec = build_decision_record(brief, verdict, model, latency_ms, now_utc.clone());
    let eval_rec = JudgeEvalRecord {
        schema_version: NEON_JUDGE_SCHEMA_VERSION,
        timestamp_utc: now_utc,
        item_hash: dec.item_hash,
        item_name: dec.item_name,
        base_type: dec.base_type,
        slot: dec.slot,
        rarity: dec.rarity,
        ilvl: dec.ilvl,
        mods: dec.mods,
        flags: dec.flags,
        live_as_is_comps: dec.live_as_is_comps,
        live_outcome_comps: dec.live_outcome_comps,
        comps_note: dec.comps_note,
        chaos_per_div: dec.chaos_per_div,
        ex_per_div: dec.ex_per_div,
        legal_moves_count: dec.legal_moves_count,
        top_legal_moves: dec.top_legal_moves,
        verdict: dec.verdict,
        model: dec.model,
        latency_ms: dec.latency_ms,
        user_note: user_note.trim().to_string(),
        raw_item_text: item_text.trim().to_string(),
        brief_prompt: brief.to_compact_prompt(),
    };
    let path = judge_eval_path(league_dir);
    append_jsonl_line(&path, &eval_rec)
}

fn append_jsonl_line<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("create directory {}", parent.display()))?;
    }
    let line = serde_json::to_string(value).context("serialize JSONL record")?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    writeln!(file, "{line}")?;
    file.flush()?;
    Ok(())
}

/// Read up to `limit` most recent [`NeonDecisionRecord`] entries from `neon_decisions.jsonl` (newest-first).
pub fn read_recent_neon_decisions(league_dir: &Path, limit: usize) -> Vec<NeonDecisionRecord> {
    read_jsonl_tail(&neon_decisions_path(league_dir), limit)
}

/// Read up to `limit` most recent [`JudgeEvalRecord`] entries from `judge_eval.jsonl` (newest-first).
pub fn read_recent_judge_evals(league_dir: &Path, limit: usize) -> Vec<JudgeEvalRecord> {
    read_jsonl_tail(&judge_eval_path(league_dir), limit)
}

fn read_jsonl_tail<T: for<'de> Deserialize<'de>>(path: &Path, limit: usize) -> Vec<T> {
    if limit == 0 {
        return Vec::new();
    }
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    let reader = BufReader::new(file);
    let mut items: Vec<T> = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<T>(trimmed) {
            items.push(rec);
        }
    }
    items.reverse();
    items.truncate(limit);
    items
}

/// Invoke `agy` Gemini Neon on a deterministic [`CraftBrief`], with 20-minute disk caching
/// (`neon_verdict_cache.json`) and durable decision journaling (`neon_decisions.jsonl`).
pub fn judge_with_neon(
    brief: &CraftBrief,
    opts: &NeonJudgeOptions,
) -> Result<NeonJudgeResult> {
    let model = if opts.model.trim().is_empty() {
        DEFAULT_NEON_MODEL
    } else {
        opts.model.trim()
    };
    let cache_path = neon_verdict_cache_path(&opts.league_dir);
    let now_s = now_epoch_secs();

    if !opts.no_cache
        && let Some(hit) = lookup_cached_neon_verdict(
            &cache_path,
            &brief.item_hash,
            model,
            now_s,
            NEON_CACHE_TTL_SECS,
        )
    {
        return Ok(hit);
    }

    let Some(agy_bin) = resolve_agy_binary(opts.agy_path_override.as_deref()) else {
        bail!(
            "agy CLI not found on PATH or %LOCALAPPDATA%\\antigravity\\bin\\agy.exe — install Antigravity CLI to enable Neon Judge"
        );
    };

    let prompt = build_neon_judge_prompt(brief);
    let timeout_arg = format!("{}s", opts.timeout_secs.clamp(5, 180));

    // Drop `--json-schema` (forces extra tool-call turn costing +7s) and run in `temp_dir()` so
    // `agy` does not scan workspace `AGENTS.md` files on every one-shot call.
    let t0 = Instant::now();
    let mut cmd = Command::new(&agy_bin);
    cmd.current_dir(std::env::temp_dir())
        .args([
            "--model",
            model,
            "--output-format",
            "json",
            "--disable-slash-commands",
            "--print-timeout",
            &timeout_arg,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn agy binary {}", agy_bin.display()))?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
        let _ = stdin.flush();
    }

    let output = child
        .wait_with_output()
        .context("failed while waiting for agy Gemini Neon response")?;
    let latency_ms = t0.elapsed().as_millis() as u64;

    let stdout_str = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr_str = String::from_utf8_lossy(&output.stderr).into_owned();

    if !output.status.success() && stdout_str.trim().is_empty() {
        let err_snip: String = stderr_str.trim().chars().take(240).collect();
        bail!(
            "agy exited with {}: {}",
            output.status,
            if err_snip.is_empty() {
                "no error output"
            } else {
                &err_snip
            }
        );
    }

    let verdict = parse_agy_verdict_output(&stdout_str).with_context(|| {
        let err_snip: String = stderr_str.trim().chars().take(180).collect();
        if err_snip.is_empty() {
            format!("agy exit={} with unparseable output", output.status)
        } else {
            format!("agy exit={} stderr={err_snip}", output.status)
        }
    })?;

    finalize_judge_result(brief, opts, &cache_path, model, verdict, latency_ms)
}

/// Judge a [`CraftBrief`] using a reusable persistent [`WarmAgySession`] (`~6s` Neon-Low / `~3.3s`
/// Hydrogen-Low), recycling cleanly every [`WARM_AGY_MAX_TURNS`] turns or on model change, and
/// falling back seamlessly to one-shot [`judge_with_neon`] if stream-json ever errors.
pub fn judge_with_neon_warm(
    session: &mut Option<WarmAgySession>,
    brief: &CraftBrief,
    opts: &NeonJudgeOptions,
) -> Result<NeonJudgeResult> {
    let model = if opts.model.trim().is_empty() {
        DEFAULT_NEON_MODEL
    } else {
        opts.model.trim()
    };
    let cache_path = neon_verdict_cache_path(&opts.league_dir);
    let now_s = now_epoch_secs();

    if !opts.no_cache
        && let Some(hit) = lookup_cached_neon_verdict(
            &cache_path,
            &brief.item_hash,
            model,
            now_s,
            NEON_CACHE_TTL_SECS,
        )
    {
        return Ok(hit);
    }

    let Some(agy_bin) = resolve_agy_binary(opts.agy_path_override.as_deref()) else {
        bail!(
            "agy CLI not found on PATH or %LOCALAPPDATA%\\antigravity\\bin\\agy.exe — install Antigravity CLI to enable Neon Judge"
        );
    };

    if session.as_ref().is_some_and(|s| s.should_recycle(model)) {
        *session = None;
    }
    if session.is_none()
        && let Ok(fresh) = WarmAgySession::spawn(&agy_bin, model)
    {
        *session = Some(fresh);
    }

    let prompt = build_neon_judge_prompt(brief);
    if let Some(sess) = session.as_mut() {
        let t0 = Instant::now();
        match sess.judge_prompt(&prompt, opts.timeout_secs) {
            Ok(verdict) => {
                let latency_ms = t0.elapsed().as_millis() as u64;
                if sess.should_recycle(model) {
                    *session = None;
                }
                return finalize_judge_result(brief, opts, &cache_path, model, verdict, latency_ms);
            }
            Err(_) => {
                // Tear down broken warm session and fall back cleanly to one-shot agy
                *session = None;
            }
        }
    }

    judge_with_neon(brief, opts)
}

fn finalize_judge_result(
    brief: &CraftBrief,
    opts: &NeonJudgeOptions,
    cache_path: &Path,
    model: &str,
    verdict: NeonVerdict,
    latency_ms: u64,
) -> Result<NeonJudgeResult> {
    let now_utc = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let result = NeonJudgeResult {
        verdict: verdict.clone(),
        model: model.to_string(),
        from_cache: false,
        latency_ms,
        judged_at_utc: now_utc.clone(),
        item_hash: brief.item_hash.clone(),
    };

    // NEVER cache a 429-degraded verdict for 20 minutes!
    if !is_429_degraded_brief(brief) {
        let _ = save_cached_neon_verdict_atomic(cache_path, &result, now_epoch_secs());
    }
    let dec = build_decision_record(brief, &verdict, model, latency_ms, now_utc);
    let _ = append_neon_decision(&opts.league_dir, &dec);

    Ok(result)
}

/// Format a Divine amount cleanly for recalibration digests, including Exalted equivalents for
/// tiny sub-1c floors (e.g. `0.1c (1ex)` instead of `0.00d`).
pub fn fmt_digest_cost(val_d: f64, cpd: f64, epd: f64) -> String {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 { cpd } else { 22.5 };
    let eff_epd = if epd.is_finite() && epd > 0.0 { epd } else { 250.0 };
    if !val_d.is_finite() || val_d <= 1e-6 {
        return "0c".to_string();
    }
    if val_d < 0.85 {
        let c = val_d * eff_cpd;
        if c < 1.0 {
            let ex = (val_d * eff_epd).round().max(1.0) as u64;
            format!("{c:.1}c ({ex}ex)")
        } else if c < 10.0 {
            format!("{c:.1}c")
        } else {
            format!("{c:.0}c")
        }
    } else {
        format!("{val_d:.2}d")
    }
}

/// Format a crisp, self-contained daily recalibration digest combining recent
/// `neon_decisions.jsonl`, flagged `judge_eval.jsonl` cases, and recent `trades.jsonl` sales
/// so Gemini Neon can audit & reason through the last 24h in a single call.
pub fn format_recalibration_digest(league_dir: &Path, limit: usize) -> String {
    let eff_limit = limit.clamp(1, 200);
    let decisions = read_recent_neon_decisions(league_dir, eff_limit);
    let evals = read_recent_judge_evals(league_dir, eff_limit);
    let mut sales = read_trades(&trades_path_in_league_dir(league_dir));
    sales.retain(|t| t.side == TradeSide::Sell);
    sales.sort_by(|a, b| b.ts_utc.cmp(&a.ts_utc));
    sales.truncate(eff_limit.min(20));

    let mut out = String::with_capacity(4096);
    let _ = writeln!(
        out,
        "=== Neon Judge Recalibration Digest (limit={eff_limit}) ==="
    );
    let _ = writeln!(
        out,
        "Dir: {} | Decisions: {} | Flagged Evals: {} | Recent Sales: {}",
        league_dir.display(),
        decisions.len(),
        evals.len(),
        sales.len()
    );

    // 1. Flagged eval cases first (highest signal for recalibration)
    let _ = writeln!(out);
    let _ = writeln!(out, "--- FLAGGED EVAL CASES (judge_eval.jsonl: {}) ---", evals.len());
    if evals.is_empty() {
        let _ = writeln!(out, "  (none)");
    } else {
        for (i, e) in evals.iter().enumerate() {
            let title = if e.item_name.is_empty() {
                e.base_type.clone()
            } else {
                format!("{} ({})", e.item_name, e.base_type)
            };
            let _ = writeln!(
                out,
                "  #{:<2} {} | {} | {} i{} | {} -> {} [{}] ({}, {}ms)",
                i + 1,
                e.timestamp_utc,
                title,
                e.slot,
                e.ilvl,
                e.verdict.verdict,
                e.verdict.recommended_move,
                e.verdict.list_price,
                e.model,
                e.latency_ms
            );
            let _ = writeln!(
                out,
                "      Flags: crafted={} (cap {}) frac={} desec={} corr={}",
                e.flags.crafted,
                e.flags.crafted_mod_cap,
                e.flags.fractured,
                e.flags.desecrated,
                e.flags.corrupted
            );
            if !e.mods.is_empty() {
                let _ = writeln!(out, "      Mods:  {}", e.mods.join(" | "));
            }
            if let Some(ref c) = e.live_as_is_comps {
                let _ = writeln!(
                    out,
                    "      Comps: n={} floor={:?}d med={:?}d | {}",
                    c.total_matches,
                    c.floor_div,
                    c.median_div,
                    c.query_summary.join(", ")
                );
            }
            let _ = writeln!(out, "      Reason: {}", e.verdict.reason);
            if !e.user_note.is_empty() {
                let _ = writeln!(out, "      USER FLAG NOTE: {}", e.user_note);
            }
        }
    }

    // 2. Recent Neon decisions
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "--- RECENT NEON DECISIONS (neon_decisions.jsonl: {}) ---",
        decisions.len()
    );
    if decisions.is_empty() {
        let _ = writeln!(out, "  (none)");
    } else {
        for (i, d) in decisions.iter().enumerate() {
            let title = if d.item_name.is_empty() {
                d.base_type.clone()
            } else {
                format!("{} ({})", d.item_name, d.base_type)
            };
            let exit_part = d
                .verdict
                .target_exit
                .as_deref()
                .map(|x| format!(" -> exit {x}"))
                .unwrap_or_default();
            let comps_part = d
                .live_as_is_comps
                .as_ref()
                .map(|c| {
                    let fl = c
                        .floor_div
                        .map(|f| fmt_digest_cost(f, d.chaos_per_div, d.ex_per_div))
                        .unwrap_or_else(|| "—".into());
                    let stale_tag = if c.stale { " [stale]" } else { "" };
                    format!("comps n={} floor={fl}{stale_tag}", c.total_matches)
                })
                .unwrap_or_else(|| match d.comps_note.as_deref() {
                    Some(n) if n.contains("429") => "429 cooldown".into(),
                    Some(n) if n.to_ascii_lowercase().contains("offline") => "offline".into(),
                    _ => "no live comps".into(),
                });
            let _ = writeln!(
                out,
                "  #{:<2} {} | {} [{} i{}] | {} {} ({}{exit_part}) | {} | {}ms",
                i + 1,
                d.timestamp_utc,
                title,
                d.slot,
                d.ilvl,
                d.verdict.verdict,
                d.verdict.recommended_move,
                d.verdict.list_price,
                comps_part,
                d.latency_ms
            );
            if !d.mods.is_empty() {
                let _ = writeln!(out, "      Mods:   {}", d.mods.join(" | "));
            }
            let _ = writeln!(out, "      Reason: {}", d.verdict.reason);
            if !d.top_legal_moves.is_empty() {
                let _ = writeln!(
                    out,
                    "      Legal ({}): {}",
                    d.legal_moves_count,
                    d.top_legal_moves.join(", ")
                );
            }
        }
    }

    // 3. Recent realized sales from trades.jsonl
    let _ = writeln!(out);
    let _ = writeln!(out, "--- RECENT REALIZED SALES (trades.jsonl: {}) ---", sales.len());
    if sales.is_empty() {
        let _ = writeln!(out, "  (none)");
    } else {
        for s in &sales {
            let date = s.ts_utc.get(..19).unwrap_or(&s.ts_utc);
            let _ = writeln!(
                out,
                "  - {} | {} | {:.1} {} ({:.2}d)",
                date, s.item_name, s.price_amount, s.price_currency, s.div_value
            );
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brief::{CraftBriefOptions, build_craft_brief};
    use poe2_craft_solver::CraftSolverEngine;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEON_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(label: &str) -> Self {
            let n = NEON_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "poe2-neon-test-{label}-{}-{n}",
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

    const SAMPLE_RAW_VERDICT: &str = r#"{
        "verdict": "list",
        "recommended_move": "Sell As-Is",
        "omen": null,
        "currency": "Divine Orb",
        "list_price": "15c",
        "target_exit": null,
        "confidence": "high",
        "reason": "Fractured mana blocks Forgemarks and live comps sit at 15c.",
        "live_comps_summary": "As-Is: 8 listings, floor 15c, median 20c."
    }"#;

    const SAMPLE_AGY_ENVELOPE: &str = r#"{
        "conversation_id": "abc-123",
        "status": "SUCCESS",
        "response": "ignored prose",
        "duration_seconds": 3.4,
        "num_turns": 2,
        "structured_output": {
            "verdict": "WHITTLE",
            "recommended_move": "Omen of Whittling + Perfect Chaos Orb",
            "omen": "Omen of Whittling",
            "currency": "Perfect Chaos Orb",
            "list_price": "12d",
            "target_exit": "35d",
            "confidence": "MEDIUM",
            "reason": "Low-ilvl dead suffix is cleanly targeted by Whittling for +20d upside.",
            "live_comps_summary": "As-Is: 12d floor (n=4); Post-craft: 35d floor (n=6)."
        }
    }"#;

    #[test]
    fn parses_both_raw_verdict_and_agy_json_envelope() {
        let raw_v = parse_agy_verdict_output(SAMPLE_RAW_VERDICT).expect("parse raw");
        assert_eq!(raw_v.verdict, "LIST");
        assert_eq!(raw_v.confidence, "HIGH");
        assert_eq!(raw_v.omen, None);
        assert_eq!(raw_v.currency.as_deref(), Some("Divine Orb"));
        assert_eq!(raw_v.list_price, "15c");
        assert_eq!(raw_v.target_exit, None);

        let env_v = parse_agy_verdict_output(SAMPLE_AGY_ENVELOPE).expect("parse agy envelope");
        assert_eq!(env_v.verdict, "WHITTLE");
        assert_eq!(env_v.omen.as_deref(), Some("Omen of Whittling"));
        assert_eq!(env_v.currency.as_deref(), Some("Perfect Chaos Orb"));
        assert_eq!(env_v.list_price, "12d");
        assert_eq!(env_v.target_exit.as_deref(), Some("35d"));
        assert_eq!(env_v.confidence, "MEDIUM");
    }

    #[test]
    fn verdict_cache_hits_within_ttl_and_expires_after_ttl() {
        let tmp = TestDir::new("cache");
        let cache_path = neon_verdict_cache_path(&tmp.0);
        let verdict = parse_agy_verdict_output(SAMPLE_RAW_VERDICT).unwrap();
        let fresh = NeonJudgeResult {
            verdict: verdict.clone(),
            model: NEON_MODEL_LOW.to_string(),
            from_cache: false,
            latency_ms: 2850,
            judged_at_utc: "2026-12-19T03:00:00Z".to_string(),
            item_hash: "0123456789abcdef".to_string(),
        };

        save_cached_neon_verdict_atomic(&cache_path, &fresh, 10_000).expect("save cache");

        // Cache hit within 20m TTL -> 0ms, from_cache = true
        let hit = lookup_cached_neon_verdict(
            &cache_path,
            "0123456789abcdef",
            NEON_MODEL_LOW,
            10_500,
            NEON_CACHE_TTL_SECS,
        )
        .expect("cache hit");
        assert!(hit.from_cache);
        assert_eq!(hit.latency_ms, 0);
        assert_eq!(hit.verdict, verdict);

        // Different model misses cache
        assert!(
            lookup_cached_neon_verdict(
                &cache_path,
                "0123456789abcdef",
                NEON_MODEL_MEDIUM,
                10_500,
                NEON_CACHE_TTL_SECS,
            )
            .is_none()
        );

        // Expired after 20m TTL misses cache
        assert!(
            lookup_cached_neon_verdict(
                &cache_path,
                "0123456789abcdef",
                NEON_MODEL_LOW,
                10_000 + NEON_CACHE_TTL_SECS + 1,
                NEON_CACHE_TTL_SECS,
            )
            .is_none()
        );
    }

    #[test]
    fn decision_journal_eval_log_and_recalibration_digest_roundtrip() {
        let tmp = TestDir::new("journal");
        let lg_dir = tmp.0.clone();

        let sample_item = "\
Item Class: Foci
Rarity: Rare
Sorrow Weaver
Druidic Focus
--------
Energy Shield: 270 (augmented)
--------
Item Level: 81
--------
+82 to maximum Mana (fractured)
85% increased Energy Shield
+49 to maximum Energy Shield (desecrated)
+36% to Cold Resistance
+32% to Fire Resistance
35% reduced Attribute Requirements
--------
Fractured Item";

        let mut engine = CraftSolverEngine::load_optional(None, None);
        let brief = build_craft_brief(
            sample_item,
            &mut engine,
            &CraftBriefOptions::offline("Conquerors of Wraeclast", lg_dir.clone()),
        )
        .expect("build brief");
        let verdict = parse_agy_verdict_output(SAMPLE_RAW_VERDICT).unwrap();

        let dec = build_decision_record(
            &brief,
            &verdict,
            NEON_MODEL_LOW,
            2400,
            "2026-12-19T04:00:00Z".into(),
        );
        append_neon_decision(&lg_dir, &dec).expect("append decision");
        append_judge_eval_case(
            &lg_dir,
            sample_item,
            &brief,
            &verdict,
            NEON_MODEL_LOW,
            2400,
            "Actually sold for 25c in 10 minutes",
        )
        .expect("append eval");

        let decisions = read_recent_neon_decisions(&lg_dir, 10);
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].item_name, "Sorrow Weaver");
        assert!(decisions[0].flags.fractured);
        assert!(!decisions[0].mods.is_empty());
        assert!(decisions[0].legal_moves_count > 0);
        assert_eq!(decisions[0].verdict.list_price, "15c");

        let evals = read_recent_judge_evals(&lg_dir, 10);
        assert_eq!(evals.len(), 1);
        assert_eq!(evals[0].user_note, "Actually sold for 25c in 10 minutes");
        assert!(evals[0].brief_prompt.contains("Sorrow Weaver"));

        let digest = format_recalibration_digest(&lg_dir, 10);
        assert!(digest.contains("FLAGGED EVAL CASES"));
        assert!(digest.contains("Sorrow Weaver (Druidic Focus)"));
        assert!(digest.contains("Actually sold for 25c in 10 minutes"));
        assert!(digest.contains("RECENT NEON DECISIONS"));
    }

    #[test]
    fn graceful_error_when_agy_binary_missing() {
        let tmp = TestDir::new("missing-agy");
        let mut engine = CraftSolverEngine::load_optional(None, None);
        let brief = build_craft_brief(
            "Item Class: Rings\nRarity: Rare\nDoom Band\nGold Ring\n--------\nItem Level: 80\n--------\n+50 to maximum Life",
            &mut engine,
            &CraftBriefOptions::offline("Standard", tmp.0.clone()),
        )
        .unwrap();

        let mut opts = NeonJudgeOptions::new(tmp.0.clone());
        opts.agy_path_override = Some(tmp.0.join("definitely-missing-agy.exe"));
        let err = judge_with_neon(&brief, &opts).expect_err("should fail cleanly");
        assert!(
            err.to_string().contains("agy CLI not found"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn skips_caching_429_degraded_verdict_and_formats_digest_costs_and_status() {
        let tmp = TestDir::new("429-guard");
        let cache_path = neon_verdict_cache_path(&tmp.0);
        let verdict = parse_agy_verdict_output(SAMPLE_RAW_VERDICT).unwrap();
        let opts = NeonJudgeOptions::new(tmp.0.clone());

        let degraded_brief = CraftBrief {
            item_hash: "deadbeef12345678".into(),
            chaos_per_div: 22.5,
            ex_per_div: 250.0,
            as_is_comps: None,
            comps_note: Some("Live Trade2 comps unavailable: HTTP 429 cooldown (25s remaining)".into()),
            ..Default::default()
        };
        assert!(is_429_degraded_brief(&degraded_brief));

        let _res = finalize_judge_result(
            &degraded_brief,
            &opts,
            &cache_path,
            NEON_MODEL_LOW,
            verdict.clone(),
            500,
        )
        .expect("finalize degraded");
        assert!(
            !cache_path.exists(),
            "429-degraded verdict must NEVER be persisted into neon_verdict_cache.json"
        );

        let digest = format_recalibration_digest(&tmp.0, 10);
        assert!(digest.contains("429 cooldown"), "digest={digest}");
        assert_eq!(fmt_digest_cost(0.004, 22.5, 250.0), "0.1c (1ex)");
        assert_eq!(fmt_digest_cost(0.5, 22.5, 250.0), "11c");
        assert_eq!(fmt_digest_cost(4.25, 22.5, 250.0), "4.25d");

        // Stream-JSON line parser test
        assert!(
            parse_stream_json_line(r#"{"event":"init","conversation_id":"x"}"#)
                .unwrap()
                .is_none()
        );
        let parsed = parse_stream_json_line(
            r#"{"event":"result","result":{"status":"SUCCESS","response":"{\"verdict\":\"LIST\",\"recommended_move\":\"Sell As-Is\",\"omen\":null,\"currency\":null,\"list_price\":\"5d\",\"target_exit\":null,\"confidence\":\"HIGH\",\"reason\":\"Live comps 5d.\",\"live_comps_summary\":\"n=4 floor 5d\"}\n"}}"#,
        )
        .expect("parse stream result")
        .expect("expected verdict");
        assert_eq!(parsed.verdict, "LIST");
        assert_eq!(parsed.list_price, "5d");
    }
}
