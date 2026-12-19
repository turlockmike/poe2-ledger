//! Headless PoE2 `Client.txt` trade whisper parser, 10-minute `Trade accepted.` matcher,
//! optional Merchant/Ange sales JSONL importer, and idempotent `trades.jsonl` sync.
//!
//! Pure domain logic with zero UI/OS coupling (Invariant #9).

use crate::market::PriceBook;
use anyhow::{Context, Result};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use poe2_merchant::paths::{merchant_sales_path, trades_path};
use poe2_merchant::trades::{
    TRADES_SCHEMA_VERSION, TradeRecord, TradeSide, TradeSource, append_trade_records_dedup,
    read_trades,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Maximum seconds between a trade whisper and `Trade accepted.` to pair them.
pub const MAX_TRADE_PAIR_SECS: i64 = 600;

/// Maximum tail window scanned during an explicit `Scan Client.txt` sync (32 MiB).
pub const CLIENT_LOG_SYNC_TAIL_BYTES: u64 = 32 * 1024 * 1024;

const MAX_PENDING_WHISPERS: usize = 64;
const FALLBACK_CHAOS_PER_DIV: f64 = 25.0;
const FALLBACK_EX_PER_DIV: f64 = 100.0;

/// A parsed trade whisper extracted from a single `Client.txt` line.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTradeWhisper {
    pub timestamp: DateTime<Utc>,
    pub side: TradeSide,
    pub player: String,
    pub item_name: String,
    pub item_qty: u32,
    pub price_amount: f64,
    pub price_currency: String,
    pub league: Option<String>,
    pub raw_line: String,
}

/// Summary returned by [`sync_trades_from_client_log`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradeSyncReport {
    pub scanned_lines: usize,
    pub matched_trades: usize,
    pub merchant_imported: usize,
    pub newly_appended: usize,
    pub total_trades: usize,
    pub trades_path: PathBuf,
}

/// Parse the leading `YYYY/MM/DD HH:MM:SS` local timestamp on a PoE2 `Client.txt` line.
pub fn parse_client_log_timestamp(line: &str) -> Option<DateTime<Utc>> {
    let bytes = line.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let ts_str = line.get(..19)?;
    let ndt = NaiveDateTime::parse_from_str(ts_str, "%Y/%m/%d %H:%M:%S").ok()?;
    Local
        .from_local_datetime(&ndt)
        .earliest()
        .map(|dt| dt.with_timezone(&Utc))
        .or_else(|| Some(Utc.from_utc_datetime(&ndt)))
}

/// Returns `true` if `line` is a PoE2 system `Trade accepted.` log entry.
///
/// Rejects player chat whispers (`@From` / `@To`) containing the phrase.
pub fn is_trade_accepted_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed == "Trade accepted." {
        return true;
    }
    if let Some(bracket_end) = trimmed.find(']') {
        let after = trimmed[bracket_end + 1..].trim();
        return after == ": Trade accepted." || after == "Trade accepted.";
    }
    false
}

fn strip_guild_tag(raw_player: &str) -> &str {
    let s = raw_player.trim();
    if s.starts_with('<')
        && let Some(end) = s.find('>')
    {
        return s[end + 1..].trim();
    }
    s
}

fn parse_number_str(raw: &str) -> Option<f64> {
    let cleaned = raw.trim().replace(',', "");
    let v: f64 = cleaned.parse().ok()?;
    if v.is_finite() && v > 0.0 {
        Some(v)
    } else {
        None
    }
}

fn parse_qty_str(raw: &str) -> Option<u32> {
    let cleaned = raw.trim().replace(',', "");
    let v: u32 = cleaned.parse().ok()?;
    if v > 0 { Some(v) } else { None }
}

fn parse_amount_and_currency(raw: &str) -> Option<(f64, String)> {
    let trimmed = raw.trim();
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let amt_str = parts.next()?;
    let curr_str = parts.next()?.trim();
    let amount = parse_number_str(amt_str)?;
    let currency = curr_str.trim_end_matches(['.', '!', '?']).trim();
    if currency.is_empty() {
        return None;
    }
    Some((amount, currency.to_string()))
}

