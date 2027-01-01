//! Data-driven Normal crafting base market floor table (`normal_base_prices.json`).
//!
//! Consumes the optional per-league `<league_dir>/normal_base_prices.json` table produced by
//! `poe2way` / `trade2` market refreshers (gracefully empty when missing) to price uncorrupted
//! `Rarity: Normal` crafting bases — including:
//! - **Socket-exceptional** bases (`sockets > normal_max_sockets`, e.g. `2S` Helmet/Gloves/Boots/
//!   Focus/1H, `3S` Body Armour/2H)
//! - **Quality-exceptional** bases (`quality > 20`, e.g. `Q21..=Q30` weapons/armour)
//! - **Standard Normal** bases (`exceptional == false`)
//!
//! Uses liquidity-calibrated clearing floors (`p25_div` / `fresh_24h_median_div` / `median_div`)
//! and freshness-calibrated confidence scores.
//!
//! Zero hardcoded base names, prices, or slot lists, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::live_comps::PriceReliability;
use crate::paths::normal_base_prices_path;
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

/// Supported schema version for `normal_base_prices.json`.
pub const NORMAL_BASE_PRICES_SCHEMA_VERSION: u32 = 1;

/// Age threshold in hours beyond which a Normal base price entry is flagged stale and its
/// confidence degrades cleanly (`<= 55%`).
pub const NORMAL_BASE_STALE_HOURS: f64 = 48.0;

fn default_20() -> u32 {
    20
}

/// One base-type + item-level + `(sockets, max_quality)` market entry in `normal_base_prices.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NormalBasePriceEntry {
    pub base_type: String,
    #[serde(default)]
    pub slot_key: String,
    #[serde(default)]
    pub ilvl_min: u32,
    #[serde(default)]
    pub exceptional: bool,
    #[serde(default)]
    pub normal_max_sockets: u32,
    #[serde(default)]
    pub sockets: u32,
    #[serde(default)]
    pub sockets_min: Option<u32>,
    #[serde(default = "default_20")]
    pub max_quality: u32,
    #[serde(default)]
    pub total_listed: u32,
    #[serde(default)]
    pub sample_count: u32,
    #[serde(default)]
    pub min_div: Option<f64>,
    #[serde(default)]
    pub p10_div: Option<f64>,
    #[serde(default)]
    pub p25_div: Option<f64>,
    #[serde(default)]
    pub median_div: Option<f64>,
    #[serde(default)]
    pub p75_div: Option<f64>,
    #[serde(default)]
    pub fresh_24h_median_div: Option<f64>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub fetched_at_utc: String,
}

impl Default for NormalBasePriceEntry {
    fn default() -> Self {
        Self {
            base_type: String::new(),
            slot_key: String::new(),
            ilvl_min: 0,
            exceptional: false,
            normal_max_sockets: 0,
            sockets: 0,
            sockets_min: None,
            max_quality: 20,
            total_listed: 0,
            sample_count: 0,
            min_div: None,
            p10_div: None,
            p25_div: None,
            median_div: None,
            p75_div: None,
            fresh_24h_median_div: None,
            source: String::new(),
            fetched_at_utc: String::new(),
        }
    }
}

impl NormalBasePriceEntry {
    /// Effective socket count, supporting both `sockets` and legacy `sockets_min` fields even when
    /// both keys appear on the same JSON object (e.g. `poe2way` + `trade2` unified exports).
    #[inline]
    pub fn effective_sockets(&self) -> u32 {
        if self.sockets > 0 {
            self.sockets
        } else {
            self.sockets_min.unwrap_or(0)
        }
    }

