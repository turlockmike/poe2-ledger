//! Append-only per-league PoE2 Trade Tracker ledger (`trades.jsonl`),
//! day-grouped profit summarization, RFC 4180 CSV export, and mtime-cached [`TradesCache`].
//!
//! Follows Invariant #9 (*Data Outlives Software*): every trade is persisted as a
//! plain, human-readable, `schema_version`-tagged JSONL line preserving raw source
//! log lines and historical exchange rates at trade time, completely decoupled from
//! both the `Client.txt` parser and any UI frontend.

use crate::paths::trades_path;
use anyhow::{Context, Result};
use chrono::{DateTime, Duration as ChronoDuration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fmt::{self, Write as _};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// Current JSONL record schema version written to `trades.jsonl`.
pub const TRADES_SCHEMA_VERSION: u32 = 1;

/// Default cooldown between filesystem `stat` checks in [`TradesCache`].
pub const DEFAULT_TRADES_POLL_COOLDOWN: Duration = Duration::from_secs(2);

const FNV1A_64_OFFSET: u64 = 0xcbf29ce484222325;
const FNV1A_64_PRIME: u64 = 0x00000100000001b3;

static CSV_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn default_schema_version() -> u32 {
    TRADES_SCHEMA_VERSION
}

fn default_item_qty() -> u32 {
    1
}

/// Direction of a trade from the player's perspective.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeSide {
    /// Player sold an item and earned currency.
    #[default]
    #[serde(alias = "earned", alias = "SELL", alias = "Earned")]
    Sell,
    /// Player bought an item and spent currency.
    #[serde(alias = "spent", alias = "BUY", alias = "Spent")]
    Buy,
}

impl TradeSide {
    pub fn is_sell(self) -> bool {
        matches!(self, Self::Sell)
    }

    pub fn is_buy(self) -> bool {
        matches!(self, Self::Buy)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sell => "sell",
            Self::Buy => "buy",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sell => "Sell",
            Self::Buy => "Buy",
        }
    }
}

impl fmt::Display for TradeSide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Origin of a persisted [`TradeRecord`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeSource {
    /// Parsed from PoE2 `Client.txt` trade whisper + `Trade accepted.` pairing.
    #[default]
    #[serde(alias = "WHISPER", alias = "client_log")]
    Whisper,
    /// Imported from completed Merchant / Ange sales ledger.
    #[serde(alias = "MERCHANT", alias = "ange")]
    Merchant,
    /// Manually recorded trade entry.
    #[serde(alias = "MANUAL")]
    Manual,
}

impl TradeSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Whisper => "whisper",
            Self::Merchant => "merchant",
            Self::Manual => "manual",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Whisper => "Whisper",
            Self::Merchant => "Merchant",
            Self::Manual => "Manual",
        }
    }
}

impl fmt::Display for TradeSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Currency unit used to render Trade Tracker totals and KPIs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeDisplayUnit {
    #[default]
    Div,
    Chaos,
    Ex,
}

impl TradeDisplayUnit {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "div" | "d" | "divine" | "divines" => Some(Self::Div),
            "chaos" | "c" => Some(Self::Chaos),
            "ex" | "exalt" | "exalted" | "e" => Some(Self::Ex),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Div => "div",
            Self::Chaos => "chaos",
            Self::Ex => "ex",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Div => "Div",
            Self::Chaos => "Chaos",
            Self::Ex => "Ex",
        }
    }

    pub fn orb_name(self) -> &'static str {
        match self {
            Self::Div => "Divine Orb",
            Self::Chaos => "Chaos Orb",
            Self::Ex => "Exalted Orb",
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Div => "d",
            Self::Chaos => "c",
            Self::Ex => "ex",
        }
    }

    /// Convert a Divine value to this display unit given current league rates.
    pub fn from_div(self, div_value: f64, chaos_per_div: f64, ex_per_div: f64) -> f64 {
        match self {
            Self::Div => div_value,
            Self::Chaos => {
                let cpd = if chaos_per_div > 0.0 {
                    chaos_per_div
                } else {
                    25.0
                };
                div_value * cpd
            }
            Self::Ex => {
                let epd = if ex_per_div > 0.0 { ex_per_div } else { 100.0 };
                div_value * epd
            }
        }
    }

    /// Format a Divine value in this display unit (e.g. `12.5` or `30.6`).
    pub fn format_amount(self, div_value: f64, chaos_per_div: f64, ex_per_div: f64) -> String {
        let v = self.from_div(div_value, chaos_per_div, ex_per_div);
        format_compact_decimal(v, matches!(self, Self::Div))
    }

    /// Format a signed Divine value (e.g. `+12.5` or `-15.3`).
    pub fn format_signed_amount(
        self,
        div_value: f64,
        chaos_per_div: f64,
        ex_per_div: f64,
    ) -> String {
        let v = self.from_div(div_value, chaos_per_div, ex_per_div);
        let sign = if v > 0.0005 {
            "+"
        } else if v < -0.0005 {
            "-"
        } else {
            ""
        };
        format!(
            "{sign}{}",
            format_compact_decimal(v.abs(), matches!(self, Self::Div))
        )
    }
}

