//! Append-only per-league Craft Lab solve history persistence (`craft_history.jsonl`).
//!
//! Designed so the GPUI desktop Craft Lab and `pcb history` CLI share a single
//! zero-dependency JSONL persistence layer with consecutive-duplicate suppression
//! and resilient tail reading.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Current JSONL record schema version written to `craft_history.jsonl`.
pub const CRAFT_HISTORY_SCHEMA_VERSION: u32 = 1;

const FNV1A_64_OFFSET: u64 = 0xcbf29ce484222325;
const FNV1A_64_PRIME: u64 = 0x00000100000001b3;
const TAIL_CHECK_BYTES: u64 = 64 * 1024;

/// One persisted Craft Lab item evaluation entry in `craft_history.jsonl`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CraftHistoryRecord {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub timestamp_utc: String,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub item_name: String,
    #[serde(default)]
    pub base_type: String,
    #[serde(default)]
    pub slot_key: String,
    #[serde(default)]
    pub ilvl: u8,
    #[serde(default)]
    pub rarity: String,
    #[serde(default)]
    pub sell_div: f64,
    #[serde(default)]
    pub top_action: String,
    #[serde(default)]
    pub top_short_action: String,
    #[serde(default)]
    pub top_badge: String,
    #[serde(default)]
    pub top_ev_div: f64,
    #[serde(default)]
    pub top_net_div: f64,
    #[serde(default)]
    pub top_cost_div: f64,
    #[serde(default)]
    pub click_target: String,
    #[serde(default)]
    pub vendor_for_gold: bool,
    #[serde(default)]
    pub raw_text: String,
}

impl CraftHistoryRecord {
    /// Human-readable item title combining `item_name` and `base_type` without duplication.
    pub fn display_title(&self) -> String {
        let name = self.item_name.trim();
        let base = self.base_type.trim();
        if name.is_empty() {
            base.to_string()
        } else if base.is_empty() || name.contains(base) {
            name.to_string()
        } else {
            format!("{name} ({base})")
        }
    }
}

/// Deterministic 64-bit FNV-1a hex digest of PoE2 clipboard item text.
///
/// Normalizes leading/trailing whitespace and ignores CR (`\r`) so identical
/// Windows (`\r\n`) and Unix (`\n`) clipboard copies produce the exact same hash.
pub fn hash_item_text(raw: &str) -> String {
    let mut hash = FNV1A_64_OFFSET;
    for b in raw.trim().bytes() {
        if b == b'\r' {
            continue;
        }
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(FNV1A_64_PRIME);
    }
    format!("{hash:016x}")
}

/// Read the `hash` field of the last valid JSONL record in `path`, if any.
fn read_last_record_hash(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return None;
    }

    let read_from = len.saturating_sub(TAIL_CHECK_BYTES);
    file.seek(SeekFrom::Start(read_from)).ok()?;
    let mut buf = Vec::with_capacity((len - read_from) as usize);
    file.read_to_end(&mut buf).ok()?;

    let chunk = String::from_utf8_lossy(&buf);
    let mut lines = chunk.lines().rev();
    for line in &mut lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<CraftHistoryRecord>(trimmed) {
            return Some(rec.hash);
        }
        // If we started mid-line on a very large record, fall back to full file read.
        if read_from > 0 {
            break;
        }
    }

    if read_from > 0 {
        let full = std::fs::read_to_string(path).ok()?;
        for line in full.lines().rev() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(rec) = serde_json::from_str::<CraftHistoryRecord>(trimmed) {
                return Some(rec.hash);
            }
        }
    }
    None
}

/// Append a [`CraftHistoryRecord`] to `path` as a single compact JSONL line.
///
/// Creates parent directories automatically and skips writing when the immediately
/// preceding valid record already has the same non-empty `hash`.
///
/// Returns `Ok(true)` if the record was appended, or `Ok(false)` if skipped as a
/// consecutive duplicate.
pub fn append_history_record(path: &Path, record: &CraftHistoryRecord) -> Result<bool> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| {
            format!("failed to create history directory {}", parent.display())
        })?;
    }

    if !record.hash.is_empty()
        && read_last_record_hash(path).as_deref() == Some(record.hash.as_str())
    {
        return Ok(false);
    }

    let line = serde_json::to_string(record)
        .context("failed to serialize CraftHistoryRecord to JSONL")?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("failed to open craft history at {}", path.display()))?;
    writeln!(file, "{line}")
        .with_context(|| format!("failed to append craft history to {}", path.display()))?;
    Ok(true)
}

/// Read up to `limit` most recent valid [`CraftHistoryRecord`] entries from `path`,
/// returned **newest-first**.
///
/// Returns an empty `Vec` if `path` does not exist or `limit == 0`, and skips any
/// blank or malformed JSONL lines gracefully.
pub fn read_history_tail(path: &Path, limit: usize) -> Vec<CraftHistoryRecord> {
    if limit == 0 {
        return Vec::new();
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(limit.min(64));
    for line in raw.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<CraftHistoryRecord>(trimmed) {
            out.push(rec);
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}