    /// Liquidity-calibrated clearing floor in Divine Orbs matching [`NormalBasePriceTable::lookup`]
    /// bit-for-bit (`0.50 * p25 + 0.50 * fresh_24h_median`, falling back cleanly through `p25` ->
    /// `fresh_24h_median` -> `median` -> `p10` -> `min`).
    pub fn clearing_price_div(&self) -> Option<f64> {
        let fresh_med = positive_finite_opt(self.fresh_24h_median_div);
        let p25 = positive_finite_opt(self.p25_div);
        let median = positive_finite_opt(self.median_div);
        let p10 = positive_finite_opt(self.p10_div);
        let min_v = positive_finite_opt(self.min_div);
        let fair_raw = match (p25, fresh_med) {
            (Some(q25), Some(fm)) => 0.50 * q25 + 0.50 * fm,
            (Some(q25), None) => q25,
            (None, Some(fm)) => fm,
            (None, None) => median.or(p10).or(min_v)?,
        };
        (fair_raw.is_finite() && fair_raw > 0.0).then_some(round_4dp(fair_raw))
    }
}

/// Complete per-league Normal crafting base price table loaded from
/// `<league_dir>/normal_base_prices.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NormalBasePriceTable {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub league: String,
    #[serde(default)]
    pub generated_at_utc: String,
    #[serde(default)]
    pub chaos_per_div: f64,
    #[serde(default)]
    pub slot_breakpoints: HashMap<String, Vec<u32>>,
    #[serde(default)]
    pub entries: Vec<NormalBasePriceEntry>,
}

/// Calibrated lookup result returned by [`NormalBasePriceTable::lookup`].
#[derive(Clone, Debug, PartialEq)]
pub struct NormalBasePriceLookup {
    pub fair_div: f64,
    pub fast_div: f64,
    pub confidence: u8,
    pub reliability: PriceReliability,
    pub sample_count: u32,
    pub total_listed: u32,
    pub matched_ilvl_min: u32,
    pub matched_sockets: u32,
    pub matched_max_quality: u32,
    pub exceptional: bool,
    pub source: String,
    pub age_hours: Option<f64>,
    pub stale: bool,
    pub note: String,
}

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

fn positive_finite_opt(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite() && *x > 0.0)
}

fn normalize_base_type(raw: &str) -> &str {
    let mut s = raw.trim();
    while let Some(rest) = s
        .strip_prefix("Exceptional ")
        .or_else(|| s.strip_prefix("exceptional "))
        .or_else(|| s.strip_prefix("Superior "))
        .or_else(|| s.strip_prefix("superior "))
    {
        s = rest.trim();
    }
    s
}

fn parse_utc_epoch_secs(ts: &str) -> Option<u64> {
    let trimmed = ts.trim();
    if trimmed.is_empty() {
        return None;
    }
    let dt = DateTime::parse_from_rfc3339(trimmed).ok()?;
    let secs = dt.timestamp();
    (secs > 0).then_some(secs as u64)
}