fn format_compact_decimal(v: f64, two_places_default: bool) -> String {
    let abs = v.abs();
    if abs < 0.005 {
        return "0".to_string();
    }
    if two_places_default {
        if abs >= 100.0 {
            format!("{v:.1}")
        } else {
            format!("{v:.2}")
        }
    } else if abs >= 1000.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

/// Time window selector for filtering trades in the Trade Tracker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TradeTimeWindow {
    Today,
    Days7,
    #[default]
    Days30,
    All,
}

impl TradeTimeWindow {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "today" | "1d" | "day" => Some(Self::Today),
            "7d" | "week" | "days7" | "7" => Some(Self::Days7),
            "30d" | "month" | "days30" | "30" => Some(Self::Days30),
            "all" | "all_time" | "alltime" => Some(Self::All),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::All => "all",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::All => "All",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Days7 => "Last 7 Days",
            Self::Days30 => "Last 30 Days",
            Self::All => "All Time",
        }
    }
}

/// One persisted confirmed trade entry in `trades.jsonl`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TradeRecord {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub ts_utc: String,
    #[serde(default)]
    pub side: TradeSide,
    #[serde(default)]
    pub source: TradeSource,
    #[serde(default)]
    pub player: String,
    #[serde(default)]
    pub item_name: String,
    #[serde(default = "default_item_qty")]
    pub item_qty: u32,
    #[serde(default)]
    pub price_amount: f64,
    #[serde(default)]
    pub price_currency: String,
    #[serde(default)]
    pub div_value: f64,
    #[serde(default)]
    pub chaos_per_div_at_time: f64,
    #[serde(default)]
    pub ex_per_div_at_time: f64,
    #[serde(default)]
    pub duration_secs: Option<u32>,
    #[serde(default)]
    pub raw_line: String,
}

impl TradeRecord {
    /// Deterministic 64-bit FNV-1a hex ID so re-scanning `Client.txt` or `merchant_sales.jsonl`
    /// produces identical IDs and deduplicates idempotently.
    #[allow(clippy::too_many_arguments)]
    pub fn deterministic_id(
        ts_utc: &str,
        side: TradeSide,
        source: TradeSource,
        player: &str,
        item_name: &str,
        item_qty: u32,
        price_amount: f64,
        price_currency: &str,
    ) -> String {
        let canonical = format!(
            "{}|{}|{}|{}|{}|{}|{:.4}|{}",
            ts_utc.trim(),
            side.as_str(),
            source.as_str(),
            player.trim().to_ascii_lowercase(),
            item_name.trim().to_ascii_lowercase(),
            item_qty.max(1),
            price_amount,
            price_currency.trim().to_ascii_lowercase(),
        );
        let mut hash = FNV1A_64_OFFSET;
        for b in canonical.bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(FNV1A_64_PRIME);
        }
        format!("tr-{hash:016x}")
    }

    /// Parse `ts_utc` into a UTC `DateTime`.
    pub fn parsed_ts(&self) -> Option<DateTime<Utc>> {
        DateTime::parse_from_rfc3339(self.ts_utc.trim())
            .ok()
            .map(|dt| dt.with_timezone(&Utc))
    }

    /// Format duration as `MM:SS`, or `"—"` when unavailable.
    pub fn duration_label(&self) -> String {
        match self.duration_secs {
            Some(secs) => format!("{:02}:{:02}", secs / 60, secs % 60),
            None => "—".to_string(),
        }
    }

    /// Format the recorded price amount cleanly (e.g. `1`, `1.5`, `30`).
    pub fn price_amount_label(&self) -> String {
        if (self.price_amount - self.price_amount.round()).abs() < 1e-6 {
            format!("{}", self.price_amount.round() as i64)
        } else {
            let s = format!("{:.2}", self.price_amount);
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        }
    }

    /// Convert this trade's value to `unit`, preferring the historical rate stored at trade time.
    pub fn value_in_unit(
        &self,
        unit: TradeDisplayUnit,
        fallback_cpd: f64,
        fallback_epd: f64,
    ) -> f64 {
        let cpd = if self.chaos_per_div_at_time > 0.0 {
            self.chaos_per_div_at_time
        } else {
            fallback_cpd
        };
        let epd = if self.ex_per_div_at_time > 0.0 {
            self.ex_per_div_at_time
        } else {
            fallback_epd
        };
        unit.from_div(self.div_value, cpd, epd)
    }
}