fn extract_league_tail(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let before_paren = trimmed.split('(').next().unwrap_or(trimmed).trim();
    let cleaned = before_paren.trim_end_matches(['.', '!', '?']).trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

/// Find the case-insensitive byte offset of `needle` (ASCII lowercase) inside `haystack`.
fn find_ascii_ci(haystack: &str, needle_lower: &str) -> Option<usize> {
    if needle_lower.is_empty() || haystack.len() < needle_lower.len() {
        return None;
    }
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    hb.windows(nb.len()).position(|w| {
        w.iter()
            .zip(nb.iter())
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
}

fn rfind_ascii_ci(haystack: &str, needle_lower: &str) -> Option<usize> {
    if needle_lower.is_empty() || haystack.len() < needle_lower.len() {
        return None;
    }
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    hb.windows(nb.len()).rposition(|w| {
        w.iter()
            .zip(nb.iter())
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
    })
}

/// Parse a PoE2 `Client.txt` trade whisper (`@From` -> `Sell`, `@To` -> `Buy`).
///
/// Supports:
/// - Standard item whispers:
///   `@From Player: Hi, I would like to buy your <item> listed for <amount> <currency> in <league> (stash tab ...)`
/// - Bulk exchange whispers:
///   `@To Player: Hi, I'd like to buy your <qty> <item> for my <amount> <currency> in <league>`
pub fn parse_trade_whisper_line(line: &str) -> Option<ParsedTradeWhisper> {
    let trimmed = line.trim();
    let (side, after_dir) = if let Some(idx) = trimmed.find("] @From ") {
        (TradeSide::Sell, &trimmed[idx + "] @From ".len()..])
    } else if let Some(idx) = trimmed.find("] @To ") {
        (TradeSide::Buy, &trimmed[idx + "] @To ".len()..])
    } else if let Some(rest) = trimmed.strip_prefix("@From ") {
        (TradeSide::Sell, rest)
    } else {
        let rest = trimmed.strip_prefix("@To ")?;
        (TradeSide::Buy, rest)
    };

    let colon = after_dir.find(": ")?;
    let player = strip_guild_tag(&after_dir[..colon]);
    if player.is_empty() {
        return None;
    }
    let msg = after_dir[colon + 2..].trim();

    // Locate "buy your " prefix (covers "Hi, I would like to buy your ", "Hi, I'd like to buy your ", etc.)
    let buy_idx = find_ascii_ci(msg, "like to buy your ")?;
    let after_buy = msg[buy_idx + "like to buy your ".len()..].trim();

    // 1) Standard item whisper: "<item> listed for <amount> <currency> in <league>..."
    if let Some(listed_idx) = rfind_ascii_ci(after_buy, " listed for ") {
        let item_name = after_buy[..listed_idx].trim();
        if item_name.is_empty() {
            return None;
        }
        let price_and_rest = after_buy[listed_idx + " listed for ".len()..].trim();
        let (price_part, league) = if let Some(in_idx) = find_ascii_ci(price_and_rest, " in ") {
            let p = &price_and_rest[..in_idx];
            let lg = extract_league_tail(&price_and_rest[in_idx + " in ".len()..]);
            (p, lg)
        } else {
            (price_and_rest, None)
        };
        let (price_amount, price_currency) = parse_amount_and_currency(price_part)?;
        let timestamp = parse_client_log_timestamp(trimmed).unwrap_or_else(Utc::now);
        return Some(ParsedTradeWhisper {
            timestamp,
            side,
            player: player.to_string(),
            item_name: item_name.to_string(),
            item_qty: 1,
            price_amount,
            price_currency,
            league,
            raw_line: trimmed.to_string(),
        });
    }

    // 2) Bulk exchange whisper: "<qty> <item> for my <amount> <currency> in <league>"
    if let Some(for_my_idx) = rfind_ascii_ci(after_buy, " for my ") {
        let left = after_buy[..for_my_idx].trim();
        let right = after_buy[for_my_idx + " for my ".len()..].trim();

        let mut left_parts = left.splitn(2, char::is_whitespace);
        let first_tok = left_parts.next()?;
        let (item_qty, item_name) = match (parse_qty_str(first_tok), left_parts.next()) {
            (Some(q), Some(rest)) if !rest.trim().is_empty() => (q, rest.trim()),
            _ => (1, left),
        };
        if item_name.is_empty() {
            return None;
        }

        let (price_part, league) = if let Some(in_idx) = find_ascii_ci(right, " in ") {
            let p = &right[..in_idx];
            let lg = extract_league_tail(&right[in_idx + " in ".len()..]);
            (p, lg)
        } else {
            (right, None)
        };
        let (price_amount, price_currency) = parse_amount_and_currency(price_part)?;
        let timestamp = parse_client_log_timestamp(trimmed).unwrap_or_else(Utc::now);
        return Some(ParsedTradeWhisper {
            timestamp,
            side,
            player: player.to_string(),
            item_name: item_name.to_string(),
            item_qty,
            price_amount,
            price_currency,
            league,
            raw_line: trimmed.to_string(),
        });
    }

    None
}

/// Normalize a whisper currency label and convert `amount` to Divine Orbs using `book`.
///
/// Returns `(canonical_currency_name, div_value, effective_chaos_per_div, effective_ex_per_div)`.
pub fn convert_price_to_div(
    amount: f64,
    raw_currency: &str,
    book: &PriceBook,
) -> (String, f64, f64, f64) {
    let cpd = if book.chaos_per_div > 0.0 {
        book.chaos_per_div
    } else {
        FALLBACK_CHAOS_PER_DIV
    };
    let epd = if book.ex_per_div > 0.0 {
        book.ex_per_div
    } else {
        FALLBACK_EX_PER_DIV
    };

    let low = raw_currency.trim().to_ascii_lowercase();
    let canonical = match low.as_str() {
        "div" | "d" | "divine" | "divines" | "divine orb" | "divine orbs" => {
            return ("Divine Orb".to_string(), amount, cpd, epd);
        }
        "c" | "chaos" | "chaos orb" | "chaos orbs" => {
            return ("Chaos Orb".to_string(), amount / cpd, cpd, epd);
        }
        "ex" | "e" | "exalt" | "exalts" | "exalted" | "exalted orb" | "exalted orbs" => {
            return ("Exalted Orb".to_string(), amount / epd, cpd, epd);
        }
        "mirror" | "mirrors" | "mirror of kalandra" => "Mirror of Kalandra",
        "annul" | "annuls" | "annulment" | "orb of annulment" => "Orb of Annulment",
        "alch" | "alchemy" | "orb of alchemy" => "Orb of Alchemy",
        "regal" | "regals" | "regal orb" | "regal orbs" => "Regal Orb",
        "vaal" | "vaal orb" | "vaal orbs" => "Vaal Orb",
        "chance" | "orb of chance" => "Orb of Chance",
        "gcp" | "gemcutter's prism" | "gemcutters prism" => "Gemcutter's Prism",
        "aug" | "augmentation" | "orb of augmentation" => "Orb of Augmentation",
        "transmute" | "transmutation" | "orb of transmutation" => "Orb of Transmutation",
        _ => raw_currency.trim(),
    };

    if let Some(p) = book.find(canonical) {
        return (canonical.to_string(), amount * p.divine, cpd, epd);
    }
    // Case-insensitive fallback scan of the price book
    if let Some((name, p)) = book
        .by_name
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(canonical))
    {
        return (name.clone(), amount * p.divine, cpd, epd);
    }

    // Unknown custom currency: preserve canonical string with 0.0 div fallback
    (canonical.to_string(), 0.0, cpd, epd)
}

/// Stateful stream matcher that pairs incoming/outgoing PoE2 trade whispers with
/// `Trade accepted.` events within [`MAX_TRADE_PAIR_SECS`] (10 minutes).
#[derive(Debug, Default)]
pub struct TradeWhisperMatcher {
    league_filter: Option<String>,
    pending: VecDeque<ParsedTradeWhisper>,
}

impl TradeWhisperMatcher {
    pub fn new(league_filter: Option<&str>) -> Self {
        Self {
            league_filter: league_filter
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            pending: VecDeque::new(),
        }
    }

    pub fn set_league_filter(&mut self, league: Option<&str>) {
        self.league_filter = league
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        self.pending.clear();
    }

    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    pub fn on_whisper(&mut self, whisper: ParsedTradeWhisper) {
        if let (Some(filter), Some(w_league)) = (&self.league_filter, &whisper.league)
            && !filter.eq_ignore_ascii_case(w_league)
        {
            return;
        }
        // Keep queue bounded
        if self.pending.len() >= MAX_PENDING_WHISPERS {
            self.pending.pop_front();
        }
        self.pending.push_back(whisper);
    }

    /// Pair the most recent pending whisper within 10 minutes with `Trade accepted.`.
    pub fn on_trade_accepted(
        &mut self,
        accept_ts: DateTime<Utc>,
        _raw_accept_line: &str,
        book: &PriceBook,
    ) -> Option<TradeRecord> {
        // Prune expired whispers older than 10 minutes
        while let Some(front) = self.pending.front() {
            let age = (accept_ts - front.timestamp).num_seconds();
            if age > MAX_TRADE_PAIR_SECS {
                self.pending.pop_front();
            } else {
                break;
            }
        }

        // Find the most recent pending whisper at or before accept_ts (allowing 2s clock jitter)
        let match_idx = self.pending.iter().rposition(|w| {
            let delta = (accept_ts - w.timestamp).num_seconds();
            (-2..=MAX_TRADE_PAIR_SECS).contains(&delta)
        })?;

        let whisper = self.pending.remove(match_idx)?;
        let duration_secs = (accept_ts - whisper.timestamp)
            .num_seconds()
            .clamp(0, MAX_TRADE_PAIR_SECS) as u32;

        let (canonical_currency, div_value, cpd, epd) =
            convert_price_to_div(whisper.price_amount, &whisper.price_currency, book);
        let ts_utc = accept_ts.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let id = TradeRecord::deterministic_id(
            &ts_utc,
            whisper.side,
            TradeSource::Whisper,
            &whisper.player,
            &whisper.item_name,
            whisper.item_qty,
            whisper.price_amount,
            &canonical_currency,
        );

        Some(TradeRecord {
            schema_version: TRADES_SCHEMA_VERSION,
            id,
            ts_utc,
            side: whisper.side,
            source: TradeSource::Whisper,
            player: whisper.player,
            item_name: whisper.item_name,
            item_qty: whisper.item_qty.max(1),
            price_amount: whisper.price_amount,
            price_currency: canonical_currency,
            div_value,
            chaos_per_div_at_time: cpd,
            ex_per_div_at_time: epd,
            duration_secs: Some(duration_secs),
            raw_line: whisper.raw_line,
        })
    }

    /// Feed a single raw `Client.txt` line into the matcher.
    pub fn feed_line(&mut self, line: &str, book: &PriceBook) -> Option<TradeRecord> {
        if let Some(whisper) = parse_trade_whisper_line(line) {
            self.on_whisper(whisper);
            return None;
        }
        if is_trade_accepted_line(line) {
            let ts = parse_client_log_timestamp(line).unwrap_or_else(Utc::now);
            return self.on_trade_accepted(ts, line, book);
        }
        None
    }
}

/// Flexible input schema for optional completed Merchant / Ange sales JSONL files.
#[derive(Debug, Clone, Deserialize)]
struct MerchantSaleEntry {
    #[serde(default, alias = "timestamp", alias = "sold_at", alias = "at_utc")]
    ts_utc: String,
    #[serde(default, alias = "item", alias = "name")]
    item_name: String,
    #[serde(default, alias = "qty", alias = "quantity")]
    item_qty: u32,
    #[serde(default, alias = "price", alias = "amount")]
    price_amount: f64,
    #[serde(default, alias = "currency")]
    price_currency: String,
    #[serde(default, alias = "buyer", alias = "seller")]
    player: String,
    #[serde(default)]
    side: Option<TradeSide>,
    #[serde(default)]
    div_value: Option<f64>,
    #[serde(default)]
    raw_line: Option<String>,
}

/// Import completed Merchant / Ange sales from an optional JSONL file into `trades_dest`.
///
/// Returns `Ok(0)` if `sales_jsonl_path` does not exist.
pub fn import_merchant_sales_jsonl(
    sales_jsonl_path: &Path,
    trades_dest: &Path,
    book: &PriceBook,
) -> Result<usize> {
    if !sales_jsonl_path.is_file() {
        return Ok(0);
    }
    let raw = std::fs::read_to_string(sales_jsonl_path).with_context(|| {
        format!(
            "failed to read merchant sales JSONL {}",
            sales_jsonl_path.display()
        )
    })?;
    let mut records = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<MerchantSaleEntry>(trimmed) else {
            continue;
        };
        if entry.item_name.trim().is_empty() || entry.price_amount <= 0.0 {
            continue;
        }
        let side = entry.side.unwrap_or(TradeSide::Sell);
        let qty = entry.item_qty.max(1);
        let curr_raw = if entry.price_currency.trim().is_empty() {
            "Divine Orb"
        } else {
            entry.price_currency.trim()
        };
        let (canonical_currency, computed_div, cpd, epd) =
            convert_price_to_div(entry.price_amount, curr_raw, book);
        let div_value = entry
            .div_value
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(computed_div);
        let ts_utc = if entry.ts_utc.trim().is_empty() {
            Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
        } else {
            entry.ts_utc.trim().to_string()
        };
        let player = if entry.player.trim().is_empty() {
            "Merchant".to_string()
        } else {
            entry.player.trim().to_string()
        };
        let id = TradeRecord::deterministic_id(
            &ts_utc,
            side,
            TradeSource::Merchant,
            &player,
            entry.item_name.trim(),
            qty,
            entry.price_amount,
            &canonical_currency,
        );
        records.push(TradeRecord {
            schema_version: TRADES_SCHEMA_VERSION,
            id,
            ts_utc,
            side,
            source: TradeSource::Merchant,
            player,
            item_name: entry.item_name.trim().to_string(),
            item_qty: qty,
            price_amount: entry.price_amount,
            price_currency: canonical_currency,
            div_value,
            chaos_per_div_at_time: cpd,
            ex_per_div_at_time: epd,
            duration_secs: None,
            raw_line: entry.raw_line.unwrap_or_else(|| trimmed.to_string()),
        });
    }
    append_trade_records_dedup(trades_dest, &records)
}

/// Scan the tail of `client_log_path` (up to [`CLIENT_LOG_SYNC_TAIL_BYTES`]), pair trade
/// whispers with `Trade accepted.`, also import optional `merchant_sales.jsonl` if present,
/// and append all newly confirmed trades idempotently to `<state_dir>/leagues/<slug>/trades.jsonl`.
pub fn sync_trades_from_client_log(
    client_log_path: &Path,
    league: &str,
    state_dir: &Path,
    book: &PriceBook,
) -> Result<TradeSyncReport> {
    let mut file = File::open(client_log_path)
        .with_context(|| format!("failed to open Client.txt at {}", client_log_path.display()))?;
    let file_len = file
        .metadata()
        .with_context(|| format!("failed to stat {}", client_log_path.display()))?
        .len();
    let start_offset = file_len.saturating_sub(CLIENT_LOG_SYNC_TAIL_BYTES);
    if start_offset > 0 {
        file.seek(SeekFrom::Start(start_offset))?;
    }
    let mut raw = Vec::with_capacity((file_len - start_offset) as usize);
    file.read_to_end(&mut raw)?;

    let slice = if start_offset > 0 {
        if let Some(first_nl) = raw.iter().position(|&b| b == b'\n') {
            &raw[first_nl + 1..]
        } else {
            &[]
        }
    } else {
        &raw[..]
    };

    let text = String::from_utf8_lossy(slice);
    let mut matcher = TradeWhisperMatcher::new((!league.trim().is_empty()).then_some(league));
    let mut scanned_lines = 0usize;
    let mut confirmed = Vec::new();
    for line in text.lines() {
        scanned_lines += 1;
        if let Some(rec) = matcher.feed_line(line, book) {
            confirmed.push(rec);
        }
    }

    let dest = trades_path(state_dir, league);
    let whisper_appended = append_trade_records_dedup(&dest, &confirmed)?;

    let merchant_file = merchant_sales_path(state_dir, league);
    let merchant_imported = import_merchant_sales_jsonl(&merchant_file, &dest, book)?;

    let total_trades = read_trades(&dest).len();
    Ok(TradeSyncReport {
        scanned_lines,
        matched_trades: confirmed.len(),
        merchant_imported,
        newly_appended: whisper_appended + merchant_imported,
        total_trades,
        trades_path: dest,
    })
}

/// Best-effort discovery of a local PoE2 `Client.txt` when the game window is not attached.
pub fn discover_client_log_path() -> Option<PathBuf> {
    if let Some(env_path) = std::env::var_os("POE2_CLIENT_TXT") {
        let p = PathBuf::from(env_path);
        if p.is_file() {
            return Some(p);
        }
    }
    let candidates = [
        r"C:\Program Files (x86)\Steam\steamapps\common\Path of Exile 2\logs\Client.txt",
        r"C:\Program Files\Grinding Gear Games\Path of Exile 2\logs\Client.txt",
        r"C:\Program Files (x86)\Grinding Gear Games\Path of Exile 2\logs\Client.txt",
        r"D:\SteamLibrary\steamapps\common\Path of Exile 2\logs\Client.txt",
        r"E:\SteamLibrary\steamapps\common\Path of Exile 2\logs\Client.txt",
        r"D:\Games\Path of Exile 2\logs\Client.txt",
        r"C:\Games\Path of Exile 2\logs\Client.txt",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}