impl NormalBasePriceTable {
    /// True when the table holds zero entries.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Parse `normal_base_prices.json` from a JSON string.
    pub fn parse_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }

    /// Load `normal_base_prices.json` from disk, returning an empty table if the file does not
    /// exist or cannot be parsed.
    pub fn load_optional(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::parse_json(&raw).unwrap_or_default()
    }

    /// Look up the liquidity-calibrated market floor for an uncorrupted `Normal` crafting base
    /// `(base_type, slot_key, ilvl, sockets, quality)` at wall-clock `now_epoch_secs`.
    ///
    /// Supports all three PoE2 1.0 Normal base classes:
    /// - **Socket-exceptional** (`sockets > normal_max_sockets`): matches `exceptional == true`
    ///   and exact/nearest `entry.sockets <= sockets` (and `entry.max_quality <= max(quality, 20)`).
    /// - **Quality-exceptional** (`quality > 20` with normal sockets): matches `exceptional == true`,
    ///   `entry.sockets <= normal_max_sockets`, and highest `entry.max_quality` in `21..=quality`.
    /// - **Standard Normal** (`!sock_exc && !qual_exc`): matches `exceptional == false`, preferring
    ///   exact `entry.sockets == sockets` or the `0`-socket baseline.
    ///
    /// Across eligible entries, picks the highest `ilvl_min <= ilvl` with `sample_count > 0`,
    /// preferring `p25_div` / `fresh_24h_median_div` / `median_div` as the liquidity-calibrated
    /// clearing floor and scaling confidence by `sample_count` and data freshness.
    pub fn lookup(
        &self,
        base_type: &str,
        slot_key: &str,
        ilvl: u8,
        sockets: u8,
        quality: u8,
        now_epoch_secs: u64,
    ) -> Option<NormalBasePriceLookup> {
        if self.entries.is_empty() {
            return None;
        }
        let target_base = normalize_base_type(base_type);
        if target_base.is_empty() {
            return None;
        }
        let ilvl_u32 = u32::from(ilvl);
        let sock_u32 = u32::from(sockets);
        let qual_u32 = u32::from(quality);
        let fallback_normal_max = u32::from(poe2_craft_solver::normal_max_sockets(slot_key));

        // Deterministic match rank tuple (higher is better):
        // (ilvl_min, exact_sock_or_qual_fit, primary_tier_val, secondary_fit, sample_count)
        type MatchRank = (u32, u8, u32, u32, u32);
        let mut best: Option<(MatchRank, &NormalBasePriceEntry)> = None;

        for entry in &self.entries {
            if entry.sample_count == 0 {
                continue;
            }
            if !normalize_base_type(&entry.base_type).eq_ignore_ascii_case(target_base) {
                continue;
            }
            if entry.ilvl_min > ilvl_u32 {
                continue;
            }
            let norm_max = if entry.normal_max_sockets > 0 {
                entry.normal_max_sockets
            } else if !entry.slot_key.is_empty() {
                u32::from(poe2_craft_solver::normal_max_sockets(&entry.slot_key))
            } else {
                fallback_normal_max
            };
            let entry_sockets = entry.effective_sockets();
            let entry_max_q = entry.max_quality.max(20);
            let item_sock_exc = sock_u32 > norm_max;
            let item_qual_exc = qual_u32 > 20;
            let item_is_exc = item_sock_exc || item_qual_exc;

            if entry.exceptional != item_is_exc {
                continue;
            }

            let rank = if item_sock_exc && item_qual_exc {
                // Both socket- and quality-exceptional: require matching socket bonus and a
                // quality-exceptional entry (`max_quality > 20`). `poe2way` groups quality-
                // exceptional items under `maxQuality = 40`, so accept any `entry_max_q > 20`
                // while preferring exact `entry_max_q == qual_u32`, then `<= qual_u32`.
                if entry_sockets <= norm_max || entry_sockets > sock_u32 || entry_max_q <= 20 {
                    continue;
                }
                let exact_sock = u8::from(entry_sockets == sock_u32);
                let qual_fit = if entry_max_q == qual_u32 {
                    200 + entry_max_q
                } else if entry_max_q < qual_u32 {
                    100 + entry_max_q
                } else {
                    100_u32.saturating_sub(entry_max_q.saturating_sub(qual_u32).min(99))
                };
                (entry.ilvl_min, exact_sock, entry_sockets, qual_fit, entry.sample_count)
            } else if item_sock_exc {
                // Socket-exceptional only: must not match quality-exceptional (>20%) entries.
                if entry_sockets <= norm_max || entry_sockets > sock_u32 || entry_max_q > 20 {
                    continue;
                }
                let exact_sock = u8::from(entry_sockets == sock_u32);
                (entry.ilvl_min, exact_sock, entry_sockets, 0, entry.sample_count)
            } else if item_qual_exc {
                // Quality-exceptional only: must not match socket-exceptional entries. Accept any
                // `entry_max_q > 20` (including `poe2way`'s `maxQuality = 40` quality-exceptional
                // bucket), preferring exact quality match, then highest `<= quality`, then cap.
                if entry_sockets > norm_max || entry_max_q <= 20 {
                    continue;
                }
                let qual_tier: u8 = if entry_max_q == qual_u32 {
                    3
                } else if entry_max_q < qual_u32 {
                    2
                } else {
                    1
                };
                let qual_val = if entry_max_q <= qual_u32 {
                    entry_max_q
                } else {
                    100_u32.saturating_sub(entry_max_q.saturating_sub(qual_u32).min(99))
                };
                let sock_fit = u32::from(entry_sockets == sock_u32 || entry_sockets == 0);
                (entry.ilvl_min, qual_tier, qual_val, sock_fit, entry.sample_count)
            } else {
                // Standard Normal base (`!exceptional`): prefer exact socket match, then 0-socket baseline.
                if entry_sockets > norm_max || entry_max_q > 20 {
                    continue;
                }
                let sock_fit: u8 = if entry_sockets == sock_u32 {
                    3
                } else if entry_sockets == 0 {
                    2
                } else if entry_sockets < sock_u32 {
                    1
                } else {
                    0
                };
                (entry.ilvl_min, sock_fit, 0, 0, entry.sample_count)
            };

            if best.is_none_or(|(prev_rank, _)| rank > prev_rank) {
                best = Some((rank, entry));
            }
        }

        let (_, entry) = best?;
        let fresh_med = positive_finite_opt(entry.fresh_24h_median_div);
        let p25 = positive_finite_opt(entry.p25_div);
        let median = positive_finite_opt(entry.median_div);
        let p10 = positive_finite_opt(entry.p10_div);
        let min_v = positive_finite_opt(entry.min_div);

        // Liquidity-calibrated clearing floor:
        // - Prefer `p25_div` blended conservatively with `fresh_24h_median_div` when both exist
        //   (e.g. `p25_div` on i82 2S Sorcerous Tiara sits directly on the live clearing floor).
        // - When only one of `p25_div` or `fresh_24h_median_div` is present, use it directly.
        // - Otherwise fall back cleanly to `median_div` -> `p10_div` -> `min_div`.
        let fair_raw = match (p25, fresh_med) {
            (Some(q25), Some(fm)) => 0.50 * q25 + 0.50 * fm,
            (Some(q25), None) => q25,
            (None, Some(fm)) => fm,
            (None, None) => median.or(p10).or(min_v)?,
        };
        if !(fair_raw.is_finite() && fair_raw > 0.0) {
            return None;
        }
        let fast_raw = if let Some(q10) = p10 {
            q10.min(fair_raw)
        } else if let Some(q25) = p25 {
            q25.min(fair_raw)
        } else {
            fair_raw * 0.85
        };

        let fetched_ts = parse_utc_epoch_secs(&entry.fetched_at_utc)
            .or_else(|| parse_utc_epoch_secs(&self.generated_at_utc));
        let age_hours = fetched_ts.and_then(|ts| {
            (now_epoch_secs > 0).then(|| (now_epoch_secs.saturating_sub(ts) as f64) / 3600.0)
        });

        let mut conf: u8 = if entry.sample_count >= 10 && entry.total_listed >= 30 {
            90
        } else if entry.sample_count >= 8 {
            88
        } else if entry.sample_count >= 5 {
            84
        } else if entry.sample_count >= 3 {
            76
        } else {
            64
        };
        let mut reliability = if entry.sample_count >= 5 {
            PriceReliability::High
        } else if entry.sample_count >= 3 {
            PriceReliability::Moderate
        } else {
            PriceReliability::Low
        };
        let mut stale = false;
        if let Some(age_h) = age_hours {
            if age_h > 120.0 {
                stale = true;
                conf = conf.min(48);
                reliability = PriceReliability::Low;
            } else if age_h > NORMAL_BASE_STALE_HOURS {
                stale = true;
                conf = conf.min(55);
                reliability = PriceReliability::Low;
            } else if age_h > 24.0 {
                conf = conf.saturating_sub(6);
                if reliability == PriceReliability::High {
                    reliability = PriceReliability::Moderate;
                }
            } else if age_h > 12.0 {
                conf = conf.saturating_sub(3);
            }
        }

        let entry_sockets = entry.effective_sockets();
        let entry_max_q = entry.max_quality.max(20);
        let variant_lbl = if entry.exceptional {
            let mut parts: Vec<String> = Vec::with_capacity(2);
            if entry_sockets > 0 && entry_sockets > entry.normal_max_sockets {
                parts.push(format!("{entry_sockets}S"));
            }
            if entry_max_q > 20 {
                parts.push(format!("Q{entry_max_q}%"));
            }
            if parts.is_empty() {
                "exc".to_string()
            } else {
                parts.join(" ")
            }
        } else {
            "normal".to_string()
        };
        let listed_part = if entry.total_listed > 0 {
            format!("n={}/{} listed", entry.sample_count, entry.total_listed)
        } else {
            format!("n={}", entry.sample_count)
        };
        let src_part = if !entry.source.trim().is_empty() {
            format!(", {}", entry.source.trim())
        } else {
            String::new()
        };
        let age_part = match age_hours {
            Some(h) if stale => format!(", STALE {:.0}h", h),
            Some(h) if h < 1.0 => ", <1h old".to_string(),
            Some(h) => format!(", {:.1}h old", h),
            None => String::new(),
        };
        let note = format!(
            "Normal base floor (i{}+ {variant_lbl}, {listed_part}{src_part}{age_part})",
            entry.ilvl_min
        );

        Some(NormalBasePriceLookup {
            fair_div: round_4dp(fair_raw),
            fast_div: round_4dp(fast_raw.max(0.0001).min(fair_raw)),
            confidence: conf,
            reliability,
            sample_count: entry.sample_count,
            total_listed: entry.total_listed,
            matched_ilvl_min: entry.ilvl_min,
            matched_sockets: entry_sockets,
            matched_max_quality: entry_max_q,
            exceptional: entry.exceptional,
            source: entry.source.clone(),
            age_hours,
            stale,
            note,
        })
    }
}