/// Day-grouped slice of trades with per-day earnings, spending, and net profit.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TradeDayGroup {
    /// UTC calendar date key (`YYYY-MM-DD`).
    pub date_key: String,
    /// Human label (`Today`, `Yesterday`, `7 Days Ago`, or `YYYY-MM-DD`).
    pub label: String,
    pub earned_div: f64,
    pub spent_div: f64,
    pub profit_div: f64,
    pub trades: Vec<TradeRecord>,
}

/// Aggregated KPI totals and day-grouped history over a filtered set of trades.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TradeSummary {
    pub total_earned_div: f64,
    pub total_spent_div: f64,
    pub profit_div: f64,
    pub trade_count: usize,
    pub by_day: Vec<TradeDayGroup>,
}

/// Read all valid [`TradeRecord`] lines from a `trades.jsonl` file.
///
/// Returns an empty `Vec` if `path` does not exist, and skips blank or malformed JSONL
/// lines gracefully so partial writes or external edits never break loading.
pub fn read_trades(path: &Path) -> Vec<TradeRecord> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(mut rec) = serde_json::from_str::<TradeRecord>(trimmed) {
            if rec.item_qty == 0 {
                rec.item_qty = 1;
            }
            if rec.id.is_empty() {
                rec.id = TradeRecord::deterministic_id(
                    &rec.ts_utc,
                    rec.side,
                    rec.source,
                    &rec.player,
                    &rec.item_name,
                    rec.item_qty,
                    rec.price_amount,
                    &rec.price_currency,
                );
            }
            out.push(rec);
        }
    }
    out
}

/// Append new [`TradeRecord`]s to `path` as compact JSONL lines, deduplicating by `id`
/// against both existing records on disk and duplicates within `records`.
///
/// Creates parent directories automatically and returns the number of newly appended
/// records. Re-running with the same inputs is 100% idempotent (`Ok(0)`).
pub fn append_trade_records_dedup(path: &Path, records: &[TradeRecord]) -> Result<usize> {
    if records.is_empty() {
        return Ok(0);
    }

    let mut seen_ids: HashSet<String> = read_trades(path)
        .into_iter()
        .map(|r| r.id)
        .filter(|id| !id.is_empty())
        .collect();

    let mut to_write: Vec<TradeRecord> = Vec::new();
    for rec in records {
        let mut normalized = rec.clone();
        if normalized.schema_version == 0 {
            normalized.schema_version = TRADES_SCHEMA_VERSION;
        }
        if normalized.item_qty == 0 {
            normalized.item_qty = 1;
        }
        if normalized.id.is_empty() {
            normalized.id = TradeRecord::deterministic_id(
                &normalized.ts_utc,
                normalized.side,
                normalized.source,
                &normalized.player,
                &normalized.item_name,
                normalized.item_qty,
                normalized.price_amount,
                &normalized.price_currency,
            );
        }
        if seen_ids.insert(normalized.id.clone()) {
            to_write.push(normalized);
        }
    }

    if to_write.is_empty() {
        return Ok(0);
    }

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| {
            format!("failed to create trades directory {}", parent.display())
        })?;
    }

    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("failed to open trades ledger at {}", path.display()))?;

    let mut written = 0usize;
    for rec in &to_write {
        let line = serde_json::to_string(rec)
            .context("failed to serialize TradeRecord to JSONL")?;
        writeln!(file, "{line}")
            .with_context(|| format!("failed to append TradeRecord to {}", path.display()))?;
        written += 1;
    }
    file.flush()
        .with_context(|| format!("failed to flush trades ledger {}", path.display()))?;
    Ok(written)
}

