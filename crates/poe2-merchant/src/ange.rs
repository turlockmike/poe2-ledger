//! Live Ange Merchant Sales fetcher, 5-minute TTL atomic disk cache (`ange_sales.json`),
//! summary rollups (Today / 24h / Total / By Slot), and mtime-cached [`AngeSalesCache`].
//!
//! Fetches `GET https://www.pathofexile.com/api/trade2/history/{league}` using the user's
//! `POESESSID` cookie while cooperating with the shared cross-process `trade2_rate_limit.json`
//! pacing file.

#![forbid(unsafe_code)]

use crate::live_comps::{
    convert_price_to_div, format_price_label, load_trade2_rate_limit, strip_poe2_markup,
    url_encode_segment,
};
use crate::rate_limit::record_response_headers;
use crate::paths::{
    ANGE_HISTORY_RATE_LIMIT_FILENAME, LEAGUES_DIR_NAME, ange_history_rate_limit_path,
    ange_sales_path_under,
};
use crate::sheet::atomic_write_bytes;
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Current schema version for `ange_sales.json`.
pub const ANGE_SALES_SCHEMA_VERSION: u32 = 1;

/// Default disk-cache TTL in seconds (5 minutes).
pub const ANGE_SALES_CACHE_TTL_SECS: u64 = 300;

/// Default cooldown between filesystem `stat` checks in [`AngeSalesCache`].
pub const DEFAULT_ANGE_POLL_COOLDOWN: Duration = Duration::from_secs(2);

const ANGE_USER_AGENT: &str = "poe2-crafting-bench/2.0 (ange-sales)";
const ANGE_REFERER: &str = "https://www.pathofexile.com/trade2/history";

fn default_schema_version() -> u32 {
    ANGE_SALES_SCHEMA_VERSION
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_epoch_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Structured error type cleanly separating expired auth (`401`/`403`) from network/rate-limit errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AngeError {
    /// Session cookie was rejected (`401 Unauthorized` or `403 Forbidden`).
    AuthExpired(u16),
    /// GGG Trade2 rate-limit cooldown (`429 Too Many Requests`).
    RateLimited(u64),
    /// Other non-2xx HTTP response status.
    HttpStatus(u16, String),
    /// Transport / DNS / TLS / timeout failure.
    Network(String),
    /// Invalid or unexpected JSON payload.
    Parse(String),
    /// Disk cache write failure.
    Io(String),
}

impl AngeError {
    /// Returns `true` if the failure is due to an expired or invalid `POESESSID`.
    pub fn is_auth_expired(&self) -> bool {
        matches!(self, Self::AuthExpired(_))
    }
}

impl fmt::Display for AngeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AuthExpired(code) => {
                write!(f, "PoE session expired or unauthorized (HTTP {code})")
            }
            Self::RateLimited(secs) => write!(f, "Trade2 rate limit cooldown ({secs}s remaining)"),
            Self::HttpStatus(code, body) => write!(f, "Trade2 history HTTP {code}: {body}"),
            Self::Network(msg) => write!(f, "Trade2 network error: {msg}"),
            Self::Parse(msg) => write!(f, "Trade2 history JSON parse error: {msg}"),
            Self::Io(msg) => write!(f, "Ange cache I/O error: {msg}"),
        }
    }
}

impl std::error::Error for AngeError {}

fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn is_zero_f64(v: &f64) -> bool {
    !v.is_finite() || *v <= 0.0
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// One completed Ange Merchant sale from `/api/trade2/history/{league}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AngeSale {
    pub id: String,
    pub time_utc: String,
    pub item_name: String,
    pub base_type: String,
    pub slot_label: String,
    pub ilvl: u8,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rarity: String,
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub sockets: u8,
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub quality: u8,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub energy_shield: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub armour: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub evasion: u32,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub weapon_dps: f64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub corrupted: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub fractured: bool,
    pub price_amount: f64,
    pub price_currency: String,
    pub price_label: String,
    pub price_div: f64,
    #[serde(default)]
    pub mods: Vec<String>,
}

impl AngeSale {
    /// Parse `time_utc` as a UTC `DateTime`.
    pub fn parsed_time(&self) -> Option<DateTime<Utc>> {
        DateTime::parse_from_rfc3339(self.time_utc.trim())
            .ok()
            .map(|dt| dt.with_timezone(&Utc))
    }

    /// Display title combining rare/unique `item_name` and `base_type`.
    pub fn display_title(&self) -> String {
        let name = self.item_name.trim();
        let base = self.base_type.trim();
        if !name.is_empty() && !base.is_empty() && !name.eq_ignore_ascii_case(base) {
            format!("{name} ({base})")
        } else if !name.is_empty() {
            name.to_string()
        } else {
            base.to_string()
        }
    }
}

/// On-disk `ange_sales.json` snapshot for a league.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AngeSalesSnapshot {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub fetched_at_utc: String,
    #[serde(default)]
    pub fetched_at_epoch_s: u64,
    pub league: String,
    pub chaos_per_div: f64,
    pub ex_per_div: f64,
    #[serde(default)]
    pub sales: Vec<AngeSale>,
}

impl AngeSalesSnapshot {
    /// Summarize Today / Last 24h / Total / By-Slot totals relative to `now_utc`.
    pub fn summarize(&self, now_utc: DateTime<Utc>) -> AngeSalesSummary {
        summarize_ange_sales(&self.sales, now_utc)
    }
}

/// Aggregated Ange sales KPIs and per-slot revenue breakdown.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AngeSalesSummary {
    pub today_div: f64,
    pub today_count: usize,
    pub h24_div: f64,
    pub h24_count: usize,
    pub total_div: f64,
    pub total_count: usize,
    /// `(slot_label, sale_count, total_div)` sorted by `total_div` descending.
    pub by_slot: Vec<(String, usize, f64)>,
}

impl AngeSalesSummary {
    /// Highest-revenue slot `(slot_label, count, total_div)` if any sales exist.
    pub fn top_slot(&self) -> Option<&(String, usize, f64)> {
        self.by_slot.first()
    }
}

/// Summarize a slice of [`AngeSale`] entries into Today / Last 24h / Total / By-Slot rollups.
pub fn summarize_ange_sales(sales: &[AngeSale], now_utc: DateTime<Utc>) -> AngeSalesSummary {
    let today_date = now_utc.date_naive();
    let cutoff_24h = now_utc - ChronoDuration::hours(24);

    let mut today_div = 0.0;
    let mut today_count = 0usize;
    let mut h24_div = 0.0;
    let mut h24_count = 0usize;
    let mut total_div = 0.0;
    let mut slot_map: HashMap<String, (usize, f64)> = HashMap::new();

    for sale in sales {
        let div = if sale.price_div.is_finite() && sale.price_div > 0.0 {
            sale.price_div
        } else {
            0.0
        };
        total_div += div;

        if let Some(dt) = sale.parsed_time() {
            if dt.date_naive() == today_date {
                today_div += div;
                today_count += 1;
            }
            if dt >= cutoff_24h {
                h24_div += div;
                h24_count += 1;
            }
        }

        let slot = if sale.slot_label.trim().is_empty() {
            "Other".to_string()
        } else {
            sale.slot_label.trim().to_string()
        };
        let entry = slot_map.entry(slot).or_insert((0, 0.0));
        entry.0 += 1;
        entry.1 += div;
    }

    let mut by_slot: Vec<(String, usize, f64)> = slot_map
        .into_iter()
        .map(|(k, (cnt, d))| (k, cnt, round4(d)))
        .collect();
    by_slot.sort_by(|a, b| {
        b.2.total_cmp(&a.2)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.0.cmp(&b.0))
    });

    AngeSalesSummary {
        today_div: round4(today_div),
        today_count,
        h24_div: round4(h24_div),
        h24_count,
        total_div: round4(total_div),
        total_count: sales.len(),
        by_slot,
    }
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() * 0.0001
}