type NormalBaseCacheMap = HashMap<PathBuf, (u64, u64, Arc<NormalBasePriceTable>)>;
static NORMAL_BASE_PRICE_CACHE: OnceLock<Mutex<NormalBaseCacheMap>> = OnceLock::new();

/// Load `<league_dir>/normal_base_prices.json` with an in-process `(mtime, len)` cache
/// (`<0.01ms` warm hit, zero network). Returns an empty table gracefully when missing.
pub fn load_normal_base_prices_cached_arc(league_dir: &Path) -> Arc<NormalBasePriceTable> {
    if league_dir.as_os_str().is_empty() {
        return Arc::new(NormalBasePriceTable::default());
    }
    let path = normal_base_prices_path(league_dir);
    let Ok(meta) = std::fs::metadata(&path) else {
        return Arc::new(NormalBasePriceTable::default());
    };
    let mtime_s = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let len = meta.len();

    let cache = NORMAL_BASE_PRICE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some((cm, cl, arc)) = guard.get(&path)
        && *cm == mtime_s
        && *cl == len
    {
        return Arc::clone(arc);
    }

    let loaded = Arc::new(NormalBasePriceTable::load_optional(&path));
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 32 {
            guard.clear();
        }
        guard.insert(path, (mtime_s, len, Arc::clone(&loaded)));
    }
    loaded
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_JSON: &str = r#"{
        "schema_version": 1,
        "league": "Conquerors of Wraeclast",
        "generated_at_utc": "2026-12-31T18:00:00Z",
        "chaos_per_div": 18.28,
        "slot_breakpoints": { "Helmet (INT)": [65, 75, 80, 81, 82] },
        "entries": [
            {
                "base_type": "Sorcerous Tiara",
                "slot_key": "Helmet (INT)",
                "ilvl_min": 80,
                "exceptional": true,
                "normal_max_sockets": 1,
                "sockets_min": 2,
                "total_listed": 410,
                "sample_count": 10,
                "min_div": 0.12,
                "p10_div": 0.14,
                "p25_div": 0.16,
                "median_div": 0.18,
                "fresh_24h_median_div": 0.15,
                "source": "trade2",
                "fetched_at_utc": "2026-12-31T18:00:00Z"
            },
            {
                "base_type": "Sorcerous Tiara",
                "slot_key": "Helmet (INT)",
                "ilvl_min": 82,
                "exceptional": true,
                "normal_max_sockets": 1,
                "sockets": 2,
                "sockets_min": 2,
                "max_quality": 20,
                "total_listed": 253,
                "sample_count": 10,
                "p10_div": 0.27,
                "p25_div": 0.30,
                "median_div": 0.38,
                "p75_div": 0.45,
                "source": "poe2way",
                "fetched_at_utc": "2026-12-31T18:00:00Z"
            },
            {
                "base_type": "Sorcerous Tiara",
                "slot_key": "Helmet (INT)",
                "ilvl_min": 82,
                "exceptional": false,
                "normal_max_sockets": 1,
                "sockets": 0,
                "max_quality": 20,
                "total_listed": 800,
                "sample_count": 10,
                "p10_div": 0.015,
                "p25_div": 0.02,
                "median_div": 0.025,
                "source": "poe2way",
                "fetched_at_utc": "2026-12-31T18:00:00Z"
            },
            {
                "base_type": "Crown Mace",
                "slot_key": "One Hand Mace",
                "ilvl_min": 82,
                "exceptional": true,
                "normal_max_sockets": 1,
                "sockets": 1,
                "max_quality": 23,
                "total_listed": 45,
                "sample_count": 8,
                "p10_div": 0.50,
                "p25_div": 0.60,
                "median_div": 0.80,
                "source": "poe2way",
                "fetched_at_utc": "2026-12-31T18:00:00Z"
            },
            {
                "base_type": "Crown Mace",
                "slot_key": "One Hand Mace",
                "ilvl_min": 82,
                "exceptional": true,
                "normal_max_sockets": 1,
                "sockets": 1,
                "max_quality": 26,
                "total_listed": 12,
                "sample_count": 6,
                "p10_div": 1.40,
                "p25_div": 1.80,
                "median_div": 2.20,
                "source": "poe2way",
                "fetched_at_utc": "2026-12-31T18:00:00Z"
            },
            {
                "base_type": "Greatbow",
                "slot_key": "Bow",
                "ilvl_min": 80,
                "exceptional": true,
                "normal_max_sockets": 2,
                "sockets": 2,
                "sockets_min": 2,
                "max_quality": 40,
                "total_listed": 35,
                "sample_count": 10,
                "p10_div": 0.40,
                "p25_div": 0.55,
                "median_div": 0.70,
                "source": "poe2way",
                "fetched_at_utc": "2026-12-31T18:00:00Z"
            }
        ]
    }"#;

    #[test]
    fn normal_base_table_handles_socket_exceptional_quality_exceptional_normal_and_staleness() {
        let tbl = NormalBasePriceTable::parse_json(SAMPLE_JSON).expect("parse normal base table");
        let fresh_now = parse_utc_epoch_secs("2026-12-31T20:00:00Z").unwrap();

        // 1. i82 2S Socket-Exceptional Sorcerous Tiara -> poe2way p25_div = 0.30d, fast 0.27d, High conf
        let hit82 = tbl
            .lookup("Exceptional Sorcerous Tiara", "Helmet (INT)", 82, 2, 0, fresh_now)
            .expect("i82 2S hit");
        assert_eq!(hit82.matched_ilvl_min, 82);
        assert_eq!(hit82.matched_sockets, 2);
        assert!(hit82.exceptional);
        assert!((hit82.fair_div - 0.30).abs() < 1e-4);
        assert!((hit82.fast_div - 0.27).abs() < 1e-4);
        assert!(!hit82.stale);
        assert!(hit82.confidence >= 88 && hit82.confidence <= 90);
        assert_eq!(hit82.reliability, PriceReliability::High);
        assert!(hit82.note.contains("poe2way"));

        // 2. i81 2S Socket-Exceptional -> picks highest ilvl_min <= 81 (i80, supports legacy sockets_min alias)
        let hit81 = tbl
            .lookup("Sorcerous Tiara", "Helmet (INT)", 81, 2, 0, fresh_now)
            .expect("i81 2S hit");
        assert_eq!(hit81.matched_ilvl_min, 80);
        assert!((hit81.fair_div - 0.155).abs() < 1e-4);

        // 3. i82 1S non-exceptional Sorcerous Tiara -> matches 0-socket normal baseline (0.02d)
        let hit1s = tbl
            .lookup("Sorcerous Tiara", "Helmet (INT)", 82, 1, 0, fresh_now)
            .expect("i82 1S hit");
        assert!(!hit1s.exceptional);
        assert!((hit1s.fair_div - 0.02).abs() < 1e-4);

        // 4. Quality-exceptional Q24% 1S Crown Mace -> picks nearest max_quality <= 24 (Q23 -> 0.60d)
        let hit_q24 = tbl
            .lookup("Exceptional Crown Mace", "One Hand Mace", 82, 1, 24, fresh_now)
            .expect("Q24 quality-exceptional hit");
        assert!(hit_q24.exceptional);
        assert_eq!(hit_q24.matched_max_quality, 23);
        assert!((hit_q24.fair_div - 0.60).abs() < 1e-4);
        assert!(hit_q24.note.contains("Q23%"));

        // 5. Quality-exceptional Q27% 1S Crown Mace -> picks Q26 -> 1.80d
        let hit_q27 = tbl
            .lookup("Exceptional Crown Mace", "One Hand Mace", 82, 1, 27, fresh_now)
            .expect("Q27 quality-exceptional hit");
        assert_eq!(hit_q27.matched_max_quality, 26);
        assert!((hit_q27.fair_div - 1.80).abs() < 1e-4);

        // 6. Normal Q20 1S Crown Mace must NOT match Q23 quality-exceptional entry
        assert!(
            tbl.lookup("Crown Mace", "One Hand Mace", 82, 1, 20, fresh_now)
                .is_none()
        );

        // 7. Stale (>48h old) -> flags stale=true and caps confidence <= 55% with Low reliability
        let stale_now = fresh_now + 72 * 3600;
        let hit_stale = tbl
            .lookup("Sorcerous Tiara", "Helmet (INT)", 82, 2, 0, stale_now)
            .expect("stale hit");
        assert!(hit_stale.stale);
        assert!(hit_stale.confidence <= 55);
        assert_eq!(hit_stale.reliability, PriceReliability::Low);
        assert!(hit_stale.note.contains("STALE"));

        // 8. Below lowest ilvl_min (i75 < 80) -> returns None gracefully
        assert!(
            tbl.lookup("Sorcerous Tiara", "Helmet (INT)", 75, 2, 0, fresh_now)
                .is_none()
        );

        // 9. poe2way maxQuality=40 quality-exceptional bucket matches Q25% drop cleanly
        let hit_q40 = tbl
            .lookup("Exceptional Greatbow", "Bow", 82, 2, 25, fresh_now)
            .expect("poe2way maxQuality=40 bucket hit");
        assert!(hit_q40.exceptional);
        assert_eq!(hit_q40.matched_max_quality, 40);
        assert!((hit_q40.fair_div - 0.55).abs() < 1e-4);
    }
}