fn day_label_for(date: NaiveDate, today: NaiveDate) -> String {
    let diff = (today - date).num_days();
    match diff {
        0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        2..=30 => format!("{diff} Days Ago"),
        _ => date.format("%Y-%m-%d").to_string(),
    }
}

fn matches_window(rec_dt: Option<DateTime<Utc>>, window: TradeTimeWindow, now_utc: DateTime<Utc>) -> bool {
    match window {
        TradeTimeWindow::All => true,
        TradeTimeWindow::Today => {
            let Some(dt) = rec_dt else {
                return false;
            };
            dt.date_naive() == now_utc.date_naive()
        }
        TradeTimeWindow::Days7 => {
            let Some(dt) = rec_dt else {
                return false;
            };
            dt >= now_utc - ChronoDuration::days(7)
        }
        TradeTimeWindow::Days30 => {
            let Some(dt) = rec_dt else {
                return false;
            };
            dt >= now_utc - ChronoDuration::days(30)
        }
    }
}

fn matches_search(rec: &TradeRecord, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    rec.item_name.to_ascii_lowercase().contains(query_lower)
        || rec.player.to_ascii_lowercase().contains(query_lower)
        || rec
            .price_currency
            .to_ascii_lowercase()
            .contains(query_lower)
        || rec.source.as_str().contains(query_lower)
        || rec.side.as_str().contains(query_lower)
}

/// Filter `records` by [`TradeTimeWindow`] and case-insensitive `search`, then aggregate
/// KPI totals and day-grouped trade history (newest day first, newest trade first).
pub fn summarize_trades(
    records: &[TradeRecord],
    window: TradeTimeWindow,
    search: &str,
    now_utc: DateTime<Utc>,
) -> TradeSummary {
    let query_lower = search.trim().to_ascii_lowercase();
    let today = now_utc.date_naive();

    let mut total_earned_div = 0.0;
    let mut total_spent_div = 0.0;
    let mut trade_count = 0usize;
    let mut groups: BTreeMap<String, Vec<TradeRecord>> = BTreeMap::new();

    for rec in records {
        let parsed = rec.parsed_ts();
        if !matches_window(parsed, window, now_utc) {
            continue;
        }
        if !matches_search(rec, &query_lower) {
            continue;
        }

        match rec.side {
            TradeSide::Sell => total_earned_div += rec.div_value,
            TradeSide::Buy => total_spent_div += rec.div_value,
        }
        trade_count += 1;

        let date_key = parsed
            .map(|dt| dt.date_naive().format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| "Unknown".to_string());
        groups.entry(date_key).or_default().push(rec.clone());
    }

    let mut by_day: Vec<TradeDayGroup> = groups
        .into_iter()
        .rev()
        .map(|(date_key, mut trades)| {
            trades.sort_by(|a, b| b.ts_utc.cmp(&a.ts_utc).then_with(|| a.id.cmp(&b.id)));
            let mut earned_div = 0.0;
            let mut spent_div = 0.0;
            for t in &trades {
                match t.side {
                    TradeSide::Sell => earned_div += t.div_value,
                    TradeSide::Buy => spent_div += t.div_value,
                }
            }
            let label = NaiveDate::parse_from_str(&date_key, "%Y-%m-%d")
                .map(|d| day_label_for(d, today))
                .unwrap_or_else(|_| date_key.clone());
            TradeDayGroup {
                date_key,
                label,
                earned_div,
                spent_div,
                profit_div: earned_div - spent_div,
                trades,
            }
        })
        .collect();

    // Ensure "Unknown" date bucket sorts after real YYYY-MM-DD dates if ever present.
    by_day.sort_by(|a, b| {
        let a_known = a.date_key != "Unknown";
        let b_known = b.date_key != "Unknown";
        b_known
            .cmp(&a_known)
            .then_with(|| b.date_key.cmp(&a.date_key))
    });

    TradeSummary {
        total_earned_div,
        total_spent_div,
        profit_div: total_earned_div - total_spent_div,
        trade_count,
        by_day,
    }
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        let escaped = field.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        field.to_string()
    }
}