fn parse_time_field(val: Option<&serde_json::Value>) -> String {
    let Some(v) = val else {
        return String::new();
    };
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
            return dt.with_timezone(&Utc).format("%Y-%m-%dT%H:%M:%SZ").to_string();
        }
        return trimmed.to_string();
    }
    if let Some(ts) = v.as_i64()
        && let Some(dt) = DateTime::<Utc>::from_timestamp(ts, 0)
    {
        return dt.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    }
    String::new()
}

/// Infer a clean human-readable equipment/item slot label from a GGG Trade2 item JSON object.
pub fn infer_slot_label(item: &serde_json::Value) -> String {
    if let Some(ext) = item.get("extended") {
        let cat = ext
            .get("category")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let sub = ext
            .get("subcategories")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let from_sub = match sub.as_str() {
            "boots" => Some("Boots"),
            "gloves" => Some("Gloves"),
            "helmet" => Some("Helmet"),
            "chest" => Some("Body Armour"),
            "focus" => Some("Focus"),
            "shield" | "towershield" | "crestshield" | "targe" | "buckler" => Some("Shield"),
            "quiver" => Some("Quiver"),
            "ring" => Some("Ring"),
            "amulet" => Some("Amulet"),
            "belt" => Some("Belt"),
            "wand" => Some("Wand"),
            "sceptre" => Some("Sceptre"),
            "warstaff" => Some("Quarterstaff"),
            "staff" => Some("Staff"),
            "bow" => Some("Bow"),
            "crossbow" => Some("Crossbow"),
            "spear" => Some("Spear"),
            "dagger" => Some("Dagger"),
            "claw" => Some("Claw"),
            "flail" => Some("Flail"),
            "talisman" => Some("Talisman"),
            "onesword" | "twosword" => Some("Sword"),
            "oneaxe" | "twoaxe" => Some("Axe"),
            "onemace" | "twomace" => Some("Mace"),
            "charm" => Some("Charm"),
            "life" | "mana" => Some("Flask"),
            _ => None,
        };
        if let Some(lbl) = from_sub {
            return lbl.to_string();
        }
        let from_cat = match cat.as_str() {
            "jewels" | "jewel" => Some("Jewel"),
            "currency" => Some("Currency"),
            "maps" | "map" => Some("Waystone"),
            "flasks" | "flask" => Some("Flask"),
            "gems" | "gem" => Some("Gem"),
            "armour" => Some("Armour"),
            "weapons" | "weapon" => Some("Weapon"),
            "accessories" | "accessory" => Some("Accessory"),
            _ => None,
        };
        if let Some(lbl) = from_cat {
            return lbl.to_string();
        }
    }

    let base = item
        .get("baseType")
        .or_else(|| item.get("typeLine"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if base.contains("sandal")
        || base.contains("boot")
        || base.contains("greave")
        || base.contains("slipper")
        || base.contains("shoe")
        || base.contains("legging")
    {
        "Boots".to_string()
    } else if base.contains("glove")
        || base.contains("mitt")
        || base.contains("gauntlet")
        || base.contains("bracer")
        || base.contains("wrap")
        || base.contains("cuff")
    {
        "Gloves".to_string()
    } else if base.contains("tiara")
        || base.contains("circlet")
        || base.contains("crown")
        || base.contains("mask")
        || base.contains("helm")
        || base.contains("hood")
        || base.contains("cap")
        || base.contains("visage")
    {
        "Helmet".to_string()
    } else if base.contains("focus") {
        "Focus".to_string()
    } else if base.contains("shield") || base.contains("buckler") || base.contains("targe") {
        "Shield".to_string()
    } else if base.contains("quiver") {
        "Quiver".to_string()
    } else if base.contains("ring") {
        "Ring".to_string()
    } else if base.contains("amulet") {
        "Amulet".to_string()
    } else if base.contains("belt") || base.contains("sash") {
        "Belt".to_string()
    } else if base.contains("wand") {
        "Wand".to_string()
    } else if base.contains("sceptre") {
        "Sceptre".to_string()
    } else if base.contains("quarterstaff") {
        "Quarterstaff".to_string()
    } else if base.contains("staff") {
        "Staff".to_string()
    } else if base.contains("crossbow") {
        "Crossbow".to_string()
    } else if base.contains("bow") {
        "Bow".to_string()
    } else if base.contains("spear") {
        "Spear".to_string()
    } else if base.contains("jewel") || base.contains("time-lost") {
        "Jewel".to_string()
    } else if base.contains("waystone") {
        "Waystone".to_string()
    } else if base.contains("tablet") {
        "Tablet".to_string()
    } else if base.contains("robe")
        || base.contains("vestment")
        || base.contains("armour")
        || base.contains("garb")
        || base.contains("coat")
        || base.contains("plate")
        || base.contains("cuirass")
        || base.contains("raiment")
        || base.contains("jacket")
        || base.contains("mantle")
        || base.contains("regalia")
    {
        "Body Armour".to_string()
    } else {
        "Other".to_string()
    }
}

fn extract_item_mods(item: &serde_json::Value) -> Vec<String> {
    let mut mods = Vec::new();
    for (field, tag) in [
        ("desecratedMods", Some("desec")),
        ("fracturedMods", Some("frac")),
        ("craftedMods", Some("craft")),
        ("explicitMods", None),
        ("implicitMods", Some("imp")),
    ] {
        if let Some(arr) = item.get(field).and_then(|v| v.as_array()) {
            for mv in arr {
                let raw_opt = mv
                    .as_str()
                    .or_else(|| mv.get("description").and_then(|d| d.as_str()));
                if let Some(raw) = raw_opt {
                    let clean = strip_poe2_markup(raw).replace('\n', " / ");
                    let trimmed = clean.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let line = match tag {
                        Some(t) => format!("{trimmed} ({t})"),
                        None => trimmed.to_string(),
                    };
                    mods.push(line);
                }
            }
        }
    }
    mods
}

fn parse_property_number(val_str: &str) -> Option<f64> {
    let mut buf = String::new();
    let mut started = false;
    let mut has_dot = false;
    for ch in val_str.chars() {
        if ch.is_ascii_digit() {
            buf.push(ch);
            started = true;
        } else if started && ch == ',' {
            continue;
        } else if started && ch == '.' && !has_dot {
            buf.push(ch);
            has_dot = true;
        } else if started {
            break;
        }
    }
    if buf.is_empty() {
        return None;
    }
    buf.trim_end_matches('.')
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
}

fn parse_property_damage_midpoint(val_str: &str) -> Option<f64> {
    let trimmed = val_str.trim();
    let sep = trimmed.find('-').or_else(|| trimmed.find('–'))?;
    let sep_len = trimmed[sep..].chars().next()?.len_utf8();
    let lo = parse_property_number(&trimmed[..sep])?;
    let hi = parse_property_number(&trimmed[sep + sep_len..])?;
    let mid = 0.5 * (lo + hi);
    (mid.is_finite() && mid > 0.0).then_some(mid)
}

#[derive(Default)]
struct ExtractedItemStats {
    sockets: u8,
    quality: u8,
    energy_shield: u32,
    armour: u32,
    evasion: u32,
    weapon_dps: f64,
    corrupted: bool,
    fractured: bool,
}

fn extract_item_stats(item: &serde_json::Value) -> ExtractedItemStats {
    let mut out = ExtractedItemStats {
        sockets: item
            .get("sockets")
            .and_then(|v| v.as_array())
            .map(|arr| arr.len().min(u8::MAX as usize) as u8)
            .unwrap_or(0),
        corrupted: item
            .get("corrupted")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        fractured: item
            .get("fractured")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || item
                .get("fracturedMods")
                .and_then(|v| v.as_array())
                .is_some_and(|a| !a.is_empty()),
        ..Default::default()
    };

    if let Some(ext) = item.get("extended") {
        if let Some(v) = ext.get("es").and_then(|v| v.as_f64())
            && v.is_finite()
            && v > 0.0
        {
            out.energy_shield = v.round().clamp(0.0, u32::MAX as f64) as u32;
        }
        if let Some(v) = ext.get("ar").and_then(|v| v.as_f64())
            && v.is_finite()
            && v > 0.0
        {
            out.armour = v.round().clamp(0.0, u32::MAX as f64) as u32;
        }
        if let Some(v) = ext.get("ev").and_then(|v| v.as_f64())
            && v.is_finite()
            && v > 0.0
        {
            out.evasion = v.round().clamp(0.0, u32::MAX as f64) as u32;
        }
        if let Some(dps) = ext.get("dps").and_then(|v| v.as_f64())
            && dps.is_finite()
            && dps > 0.0
        {
            out.weapon_dps = round4(dps);
        } else {
            let pdps = ext
                .get("pdps")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(0.0);
            let edps = ext
                .get("edps")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(0.0);
            if pdps + edps > 0.0 {
                out.weapon_dps = round4(pdps + edps);
            }
        }
    }

    if let Some(props) = item.get("properties").and_then(|v| v.as_array()) {
        let mut total_avg_hit = 0.0_f64;
        let mut aps = 0.0_f64;
        for prop in props {
            let raw_name = prop.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let pname = strip_poe2_markup(raw_name);
            let pname_low = pname.trim().trim_end_matches(':').trim().to_ascii_lowercase();
            let values_arr = prop.get("values").and_then(|v| v.as_array());

            if out.weapon_dps <= 0.0
                && matches!(
                    pname_low.as_str(),
                    "physical damage"
                        | "elemental damage"
                        | "fire damage"
                        | "cold damage"
                        | "lightning damage"
                        | "chaos damage"
                )
            {
                if let Some(arr) = values_arr {
                    for pair in arr {
                        let Some(s) = pair
                            .as_array()
                            .and_then(|p| p.first())
                            .and_then(|v| v.as_str())
                        else {
                            continue;
                        };
                        let range_parts = if s.matches(['-', '–']).count() > 1 {
                            s.split(", ").collect::<Vec<_>>()
                        } else {
                            vec![s]
                        };
                        for part in range_parts {
                            if let Some(mid) = parse_property_damage_midpoint(part) {
                                total_avg_hit += mid;
                            }
                        }
                    }
                }
                continue;
            }

            let val_str = values_arr
                .and_then(|arr| arr.first())
                .and_then(|pair| pair.as_array())
                .and_then(|pair| pair.first())
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .trim();
            if val_str.is_empty() {
                continue;
            }
            let Some(num) = parse_property_number(val_str) else {
                continue;
            };
            if pname_low == "quality"
                || pname_low.starts_with("quality ")
                || pname_low.starts_with("quality(")
            {
                let q = num.round().clamp(0.0, u8::MAX as f64) as u8;
                if q > out.quality {
                    out.quality = q;
                }
            } else if pname_low == "energy shield" && out.energy_shield == 0 {
                out.energy_shield = num.round().clamp(0.0, u32::MAX as f64) as u32;
            } else if pname_low == "armour" && out.armour == 0 {
                out.armour = num.round().clamp(0.0, u32::MAX as f64) as u32;
            } else if pname_low == "evasion rating" && out.evasion == 0 {
                out.evasion = num.round().clamp(0.0, u32::MAX as f64) as u32;
            } else if pname_low == "attacks per second" && out.weapon_dps <= 0.0 {
                aps = num;
            }
        }
        if out.weapon_dps <= 0.0 && total_avg_hit > 0.0 && aps > 0.0 {
            out.weapon_dps = round4(total_avg_hit * aps);
        }
    }

    out
}

/// Parse a raw `/api/trade2/history/{league}` JSON payload into an [`AngeSalesSnapshot`].
pub fn parse_ange_history_json(
    raw: &serde_json::Value,
    league: &str,
    ex_per_div: f64,
    chaos_per_div: f64,
    now_utc: DateTime<Utc>,
) -> AngeSalesSnapshot {
    let eff_cpd = if chaos_per_div.is_finite() && chaos_per_div > 0.0 {
        chaos_per_div
    } else {
        25.0
    };
    let eff_epd = if ex_per_div.is_finite() && ex_per_div > 0.0 {
        ex_per_div
    } else {
        100.0
    };

    let mut sales = Vec::new();
    if let Some(rows) = raw.get("result").and_then(|v| v.as_array()) {
        for (idx, row) in rows.iter().enumerate() {
            let item = row.get("item").unwrap_or(&serde_json::Value::Null);
            let price = row.get("price").unwrap_or(&serde_json::Value::Null);

            let amount = price.get("amount").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let currency = price
                .get("currency")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let price_div = if amount.is_finite() && amount > 0.0 && !currency.is_empty() {
                convert_price_to_div(amount, &currency, eff_cpd, eff_epd)
                    .map(round4)
                    .unwrap_or(0.0)
            } else {
                0.0
            };
            let price_label = if amount.is_finite() && amount > 0.0 && !currency.is_empty() {
                format_price_label(amount, &currency)
            } else {
                "—".to_string()
            };

            let time_utc = parse_time_field(row.get("time"));
            let item_name = item
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let base_type = item
                .get("baseType")
                .or_else(|| item.get("typeLine"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let id = row
                .get("item_id")
                .or_else(|| item.get("id"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| format!("{time_utc}:{item_name}:{base_type}:{idx}"));
            let ilvl = item.get("ilvl").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
            let rarity = match item.get("frameType").and_then(|v| v.as_u64()) {
                Some(0) => "Normal",
                Some(1) => "Magic",
                Some(2) | Some(13) => "Rare",
                Some(3) => "Unique",
                _ => "",
            }
            .to_string();
            let slot_label = infer_slot_label(item);
            let mods = extract_item_mods(item);
            let stats = extract_item_stats(item);

            sales.push(AngeSale {
                id,
                time_utc,
                item_name,
                base_type,
                slot_label,
                ilvl,
                rarity,
                sockets: stats.sockets,
                quality: stats.quality,
                energy_shield: stats.energy_shield,
                armour: stats.armour,
                evasion: stats.evasion,
                weapon_dps: stats.weapon_dps,
                corrupted: stats.corrupted,
                fractured: stats.fractured,
                price_amount: amount,
                price_currency: currency,
                price_label,
                price_div,
                mods,
            });
        }
    }

    // Newest first (RFC3339 UTC sorts lexicographically).
    sales.sort_by(|a, b| b.time_utc.cmp(&a.time_utc));

    AngeSalesSnapshot {
        schema_version: ANGE_SALES_SCHEMA_VERSION,
        fetched_at_utc: now_utc.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        fetched_at_epoch_s: now_utc.timestamp().max(0) as u64,
        league: league.to_string(),
        chaos_per_div: eff_cpd,
        ex_per_div: eff_epd,
        sales,
    }
}

fn merge_ange_sale(prev: &AngeSale, mut fresh: AngeSale) -> AngeSale {
    if fresh.rarity.is_empty() && !prev.rarity.is_empty() {
        fresh.rarity = prev.rarity.clone();
    }
    if fresh.sockets == 0 && prev.sockets > 0 {
        fresh.sockets = prev.sockets;
    }
    if fresh.quality == 0 && prev.quality > 0 {
        fresh.quality = prev.quality;
    }
    if fresh.energy_shield == 0 && prev.energy_shield > 0 {
        fresh.energy_shield = prev.energy_shield;
    }
    if fresh.armour == 0 && prev.armour > 0 {
        fresh.armour = prev.armour;
    }
    if fresh.evasion == 0 && prev.evasion > 0 {
        fresh.evasion = prev.evasion;
    }
    if (!fresh.weapon_dps.is_finite() || fresh.weapon_dps <= 0.0)
        && prev.weapon_dps.is_finite()
        && prev.weapon_dps > 0.0
    {
        fresh.weapon_dps = prev.weapon_dps;
    }
    fresh.corrupted |= prev.corrupted;
    fresh.fractured |= prev.fractured;
    if fresh.mods.is_empty() && !prev.mods.is_empty() {
        fresh.mods = prev.mods.clone();
    }
    if (fresh.slot_label.is_empty() || fresh.slot_label == "Other")
        && !prev.slot_label.is_empty()
        && prev.slot_label != "Other"
    {
        fresh.slot_label = prev.slot_label.clone();
    }
    fresh
}

/// Merge a freshly fetched [`AngeSalesSnapshot`] with an existing cached snapshot for the same
/// league:
/// - Matching sale IDs are replaced with the fresh enriched fields (`sockets`, `quality`,
///   `energy_shield`, `armour`, `evasion`, `weapon_dps`, `corrupted`, `fractured`, `rarity`)
///   so re-fetching automatically backfills legacy `0`-field records without discarding any
///   already-populated fields.
/// - Older cached sales from the same league that have rolled off GGG's recent history window
///   are preserved.
/// - Snapshots from a different league are never mixed.
pub fn merge_ange_sales_cache(
    existing: Option<&AngeSalesSnapshot>,
    mut fresh: AngeSalesSnapshot,
) -> AngeSalesSnapshot {
    let Some(prev) = existing.filter(|p| p.league.eq_ignore_ascii_case(fresh.league.trim())) else {
        return fresh;
    };

    let mut by_id: HashMap<String, AngeSale> = HashMap::with_capacity(prev.sales.len() + fresh.sales.len());
    for old_sale in &prev.sales {
        by_id
            .entry(old_sale.id.clone())
            .or_insert_with(|| old_sale.clone());
    }
    for new_sale in fresh.sales {
        let id = new_sale.id.clone();
        if let Some(old_sale) = by_id.get(&id) {
            let merged = merge_ange_sale(old_sale, new_sale);
            by_id.insert(id, merged);
        } else {
            by_id.insert(id, new_sale);
        }
    }

    let mut merged_sales: Vec<AngeSale> = by_id.into_values().collect();
    merged_sales.sort_by(|a, b| b.time_utc.cmp(&a.time_utc).then_with(|| a.id.cmp(&b.id)));
    fresh.sales = merged_sales;
    fresh
}

/// Load a previously saved [`AngeSalesSnapshot`] from `cache_path`.
pub fn load_ange_sales_cache(cache_path: &Path) -> Option<AngeSalesSnapshot> {
    let raw = fs::read_to_string(cache_path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Atomically persist an [`AngeSalesSnapshot`] to `cache_path`.
pub fn save_ange_sales_cache_atomic(
    cache_path: &Path,
    snapshot: &AngeSalesSnapshot,
) -> Result<(), AngeError> {
    let bytes = serde_json::to_vec_pretty(snapshot)
        .map_err(|e| AngeError::Io(format!("serialize ange_sales.json: {e}")))?;
    atomic_write_bytes(cache_path, &bytes)
        .map_err(|e| AngeError::Io(format!("write {}: {e}", cache_path.display())))
}

/// Check whether a cached [`AngeSalesSnapshot`] matches `league` and is still within `ttl_secs`.
pub fn is_ange_cache_fresh(
    snap: &AngeSalesSnapshot,
    league: &str,
    now_epoch_s: u64,
    ttl_secs: u64,
) -> bool {
    if !snap.league.eq_ignore_ascii_case(league.trim()) {
        return false;
    }
    let ts = if snap.fetched_at_epoch_s > 0 {
        snap.fetched_at_epoch_s
    } else {
        DateTime::parse_from_rfc3339(snap.fetched_at_utc.trim())
            .ok()
            .map(|dt| dt.timestamp().max(0) as u64)
            .unwrap_or(0)
    };
    ts > 0 && now_epoch_s.saturating_sub(ts) <= ttl_secs
}

fn history_rate_limit_path(cache_path: &Path) -> PathBuf {
    cache_path
        .parent()
        .map(ange_history_rate_limit_path)
        .unwrap_or_else(|| PathBuf::from(ANGE_HISTORY_RATE_LIMIT_FILENAME))
}

/// Waits up to this long are slept through; anything longer is reported as a cooldown.
const HISTORY_MAX_PACING_SLEEP_MS: u64 = 5_000;

/// The latest time any league's `ange_history_rate_limit.json` allows the next history call.
///
/// GGG counts these calls per account, not per league, so a cooldown met in one league also holds
/// for the others. Every league keeps writing its own file, and this reads all of them. A file that
/// is missing or unreadable says nothing about the others, so it is skipped.
fn history_allowed_at_ms(cache_path: &Path) -> u64 {
    let own = history_rate_limit_path(cache_path);
    let leagues_dir = cache_path
        .parent()
        .and_then(Path::parent)
        .filter(|dir| dir.file_name().is_some_and(|name| name == LEAGUES_DIR_NAME));
    let siblings = leagues_dir
        .and_then(|dir| fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| ange_history_rate_limit_path(&entry.path()));
    std::iter::once(own)
        .chain(siblings)
        .map(|path| {
            let rl = load_trade2_rate_limit(&path);
            rl.retry_after_epoch_ms.max(rl.next_allowed_epoch_ms)
        })
        .max()
        .unwrap_or(0)
}

/// Seconds until `/api/trade2/history` may be called again, or `None` when a call can go ahead.
/// Covers cooldowns met in any league.
///
/// Check this before opening the sign-in browser: verifying a session needs that endpoint, so
/// the window could not succeed during a cooldown. Performs no network I/O.
pub fn ange_history_cooldown_remaining_secs(cache_path: &Path) -> Option<u64> {
    let rem_ms = history_allowed_at_ms(cache_path).saturating_sub(now_epoch_millis());
    (rem_ms > HISTORY_MAX_PACING_SLEEP_MS).then(|| rem_ms.div_ceil(1000))
}

fn check_rate_limit_before_history(cache_path: &Path) -> Result<(), AngeError> {
    let rem_ms = history_allowed_at_ms(cache_path).saturating_sub(now_epoch_millis());
    if rem_ms > HISTORY_MAX_PACING_SLEEP_MS {
        return Err(AngeError::RateLimited(rem_ms.div_ceil(1000)));
    }
    std::thread::sleep(Duration::from_millis(rem_ms));
    Ok(())
}

/// Fetch live Ange Merchant sales for `league`, honoring a 5-minute TTL disk cache at `cache_path`.
pub fn fetch_ange_sales(
    league: &str,
    poe_sid: &str,
    ex_per_div: f64,
    chaos_per_div: f64,
    cache_path: &Path,
) -> Result<AngeSalesSnapshot, AngeError> {
    fetch_ange_sales_with_options(league, poe_sid, ex_per_div, chaos_per_div, cache_path, false)
}

/// Fetch live Ange Merchant sales for `league` with optional `force` bypass of the 5-minute cache.
pub fn fetch_ange_sales_with_options(
    league: &str,
    poe_sid: &str,
    ex_per_div: f64,
    chaos_per_div: f64,
    cache_path: &Path,
    force: bool,
) -> Result<AngeSalesSnapshot, AngeError> {
    let eff_league = if league.trim().is_empty() {
        "Standard"
    } else {
        league.trim()
    };
    let sid = poe_sid.trim();
    if sid.is_empty() {
        return Err(AngeError::AuthExpired(401));
    }

    if !force
        && let Some(cached) = load_ange_sales_cache(cache_path)
        && is_ange_cache_fresh(&cached, eff_league, now_epoch_secs(), ANGE_SALES_CACHE_TTL_SECS)
    {
        return Ok(cached);
    }

    // Isolate GGG's `trade-history` policy (`15:10800:3600`) in its own rate-limit file so a
    // history cooldown NEVER blocks unrelated `trade-search` / `trade-fetch` calls!
    check_rate_limit_before_history(cache_path)?;
    let rl_path = history_rate_limit_path(cache_path);

    let league_enc = url_encode_segment(eff_league);
    let url = format!("https://www.pathofexile.com/api/trade2/history/{league_enc}");
    let cookie_hdr = format!("POESESSID={sid}");

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .build()
        .new_agent();

    let mut resp = agent
        .get(&url)
        .header("Cookie", &cookie_hdr)
        .header("Referer", ANGE_REFERER)
        .header("Accept", "application/json")
        .header("User-Agent", ANGE_USER_AGENT)
        .call()
        .map_err(|e| AngeError::Network(e.to_string()))?;

    let status = resp.status().as_u16();
    let (ra_opt, _pace_ms) = record_response_headers(&rl_path, resp.headers(), status == 429);
    if status == 429 {
        let ra_secs = ra_opt.unwrap_or(60).max(1);
        return Err(AngeError::RateLimited(ra_secs));
    }

    if status == 401 || status == 403 {
        return Err(AngeError::AuthExpired(status));
    }
    if status >= 400 {
        let body = resp.body_mut().read_to_string().unwrap_or_default();
        let snippet: String = body.chars().take(200).collect();
        return Err(AngeError::HttpStatus(status, snippet));
    }

    let raw_json: serde_json::Value = resp
        .body_mut()
        .read_json()
        .map_err(|e| AngeError::Parse(e.to_string()))?;
    require_result_array(&raw_json)?;

    let prev = load_ange_sales_cache(cache_path);
    let snapshot = merge_ange_sales_cache(
        prev.as_ref(),
        parse_ange_history_json(
            &raw_json,
            eff_league,
            ex_per_div,
            chaos_per_div,
            Utc::now(),
        ),
    );
    save_ange_sales_cache_atomic(cache_path, &snapshot)?;
    Ok(snapshot)
}

/// Reject an HTTP `200` without a `"result"` array, so an unexpected reply neither counts as a
/// signed-in session nor replaces the saved sales with an empty list.
fn require_result_array(raw: &serde_json::Value) -> Result<(), AngeError> {
    if raw.get("result").is_some_and(|r| r.is_array()) {
        Ok(())
    } else {
        Err(AngeError::Parse("response has no \"result\" array".into()))
    }
}

/// Check a candidate `POESESSID` with one `/api/trade2/history/{league}` call, and save the sales
/// it returns to `cache_path`.
///
/// GGG allows 15 of these calls per 3 hours and locks the account out for an hour after that.
/// This records `ange_history_rate_limit.json`, and makes no call during a cooldown met in any league.
/// Afterwards read the sales with `force = false`, so signing in costs one call instead of two.
pub fn verify_and_cache_ange_session(
    league: &str,
    poe_sid: &str,
    ex_per_div: f64,
    chaos_per_div: f64,
    cache_path: &Path,
) -> bool {
    session_accepted(&fetch_ange_sales_with_options(
        league,
        poe_sid,
        ex_per_div,
        chaos_per_div,
        cache_path,
        true,
    ))
}

/// GGG accepted the session. Failing to save the sales afterwards does not change that, and
/// treating it as a rejection would spend another call on every retry.
fn session_accepted(res: &Result<AngeSalesSnapshot, AngeError>) -> bool {
    matches!(res, Ok(_) | Err(AngeError::Io(_)))
}

/// Mtime-cached loader for per-league `ange_sales.json` so idle UI frames perform zero disk I/O.
#[derive(Debug)]
pub struct AngeSalesCache {
    league: String,
    path: Option<PathBuf>,
    mtime: Option<SystemTime>,
    last_check: Option<Instant>,
    cooldown: Duration,
    snapshot: Option<AngeSalesSnapshot>,
}

impl Default for AngeSalesCache {
    fn default() -> Self {
        Self::new()
    }
}

impl AngeSalesCache {
    pub fn new() -> Self {
        Self {
            league: String::new(),
            path: None,
            mtime: None,
            last_check: None,
            cooldown: DEFAULT_ANGE_POLL_COOLDOWN,
            snapshot: None,
        }
    }

    pub fn ensure_loaded(&mut self, state_dir: &Path, league: &str, force: bool) -> bool {
        let league_changed = self.league != league;
        if !force
            && !league_changed
            && let Some(prev) = self.last_check
            && prev.elapsed() < self.cooldown
        {
            return false;
        }
        self.last_check = Some(Instant::now());
        if league_changed {
            self.league = league.to_string();
            self.mtime = None;
            self.snapshot = None;
        }

        let target = ange_sales_path_under(state_dir, league);
        self.path = Some(target.clone());
        let cur_mtime = fs::metadata(&target).ok().and_then(|m| m.modified().ok());
        if !force && cur_mtime == self.mtime && !league_changed {
            return false;
        }
        self.mtime = cur_mtime;
        self.snapshot = cur_mtime.and_then(|_| load_ange_sales_cache(&target));
        true
    }

    pub fn snapshot(&self) -> Option<&AngeSalesSnapshot> {
        self.snapshot.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    const SAMPLE_ANGE_HISTORY_JSON: &str = r#"{
        "result": [
            {
                "item_id": "sale-1",
                "time": "2026-12-19T14:30:00Z",
                "price": { "amount": 12, "currency": "divine" },
                "item": {
                    "id": "it-1",
                    "name": "Ghoul Road",
                    "baseType": "Sekhema Sandals",
                    "ilvl": 82,
                    "extended": { "category": "armour", "subcategories": ["boots"] },
                    "explicitMods": [
                        "35% increased [MovementSpeed|Movement Speed]",
                        "+42% to Fire Resistance"
                    ],
                    "desecratedMods": [
                        "+24% to Chaos Resistance"
                    ]
                }
            },
            {
                "item_id": "sale-2",
                "time": "2026-12-19T02:15:00Z",
                "price": { "amount": 50, "currency": "chaos" },
                "item": {
                    "id": "it-2",
                    "name": "Bramble Song",
                    "baseType": "Tasalian Focus",
                    "ilvl": 81,
                    "extended": { "category": "armour", "subcategories": ["focus"] },
                    "explicitMods": [
                        "+2 to Level of all Spell Skills",
                        "80% increased Spell Damage"
                    ]
                }
            },
            {
                "item_id": "sale-3",
                "time": "2026-12-18T20:00:00Z",
                "price": { "amount": 250, "currency": "exalted" },
                "item": {
                    "id": "it-3",
                    "name": "Storm Tread",
                    "baseType": "Bound Sandals",
                    "ilvl": 82,
                    "explicitMods": ["30% increased Movement Speed"]
                }
            },
            {
                "item_id": "sale-4",
                "time": 1797400000,
                "price": { "amount": 5, "currency": "divine" },
                "item": {
                    "id": "it-4",
                    "frameType": 3,
                    "name": "Dread Loop",
                    "baseType": "Amethyst Ring",
                    "ilvl": 80,
                    "extended": { "category": "accessories", "subcategories": ["ring"] },
                    "explicitMods": ["+35 to Spirit"]
                }
            }
        ]
    }"#;

    #[test]
    fn parses_real_trade2_history_and_summarizes_rollups() {
        let raw: serde_json::Value =
            serde_json::from_str(SAMPLE_ANGE_HISTORY_JSON).expect("parse sample json");
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 16, 0, 0).unwrap();

        // 1 div = 25 chaos, 1 div = 100 exalted
        let snap = parse_ange_history_json(&raw, "Conquerors of Wraeclast", 100.0, 25.0, now);
        assert_eq!(snap.league, "Conquerors of Wraeclast");
        assert_eq!(snap.sales.len(), 4);

        // Newest first
        assert_eq!(snap.sales[0].id, "sale-1");
        assert_eq!(snap.sales[0].slot_label, "Boots");
        assert!((snap.sales[0].price_div - 12.0).abs() < 1e-6);
        assert_eq!(snap.sales[0].price_label, "12d");
        // Bracket markup stripped + desecrated tagged
        assert!(snap.sales[0].mods.iter().any(|m| m == "35% increased Movement Speed"));
        assert!(snap.sales[0].mods.iter().any(|m| m == "+24% to Chaos Resistance (desec)"));

        // Chaos conversion: 50c / 25 = 2.0d
        assert_eq!(snap.sales[1].id, "sale-2");
        assert_eq!(snap.sales[1].slot_label, "Focus");
        assert!((snap.sales[1].price_div - 2.0).abs() < 1e-6);
        assert_eq!(snap.sales[1].price_label, "50c");

        // Exalt conversion + baseType fallback slot inference: 250ex / 100 = 2.5d
        assert_eq!(snap.sales[2].id, "sale-3");
        assert_eq!(snap.sales[2].slot_label, "Boots");
        assert!((snap.sales[2].price_div - 2.5).abs() < 1e-6);
        assert_eq!(snap.sales[2].price_label, "250ex");

        // Numeric unix epoch timestamp parsed cleanly + frameType -> rarity
        assert_eq!(snap.sales[3].id, "sale-4");
        assert_eq!(snap.sales[3].slot_label, "Ring");
        assert_eq!(snap.sales[3].rarity, "Unique");
        assert!(!snap.sales[3].time_utc.is_empty());

        let summary = snap.summarize(now);
        // Today (2026-12-19): sale-1 (12d) + sale-2 (2d) = 14d (2 sales)
        assert_eq!(summary.today_count, 2);
        assert!((summary.today_div - 14.0).abs() < 1e-6);
        // Last 24h (since 2026-12-18T16:00:00Z): sale-1 (12d) + sale-2 (2d) + sale-3 (2.5d) = 16.5d
        assert_eq!(summary.h24_count, 3);
        assert!((summary.h24_div - 16.5).abs() < 1e-6);
        // Total: 12 + 2 + 2.5 + 5 = 21.5d
        assert_eq!(summary.total_count, 4);
        assert!((summary.total_div - 21.5).abs() < 1e-6);
        // By slot sorted descending: Boots (2, 14.5d), Ring (1, 5.0d), Focus (1, 2.0d)
        assert_eq!(summary.by_slot.len(), 3);
        assert_eq!(summary.by_slot[0], ("Boots".to_string(), 2, 14.5));
        assert_eq!(summary.by_slot[1], ("Ring".to_string(), 1, 5.0));
        assert_eq!(summary.by_slot[2], ("Focus".to_string(), 1, 2.0));
    }

    #[test]
    fn atomic_cache_roundtrip_and_ttl_freshness() {
        let dir = std::env::temp_dir().join(format!("poe2-ange-cache-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache_path = dir.join("ange_sales.json");

        let raw: serde_json::Value = serde_json::from_str(SAMPLE_ANGE_HISTORY_JSON).unwrap();
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 16, 0, 0).unwrap();
        let snap = parse_ange_history_json(&raw, "Conquerors of Wraeclast", 100.0, 25.0, now);

        save_ange_sales_cache_atomic(&cache_path, &snap).expect("save atomic cache");
        let loaded = load_ange_sales_cache(&cache_path).expect("load cache");
        assert_eq!(loaded, snap);

        let now_s = now.timestamp() as u64;
        assert!(is_ange_cache_fresh(
            &loaded,
            "Conquerors of Wraeclast",
            now_s + 120,
            ANGE_SALES_CACHE_TTL_SECS
        ));
        assert!(!is_ange_cache_fresh(
            &loaded,
            "Conquerors of Wraeclast",
            now_s + ANGE_SALES_CACHE_TTL_SECS + 1,
            ANGE_SALES_CACHE_TTL_SECS
        ));
        assert!(!is_ange_cache_fresh(
            &loaded,
            "Standard",
            now_s + 10,
            ANGE_SALES_CACHE_TTL_SECS
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ange_history_rate_limit_is_isolated_from_trade2_search_and_honors_next_allowed() {
        use crate::live_comps::{Trade2RateLimitState, save_trade2_rate_limit};
        use crate::paths::trade2_rate_limit_path;

        let dir = std::env::temp_dir().join(format!(
            "poe2-ange-rl-iso-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let hist_rl = ange_history_rate_limit_path(&dir);
        let search_rl = trade2_rate_limit_path(&dir);
        assert_ne!(
            hist_rl, search_rl,
            "Ange trade-history rate-limit file MUST be isolated from trade2_rate_limit.json"
        );

        let now_ms = now_epoch_millis();
        save_trade2_rate_limit(
            &hist_rl,
            &Trade2RateLimitState {
                next_allowed_epoch_ms: now_ms + 120_000,
                retry_after_epoch_ms: 0,
                ..Default::default()
            },
        );
        let err = check_rate_limit_before_history(&dir.join("ange_sales.json"))
            .expect_err("long next_allowed_epoch_ms must immediately return RateLimited");
        assert!(
            matches!(err, AngeError::RateLimited(s) if s >= 115),
            "expected RateLimited(~120s), got {err:?}"
        );
        assert!(
            !search_rl.exists(),
            "Ange history rate-limit state must never touch trade2_rate_limit.json"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn active_cooldown_stops_session_verification_before_any_network_call() {
        use crate::live_comps::{Trade2RateLimitState, save_trade2_rate_limit};

        let dir = std::env::temp_dir().join(format!(
            "poe2-ange-cooldown-verify-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache_path = dir.join("ange_sales.json");
        let hist_rl = ange_history_rate_limit_path(&dir);
        let set_cooldown = |retry_after: u64, next_allowed: u64| {
            save_trade2_rate_limit(
                &hist_rl,
                &Trade2RateLimitState {
                    retry_after_epoch_ms: retry_after,
                    next_allowed_epoch_ms: next_allowed,
                    ..Default::default()
                },
            );
        };
        let remaining = || ange_history_cooldown_remaining_secs(&cache_path);

        assert_eq!(remaining(), None, "no rate-limit file means no cooldown");

        let now_ms = now_epoch_millis();
        set_cooldown(0, now_ms + 120_000);
        assert!(remaining().is_some_and(|s| (115..=120).contains(&s)));
        set_cooldown(now_ms + 3_600_000, 0);
        assert!(remaining().is_some_and(|s| (3_595..=3_600).contains(&s)));

        // Every request rewrites the rate-limit file, even one that is refused, so unchanged
        // bytes show that nothing was sent.
        let before = fs::read(&hist_rl).unwrap();
        let started = Instant::now();
        assert!(!verify_and_cache_ange_session(
            "Standard",
            "not_a_real_session",
            375.0,
            25.0,
            &cache_path,
        ));
        assert!(started.elapsed() < Duration::from_secs(2), "must not wait out the cooldown");
        assert_eq!(fs::read(&hist_rl).unwrap(), before);
        assert!(!cache_path.exists());

        // Short pacing is slept through, so it is not a cooldown. Neither is a past one.
        set_cooldown(0, now_epoch_millis() + 2_000);
        assert_eq!(remaining(), None);
        set_cooldown(now_ms - 10_000, now_ms - 10_000);
        assert_eq!(remaining(), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cooldown_met_in_one_league_holds_in_every_league() {
        use crate::live_comps::{Trade2RateLimitState, save_trade2_rate_limit};

        let root =
            std::env::temp_dir().join(format!("poe2-ange-leagues-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let cache = |league: &str| ange_sales_path_under(&root, league);
        let rl = |league: &str| history_rate_limit_path(&cache(league));
        for league in ["Standard", "Hardcore", "Broken", "Old", "Empty"] {
            fs::create_dir_all(cache(league).parent().unwrap()).unwrap();
        }
        let remaining = |league: &str| ange_history_cooldown_remaining_secs(&cache(league));
        let save = |league: &str, retry_after_epoch_ms: u64, next_allowed_epoch_ms: u64| {
            let state = Trade2RateLimitState {
                retry_after_epoch_ms,
                next_allowed_epoch_ms,
                ..Default::default()
            };
            save_trade2_rate_limit(&rl(league), &state);
        };

        // Unreadable, expired and missing files are no cooldown, and neither is a stray file.
        fs::write(rl("Broken"), b"{ not json").unwrap();
        fs::write(root.join("leagues").join("stray.txt"), b"x").unwrap();
        let now_ms = now_epoch_millis();
        save("Old", now_ms - 60_000, now_ms - 60_000);
        assert_eq!(remaining("Standard"), None);

        // Both kinds of wait count, in a league that has a file and in one that does not.
        for (retry_after, next_allowed) in [(now_ms + 3_600_000, 0), (0, now_ms + 3_600_000)] {
            save("Hardcore", retry_after, next_allowed);
            for league in ["Hardcore", "Standard", "Old", "Broken", "Never Opened"] {
                let secs = remaining(league);
                assert!(secs.is_some_and(|s| (3_590..=3_600).contains(&s)), "{league}: {secs:?}");
            }
        }

        // A refused call sends nothing. Every request writes the league's own rate-limit file.
        let started = Instant::now();
        assert!(!verify_and_cache_ange_session(
            "Standard",
            "not_a_real_session",
            375.0,
            25.0,
            &cache("Standard"),
        ));
        assert!(started.elapsed() < Duration::from_secs(2), "must not wait out the cooldown");
        assert!(!rl("Standard").exists() && !cache("Standard").exists());
        assert_eq!(fs::read(rl("Broken")).unwrap(), b"{ not json", "other leagues' files are only read");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn only_a_real_history_reply_counts_as_signed_in() {
        assert!(require_result_array(&serde_json::json!({ "result": [] })).is_ok());
        for bad in [
            serde_json::json!({}),
            serde_json::json!({ "result": null }),
            serde_json::json!({ "error": { "code": 8 } }),
        ] {
            assert!(matches!(require_result_array(&bad), Err(AngeError::Parse(_))), "{bad}");
        }

        assert!(session_accepted(&Ok(AngeSalesSnapshot::default())));
        assert!(session_accepted(&Err(AngeError::Io("disk full".into()))));
        for err in [
            AngeError::AuthExpired(401),
            AngeError::RateLimited(3600),
            AngeError::HttpStatus(500, String::new()),
            AngeError::Network("timeout".into()),
            AngeError::Parse("no result".into()),
        ] {
            assert!(!session_accepted(&Err(err)));
        }
    }

    #[test]
    fn parses_sockets_quality_defences_dps_flags_and_backfills_legacy_cache() {
        let enriched_json = serde_json::json!({
            "result": [
                {
                    "item_id": "tiara-2s",
                    "time": "2026-12-28T15:00:00Z",
                    "price": { "amount": 15, "currency": "divine" },
                    "item": {
                        "id": "it-tiara",
                        "frameType": 1,
                        "name": "",
                        "baseType": "Ancestral Tiara",
                        "ilvl": 82,
                        "sockets": [{ "group": 0, "type": "rune" }, { "group": 1, "type": "rune" }],
                        "fractured": true,
                        "extended": { "category": "armour", "subcategories": ["helmet"], "es": 220, "es_aug": true },
                        "properties": [
                            { "name": "[EnergyShield|Energy Shield]", "values": [["220", 1]] }
                        ],
                        "fracturedMods": ["+55 to maximum Energy Shield"],
                        "explicitMods": ["+41% to Fire Resistance"]
                    }
                },
                {
                    "item_id": "ring-q40",
                    "time": "2026-12-28T14:00:00Z",
                    "price": { "amount": 25, "currency": "divine" },
                    "item": {
                        "id": "it-ring",
                        "frameType": 2,
                        "name": "Torment Turn",
                        "baseType": "Breach Ring",
                        "ilvl": 81,
                        "extended": { "category": "accessories", "subcategories": ["ring"] },
                        "properties": [
                            { "name": "Quality ([Minion|Minion] Modifiers)", "values": [["+40%", 1]] }
                        ],
                        "craftedMods": ["+20% to Maximum Quality"],
                        "explicitMods": ["Minions deal 30% increased Damage"]
                    }
                },
                {
                    "item_id": "qstaff-dps",
                    "time": "2026-12-28T13:00:00Z",
                    "price": { "amount": 18, "currency": "divine" },
                    "item": {
                        "id": "it-qs",
                        "frameType": 2,
                        "name": "Doom Spire",
                        "baseType": "Skullcrusher Quarterstaff",
                        "ilvl": 82,
                        "sockets": [{ "group": 0 }, { "group": 1 }, { "group": 2 }],
                        "extended": {
                            "category": "weapons",
                            "subcategories": ["warstaff"],
                            "dps": 650.0,
                            "pdps": 420.5,
                            "edps": 229.5
                        },
                        "properties": [
                            { "name": "Quality", "values": [["+20%", 1]] }
                        ],
                        "explicitMods": ["165% increased Physical Damage", "14% increased Attack Speed"]
                    }
                },
                {
                    "item_id": "prop-fallback-corrupt",
                    "time": "2026-12-28T12:00:00Z",
                    "price": { "amount": 4, "currency": "divine" },
                    "item": {
                        "id": "it-prop",
                        "frameType": 2,
                        "name": "Vortex Shelter",
                        "baseType": "Vaal Regalia",
                        "ilvl": 82,
                        "corrupted": true,
                        "extended": { "category": "armour", "subcategories": ["chest"], "pdps": 120.0, "edps": 80.0 },
                        "properties": [
                            { "name": "[Armour|Armour]", "values": [["1,050", 1]] },
                            { "name": "[Evasion|Evasion Rating]", "values": [["480", 1]] },
                            { "name": "[EnergyShield|Energy Shield]", "values": [["390", 1]] }
                        ],
                        "fracturedMods": ["+24% to Chaos Resistance"]
                    }
                }
            ]
        });

        let now = Utc.with_ymd_and_hms(2026, 12, 28, 16, 0, 0).unwrap();
        let fresh = parse_ange_history_json(&enriched_json, "Conquerors of Wraeclast", 300.0, 25.0, now);
        assert_eq!(fresh.sales.len(), 4);

        // (a) 2S Magic Ancestral Tiara
        let tiara = &fresh.sales[0];
        assert_eq!(tiara.id, "tiara-2s");
        assert_eq!(tiara.rarity, "Magic");
        assert_eq!(tiara.sockets, 2);
        assert_eq!(tiara.energy_shield, 220);
        assert_eq!(tiara.quality, 0);
        assert!(tiara.fractured);
        assert!(!tiara.corrupted);

        // (b) Q40% catalyzed Breach Ring
        let ring = &fresh.sales[1];
        assert_eq!(ring.id, "ring-q40");
        assert_eq!(ring.rarity, "Rare");
        assert_eq!(ring.quality, 40);
        assert_eq!(ring.sockets, 0);
        assert!(!ring.fractured);

        // (c) 3S Quarterstaff with extended.dps = 650.0
        let qs = &fresh.sales[2];
        assert_eq!(qs.id, "qstaff-dps");
        assert_eq!(qs.sockets, 3);
        assert_eq!(qs.quality, 20);
        assert!((qs.weapon_dps - 650.0).abs() < 1e-6);

        // (d) properties fallback + corrupted + fracturedMods inference + pdps+edps fallback
        let prop_item = &fresh.sales[3];
        assert_eq!(prop_item.armour, 1050);
        assert_eq!(prop_item.evasion, 480);
        assert_eq!(prop_item.energy_shield, 390);
        assert!((prop_item.weapon_dps - 200.0).abs() < 1e-6);
        assert!(prop_item.corrupted);
        assert!(prop_item.fractured);

        // Legacy JSON without new fields must deserialize cleanly with 0/false defaults
        let legacy_snap_json = r#"{
            "schema_version": 1,
            "fetched_at_utc": "2026-12-27T00:00:00Z",
            "fetched_at_epoch_s": 1798329600,
            "league": "Conquerors of Wraeclast",
            "chaos_per_div": 25.0,
            "ex_per_div": 300.0,
            "sales": [
                {
                    "id": "tiara-2s",
                    "time_utc": "2026-12-28T15:00:00Z",
                    "item_name": "",
                    "base_type": "Ancestral Tiara",
                    "slot_label": "Helmet",
                    "ilvl": 82,
                    "rarity": "Magic",
                    "price_amount": 15.0,
                    "price_currency": "divine",
                    "price_label": "15d",
                    "price_div": 15.0,
                    "mods": ["+41% to Fire Resistance"]
                },
                {
                    "id": "older-archived-sale",
                    "time_utc": "2026-12-20T10:00:00Z",
                    "item_name": "Old Boots",
                    "base_type": "Sekhema Sandals",
                    "slot_label": "Boots",
                    "ilvl": 82,
                    "price_amount": 8.0,
                    "price_currency": "divine",
                    "price_label": "8d",
                    "price_div": 8.0,
                    "mods": ["35% increased Movement Speed"]
                }
            ]
        }"#;
        let legacy_snap: AngeSalesSnapshot =
            serde_json::from_str(legacy_snap_json).expect("deserialize legacy ange_sales.json");
        assert_eq!(legacy_snap.sales[0].sockets, 0);
        assert_eq!(legacy_snap.sales[0].energy_shield, 0);
        assert_eq!(legacy_snap.sales[0].quality, 0);
        assert_eq!(legacy_snap.sales[0].weapon_dps, 0.0);
        assert!(!legacy_snap.sales[0].corrupted);
        assert!(!legacy_snap.sales[0].fractured);

        // Merging fresh onto legacy MUST backfill tiara-2s with enriched fields AND preserve older-archived-sale
        let merged = merge_ange_sales_cache(Some(&legacy_snap), fresh.clone());
        assert_eq!(merged.sales.len(), 5);
        let merged_tiara = merged.sales.iter().find(|s| s.id == "tiara-2s").expect("tiara-2s");
        assert_eq!(merged_tiara.sockets, 2);
        assert_eq!(merged_tiara.energy_shield, 220);
        assert!(merged_tiara.fractured);
        assert!(
            merged.sales.iter().any(|s| s.id == "older-archived-sale"),
            "older historical sales not in the latest window must be preserved"
        );

        // Different league must never mix
        let mut other_league = legacy_snap;
        other_league.league = "Standard".to_string();
        let no_mix = merge_ange_sales_cache(Some(&other_league), fresh);
        assert_eq!(no_mix.sales.len(), 4);
    }

    #[test]
    fn extracts_multi_element_weapon_dps_from_item_properties_without_extended() {
        let raw = serde_json::json!({
            "result": [
                {
                    "item_id": "xbow-props-only",
                    "time": "2026-12-28T18:00:00Z",
                    "price": { "amount": 5, "currency": "divine" },
                    "item": {
                        "id": "it-xbow",
                        "frameType": 2,
                        "name": "Honour Core",
                        "baseType": "Infernal Crossbow",
                        "ilvl": 82,
                        "properties": [
                            { "name": "Quality", "values": [["+20%", 1]] },
                            { "name": "[Physical|Physical] Damage", "values": [["50-100", 1]] },
                            { "name": "Elemental Damage", "values": [["2-145", 4], ["117-182", 5]] },
                            { "name": "Attacks per Second", "values": [["1.65", 1]] }
                        ],
                        "explicitMods": ["Adds 2 to 145 Lightning Damage", "Adds 117 to 182 Cold Damage"]
                    }
                },
                {
                    "item_id": "sword-chaos-props-only",
                    "time": "2026-12-28T17:00:00Z",
                    "price": { "amount": 3, "currency": "divine" },
                    "item": {
                        "id": "it-sword",
                        "frameType": 2,
                        "name": "Ruin Edge",
                        "baseType": "Broad Greatsword",
                        "ilvl": 81,
                        "properties": [
                            { "name": "Physical Damage:", "values": [["120-240", 1]] },
                            { "name": "[Fire|Fire] Damage", "values": [["40-80", 4]] },
                            { "name": "[Chaos|Chaos] Damage", "values": [["20-40", 7]] },
                            { "name": "Attacks per Second:", "values": [["1.40", 1]] }
                        ],
                        "explicitMods": ["120% increased Physical Damage"]
                    }
                }
            ]
        });

        let now = Utc.with_ymd_and_hms(2026, 12, 28, 19, 0, 0).unwrap();
        let snap = parse_ange_history_json(&raw, "Conquerors of Wraeclast", 350.0, 25.0, now);
        assert_eq!(snap.sales.len(), 2);

        // Crossbow: (75.0 + 73.5 + 149.5) * 1.65 = 298.0 * 1.65 = 491.7
        let xbow = &snap.sales[0];
        assert_eq!(xbow.id, "xbow-props-only");
        assert!(
            (xbow.weapon_dps - 491.7).abs() < 1e-4,
            "expected multi-element Crossbow DPS 491.7, got {}",
            xbow.weapon_dps
        );

        // Sword: (180.0 + 60.0 + 30.0) * 1.40 = 270.0 * 1.40 = 378.0
        let sword = &snap.sales[1];
        assert_eq!(sword.id, "sword-chaos-props-only");
        assert!(
            (sword.weapon_dps - 378.0).abs() < 1e-4,
            "expected Phys+Fire+Chaos Sword DPS 378.0, got {}",
            sword.weapon_dps
        );
    }

    #[test]
    fn ange_sale_fractured_json_roundtrip_and_legacy_default() {
        let frac_sale = AngeSale {
            id: "sale-frac".to_string(),
            time_utc: "2026-12-30T08:00:00Z".to_string(),
            item_name: "Maelström Chant".to_string(),
            base_type: "Tasalian Focus".to_string(),
            slot_label: "Focus".to_string(),
            ilvl: 81,
            rarity: "Rare".to_string(),
            fractured: true,
            price_amount: 55.0,
            price_currency: "divine".to_string(),
            price_label: "55d".to_string(),
            price_div: 55.0,
            mods: vec!["20% increased Cooldown Recovery Rate (frac)".to_string()],
            ..Default::default()
        };
        let json = serde_json::to_string(&frac_sale).expect("serialize fractured AngeSale");
        assert!(
            json.contains("\"fractured\":true"),
            "fractured=true must serialize explicitly: {json}"
        );
        let roundtrip: AngeSale =
            serde_json::from_str(&json).expect("deserialize fractured AngeSale");
        assert!(roundtrip.fractured);
        assert_eq!(roundtrip, frac_sale);

        let unfrac_sale = AngeSale {
            fractured: false,
            ..frac_sale
        };
        let unfrac_json = serde_json::to_string(&unfrac_sale).expect("serialize unfractured sale");
        assert!(
            !unfrac_json.contains("\"fractured\""),
            "fractured=false should omit field cleanly: {unfrac_json}"
        );
        let back: AngeSale = serde_json::from_str(&unfrac_json).expect("deserialize legacy shape");
        assert!(!back.fractured);
    }
}