/// Format `records` into an RFC 4180 CSV string with header row.
pub fn format_trades_csv(records: &[TradeRecord]) -> String {
    let mut out = String::from(
        "id,ts_utc,side,source,player,item_name,item_qty,price_amount,price_currency,div_value,chaos_per_div_at_time,ex_per_div_at_time,duration_secs\n",
    );
    for r in records {
        let dur = r
            .duration_secs
            .map(|s| s.to_string())
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{:.4},{},{:.6},{:.2},{:.2},{}",
            csv_escape(&r.id),
            csv_escape(&r.ts_utc),
            r.side.as_str(),
            r.source.as_str(),
            csv_escape(&r.player),
            csv_escape(&r.item_name),
            r.item_qty.max(1),
            r.price_amount,
            csv_escape(&r.price_currency),
            r.div_value,
            r.chaos_per_div_at_time,
            r.ex_per_div_at_time,
            dur,
        );
    }
    out
}

/// Atomically export `records` to a CSV file (`tmp -> rename`). Returns exported row count.
pub fn export_trades_csv(path: &Path, records: &[TradeRecord]) -> Result<usize> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| {
            format!("failed to create CSV export directory {}", parent.display())
        })?;
    }
    let csv = format_trades_csv(records);
    let seq = CSV_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.tmp.{}.{seq}",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("trades_export.csv"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, csv.as_bytes())
        .with_context(|| format!("failed to write temp CSV {}", tmp_path.display()))?;
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(path);
        std::fs::rename(&tmp_path, path).with_context(|| {
            let _ = std::fs::remove_file(&tmp_path);
            format!(
                "failed to rename temp CSV {} -> {}: {err}",
                tmp_path.display(),
                path.display()
            )
        })?;
    }
    Ok(records.len())
}

/// Mtime + file-length cached reader for per-league `trades.jsonl`.
///
/// Keeps GPUI idle repaints at zero disk I/O while picking up live appends from
/// `Client.txt` or `pcb trades --scan-log` within `poll_cooldown`.
#[derive(Debug)]
pub struct TradesCache {
    league: String,
    path: Option<PathBuf>,
    last_stat_check: Option<Instant>,
    poll_cooldown: Duration,
    file_sig: Option<(SystemTime, u64)>,
    trades: Vec<TradeRecord>,
}

impl Default for TradesCache {
    fn default() -> Self {
        Self::new()
    }
}

impl TradesCache {
    pub fn new() -> Self {
        Self::with_cooldown(DEFAULT_TRADES_POLL_COOLDOWN)
    }

    pub fn with_cooldown(poll_cooldown: Duration) -> Self {
        Self {
            league: String::new(),
            path: None,
            last_stat_check: None,
            poll_cooldown,
            file_sig: None,
            trades: Vec::new(),
        }
    }

    pub fn invalidate(&mut self) {
        self.last_stat_check = None;
        self.file_sig = None;
    }

    pub fn trades(&self) -> &[TradeRecord] {
        &self.trades
    }

    pub fn count(&self) -> usize {
        self.trades.len()
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Ensure `trades.jsonl` is loaded for `league`. Returns `true` if trades were reloaded.
    pub fn ensure_loaded(&mut self, state_dir: &Path, league: &str, force: bool) -> bool {
        let league_changed = self.league != league;
        if league_changed {
            self.league = league.to_string();
            self.path = Some(trades_path(state_dir, league));
            self.file_sig = None;
            self.last_stat_check = None;
            self.trades.clear();
        }

        if !force
            && !league_changed
            && self
                .last_stat_check
                .is_some_and(|t| t.elapsed() < self.poll_cooldown)
        {
            return false;
        }
        self.last_stat_check = Some(Instant::now());

        let target = trades_path(state_dir, league);
        self.path = Some(target.clone());

        let current_sig = std::fs::metadata(&target)
            .ok()
            .and_then(|m| m.modified().ok().map(|mt| (mt, m.len())));

        if !force && !league_changed && current_sig == self.file_sig {
            return false;
        }

        self.file_sig = current_sig;
        self.trades = if current_sig.is_some() {
            read_trades(&target)
        } else {
            Vec::new()
        };
        true
    }
}
