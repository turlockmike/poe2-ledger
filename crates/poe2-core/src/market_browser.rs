//! Live `poe.ninja` PoE2 Market / Currency Exchange & Unique Catalog client,
//! per-category disk cache (5-minute TTL), persistent Favorites, and shared
//! filtering/sorting/formatting helpers used by both the native GPUI Market tab
//! and `pcb market` CLI.

use crate::market::{USER_AGENT, atomic_write_json, extract_rates, url_encode};
use crate::state::league_state_dir;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// All verified live PoE2 1.0 `poe.ninja` Exchange categories.
pub const EXCHANGE_CATEGORIES: &[MarketCategory] = &[
    MarketCategory::Currency,
    MarketCategory::Essences,
    MarketCategory::Delirium,
    MarketCategory::Breach,
    MarketCategory::Abyss,
    MarketCategory::Fragments,
    MarketCategory::Forgemarks,
    MarketCategory::Runes,
    MarketCategory::Ritual,
    MarketCategory::SoulCores,
    MarketCategory::Idols,
    MarketCategory::UncutGems,
    MarketCategory::Expedition,
    MarketCategory::LineageSupportGems,
    MarketCategory::Verisium,
];

/// All verified live PoE2 1.0 `poe.ninja` Unique & Tablet categories.
pub const UNIQUE_CATEGORIES: &[MarketCategory] = &[
    MarketCategory::UniqueArmours,
    MarketCategory::UniqueWeapons,
    MarketCategory::UniqueAccessories,
    MarketCategory::UniqueJewels,
    MarketCategory::UniqueFlasks,
    MarketCategory::UniqueCharms,
    MarketCategory::UniqueTablets,
    MarketCategory::PrecursorTablets,
    MarketCategory::UniqueSanctumRelics,
];

/// Market browser sidebar / CLI category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MarketCategory {
    Favorites,
    // Exchange categories
    Currency,
    Essences,
    Delirium,
    Breach,
    Abyss,
    Fragments,
    Forgemarks,
    Runes,
    Ritual,
    SoulCores,
    Idols,
    UncutGems,
    Expedition,
    LineageSupportGems,
    Verisium,
    // Unique & Tablet categories
    UniqueArmours,
    UniqueWeapons,
    UniqueAccessories,
    UniqueJewels,
    UniqueFlasks,
    UniqueCharms,
    UniqueTablets,
    PrecursorTablets,
    UniqueSanctumRelics,
}

impl MarketCategory {
    /// Iterator over every fetchable category (all Exchange + Unique categories).
    pub fn all_fetchable() -> impl Iterator<Item = Self> {
        EXCHANGE_CATEGORIES
            .iter()
            .copied()
            .chain(UNIQUE_CATEGORIES.iter().copied())
    }

    /// Exact `type=` query parameter accepted by `poe.ninja` PoE2 endpoints.
    pub fn api_type(self) -> Option<&'static str> {
        match self {
            Self::Favorites => None,
            Self::Currency => Some("Currency"),
            Self::Essences => Some("Essences"),
            Self::Delirium => Some("Delirium"),
            Self::Breach => Some("Breach"),
            Self::Abyss => Some("Abyss"),
            Self::Fragments => Some("Fragments"),
            Self::Forgemarks => Some("Forgemarks"),
            Self::Runes => Some("Runes"),
            Self::Ritual => Some("Ritual"),
            Self::SoulCores => Some("SoulCores"),
            Self::Idols => Some("Idols"),
            Self::UncutGems => Some("UncutGems"),
            Self::Expedition => Some("Expedition"),
            Self::LineageSupportGems => Some("LineageSupportGems"),
            Self::Verisium => Some("Verisium"),
            Self::UniqueArmours => Some("UniqueArmours"),
            Self::UniqueWeapons => Some("UniqueWeapons"),
            Self::UniqueAccessories => Some("UniqueAccessories"),
            Self::UniqueJewels => Some("UniqueJewels"),
            Self::UniqueFlasks => Some("UniqueFlasks"),
            Self::UniqueCharms => Some("UniqueCharms"),
            Self::UniqueTablets => Some("UniqueTablets"),
            Self::PrecursorTablets => Some("PrecursorTablets"),
            Self::UniqueSanctumRelics => Some("UniqueSanctumRelics"),
        }
    }

    /// Canonical lowercase filename/CLI slug.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Favorites => "favorites",
            Self::Currency => "currency",
            Self::Essences => "essences",
            Self::Delirium => "delirium",
            Self::Breach => "breach",
            Self::Abyss => "abyss",
            Self::Fragments => "fragments",
            Self::Forgemarks => "forgemarks",
            Self::Runes => "runes",
            Self::Ritual => "ritual",
            Self::SoulCores => "soul-cores",
            Self::Idols => "idols",
            Self::UncutGems => "uncut-gems",
            Self::Expedition => "expedition",
            Self::LineageSupportGems => "lineage-gems",
            Self::Verisium => "verisium",
            Self::UniqueArmours => "armour",
            Self::UniqueWeapons => "weapons",
            Self::UniqueAccessories => "accessories",
            Self::UniqueJewels => "jewels",
            Self::UniqueFlasks => "flasks",
            Self::UniqueCharms => "charms",
            Self::UniqueTablets => "tablets",
            Self::PrecursorTablets => "precursor-tablets",
            Self::UniqueSanctumRelics => "sanctum-relics",
        }
    }

    /// Human-readable sidebar / header label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Favorites => "Favorites",
            Self::Currency => "Currency",
            Self::Essences => "Essences",
            Self::Delirium => "Delirium",
            Self::Breach => "Breach",
            Self::Abyss => "Abyss",
            Self::Fragments => "Fragments",
            Self::Forgemarks => "Forgemarks",
            Self::Runes => "Runes",
            Self::Ritual => "Ritual",
            Self::SoulCores => "Soul Cores",
            Self::Idols => "Idols",
            Self::UncutGems => "Uncut Gems",
            Self::Expedition => "Expedition",
            Self::LineageSupportGems => "Lineage Gems",
            Self::Verisium => "Verisium",
            Self::UniqueArmours => "Armour",
            Self::UniqueWeapons => "Weapons",
            Self::UniqueAccessories => "Accessories",
            Self::UniqueJewels => "Jewels",
            Self::UniqueFlasks => "Flasks",
            Self::UniqueCharms => "Charms",
            Self::UniqueTablets => "Unique Tablets",
            Self::PrecursorTablets => "Precursor Tablets",
            Self::UniqueSanctumRelics => "Sanctum Relics",
        }
    }

    pub fn is_exchange(self) -> bool {
        EXCHANGE_CATEGORIES.contains(&self)
    }

    pub fn is_unique(self) -> bool {
        UNIQUE_CATEGORIES.contains(&self)
    }

    /// Generous case-insensitive CLI/slug parser.
    pub fn from_slug(raw: &str) -> Option<Self> {
        let norm: String = raw
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        match norm.as_str() {
            "favorites" | "fav" | "favs" | "starred" => Some(Self::Favorites),
            "currency" | "curr" | "orbs" => Some(Self::Currency),
            "essences" | "essence" => Some(Self::Essences),
            "delirium" | "deli" | "emotions" => Some(Self::Delirium),
            "breach" | "catalysts" => Some(Self::Breach),
            "abyss" => Some(Self::Abyss),
            "fragments" | "fragment" | "frags" => Some(Self::Fragments),
            "forgemarks" | "forgemark" => Some(Self::Forgemarks),
            "runes" | "rune" => Some(Self::Runes),
            "ritual" | "omens" => Some(Self::Ritual),
            "soulcores" | "soulcore" | "cores" => Some(Self::SoulCores),
            "idols" | "idol" => Some(Self::Idols),
            "uncutgems" | "uncut" | "gems" => Some(Self::UncutGems),
            "expedition" | "exp" => Some(Self::Expedition),
            "lineagesupportgems" | "lineagegems" | "lineage" => Some(Self::LineageSupportGems),
            "verisium" => Some(Self::Verisium),
            "uniquearmours" | "armour" | "armours" | "armor" => Some(Self::UniqueArmours),
            "uniqueweapons" | "weapons" | "weapon" => Some(Self::UniqueWeapons),
            "uniqueaccessories" | "accessories" | "accessory" => Some(Self::UniqueAccessories),
            "uniquejewels" | "jewels" | "jewel" => Some(Self::UniqueJewels),
            "uniqueflasks" | "flasks" | "flask" => Some(Self::UniqueFlasks),
            "uniquecharms" | "charms" | "charm" => Some(Self::UniqueCharms),
            "uniquetablets" | "tablets" | "tablet" => Some(Self::UniqueTablets),
            "precursortables" | "precursortablets" | "precursor" => Some(Self::PrecursorTablets),
            "uniquesanctumrelics" | "sanctumrelics" | "relics" | "sanctum" => {
                Some(Self::UniqueSanctumRelics)
            }
            _ => None,
        }
    }
}

/// Display currency unit selector matching PoE Overlay II's `ALL | Div | Chaos | Ex` switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MarketPriceUnit {
    #[default]
    All,
    Divine,
    Chaos,
    Exalted,
}

impl MarketPriceUnit {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Divine => "Div",
            Self::Chaos => "Chaos",
            Self::Exalted => "Ex",
        }
    }
}

/// Sort column for the Market table and `pcb market --sort`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MarketSort {
    #[default]
    Price,
    Volume24h,
    Change7d,
    Name,
}

/// Single item row in the Market Browser table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarketRow {
    pub id: String,
    pub name: String,
    pub base_type: Option<String>,
    pub category: String,
    pub price_div: f64,
    pub price_chaos: f64,
    pub price_ex: f64,
    pub volume_24h: f64,
    pub sparkline: Vec<f64>,
    pub change_7d_pct: f64,
    pub listing_count: Option<u32>,
    #[serde(default)]
    pub icon_url: Option<String>,
}

impl MarketRow {
    /// Stable key persisted in `market_favorites.json`.
    pub fn favorite_key(&self) -> String {
        format!("{}:{}", self.category, self.id)
    }

    /// Format `(value_text, unit_tag)` for display under `unit`.
    /// `unit_tag` is one of `"div"`, `"chaos"`, `"ex"`.
    pub fn format_price(&self, unit: MarketPriceUnit) -> (String, &'static str) {
        match unit {
            MarketPriceUnit::Divine => (fmt_price_num(self.price_div, true), "div"),
            MarketPriceUnit::Chaos => (fmt_price_num(self.price_chaos, false), "chaos"),
            MarketPriceUnit::Exalted => (fmt_price_num(self.price_ex, false), "ex"),
            MarketPriceUnit::All => {
                if self.price_div >= 1.0 {
                    (fmt_price_num(self.price_div, true), "div")
                } else if self.price_chaos >= 1.0 {
                    (fmt_price_num(self.price_chaos, false), "chaos")
                } else if self.price_ex >= 0.05 {
                    (fmt_price_num(self.price_ex, false), "ex")
                } else {
                    (fmt_price_num(self.price_chaos, false), "chaos")
                }
            }
        }
    }
}

fn fmt_price_num(v: f64, is_div: bool) -> String {
    if !v.is_finite() || v <= 0.0 {
        return "0".to_string();
    }
    if v >= 100.0 {
        format!("{:.0}", v)
    } else if v >= 10.0 {
        trim_trailing_zeros(format!("{:.1}", v))
    } else if v >= 0.1 || !is_div {
        trim_trailing_zeros(format!("{:.2}", v))
    } else if v >= 0.01 {
        trim_trailing_zeros(format!("{:.3}", v))
    } else {
        trim_trailing_zeros(format!("{:.4}", v))
    }
}

fn trim_trailing_zeros(s: String) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// Format 24h volume compactly (`109K`, `12.9K`, `6.63K`, `420`, `1.42M`) or listing count (`16 listed`).
pub fn format_volume_compact(vol: f64, listing_count: Option<u32>) -> String {
    if let Some(listings) = listing_count {
        return format!("{listings} listed");
    }
    if !vol.is_finite() || vol <= 0.0 {
        return "—".to_string();
    }
    if vol >= 1_000_000.0 {
        let m = vol / 1_000_000.0;
        if m >= 100.0 {
            format!("{m:.0}M")
        } else if m >= 10.0 {
            format!("{m:.1}M")
        } else {
            format!("{m:.2}M")
        }
    } else if vol >= 1_000.0 {
        let k = vol / 1_000.0;
        if k >= 100.0 {
            format!("{k:.0}K")
        } else if k >= 10.0 {
            format!("{k:.1}K")
        } else {
            format!("{k:.2}K")
        }
    } else {
        format!("{:.0}", vol.round())
    }
}

/// Cached per-category market snapshot persisted under `leagues/<slug>/market_cache/<cat>.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketCatalogSnapshot {
    pub league: String,
    pub category: MarketCategory,
    pub fetched_at: DateTime<Utc>,
    pub ex_per_div: f64,
    pub chaos_per_div: f64,
    pub rows: Vec<MarketRow>,
}

/// Filter `rows` by case-insensitive substring match against `name`, `base_type`, or `category`,
/// then sort deterministically by `sort` (`asc = false` -> descending).
pub fn filter_and_sort_rows(
    rows: &[MarketRow],
    query: &str,
    sort: MarketSort,
    asc: bool,
) -> Vec<MarketRow> {
    let q = query.trim().to_ascii_lowercase();
    let mut out: Vec<MarketRow> = rows
        .iter()
        .filter(|r| {
            if q.is_empty() {
                return true;
            }
            r.name.to_ascii_lowercase().contains(&q)
                || r.base_type
                    .as_deref()
                    .is_some_and(|b| b.to_ascii_lowercase().contains(&q))
                || r.category.to_ascii_lowercase().contains(&q)
        })
        .cloned()
        .collect();

    out.sort_by(|a, b| {
        let ord = match sort {
            MarketSort::Price => a
                .price_div
                .total_cmp(&b.price_div)
                .then_with(|| a.name.cmp(&b.name)),
            MarketSort::Volume24h => a
                .volume_24h
                .total_cmp(&b.volume_24h)
                .then_with(|| a.price_div.total_cmp(&b.price_div)),
            MarketSort::Change7d => a
                .change_7d_pct
                .total_cmp(&b.change_7d_pct)
                .then_with(|| a.price_div.total_cmp(&b.price_div)),
            MarketSort::Name => a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()),
        };
        if asc { ord } else { ord.reverse() }
    });
    out
}

fn extract_sparkline(val: &serde_json::Value) -> (Vec<f64>, f64) {
    let sp = val.get("sparkline").or_else(|| val.get("sparkLine"));
    let Some(sp) = sp else {
        return (Vec::new(), 0.0);
    };
    let change = sp
        .get("totalChange")
        .and_then(|v| v.as_f64())
        .filter(|v| v.is_finite())
        .unwrap_or(0.0);
    let pts = sp
        .get("data")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .collect::<Vec<f64>>()
        })
        .unwrap_or_default();
    (pts, change)
}

/// Parse a `poe.ninja` PoE2 Exchange JSON response (`/poe2/api/economy/exchange/current/overview`).
pub fn parse_exchange_catalog(
    league: &str,
    category: MarketCategory,
    body: &str,
    fetched_at: DateTime<Utc>,
) -> Result<MarketCatalogSnapshot> {
    let v: serde_json::Value =
        serde_json::from_str(body).context("failed to parse poe.ninja exchange JSON")?;
    let Some(lines) = v.get("lines").and_then(|l| l.as_array()) else {
        bail!("poe.ninja exchange payload missing lines array");
    };

    let (to_div, ex_per_div, chaos_per_div) = extract_rates(&v);

    let mut id_to_meta: HashMap<&str, (&str, Option<&str>, Option<&str>)> = HashMap::new();
    if let Some(items) = v.get("items").and_then(|i| i.as_array()) {
        for it in items {
            if let (Some(id), Some(name)) = (
                it.get("id").and_then(|x| x.as_str()),
                it.get("name").and_then(|x| x.as_str()),
            ) {
                let img = it.get("image").and_then(|x| x.as_str());
                let cat = it.get("category").and_then(|x| x.as_str());
                id_to_meta.insert(id, (name, img, cat));
            }
        }
    }

    let mut rows = Vec::with_capacity(lines.len());
    for line in lines {
        let Some(id) = line.get("id").and_then(|x| x.as_str()) else {
            continue;
        };
        let Some(pv) = line.get("primaryValue").and_then(|x| x.as_f64()) else {
            continue;
        };
        if !pv.is_finite() || pv < 0.0 {
            continue;
        }
        let Some(&(name, img, item_cat)) = id_to_meta.get(id) else {
            continue;
        };
        let price_div = pv * to_div;
        let price_ex = price_div * ex_per_div;
        let price_chaos = price_div * chaos_per_div;

        // `volumePrimaryValue` on poe.ninja's PoE2 exchange API is hourly volume in primary currency (Div).
        // Convert to estimated 24h item unit volume: `(volumePrimaryValue / primaryValue) * 24`.
        let vol_pv = line
            .get("volumePrimaryValue")
            .and_then(|x| x.as_f64())
            .filter(|x| x.is_finite() && *x >= 0.0)
            .unwrap_or(0.0);
        let volume_24h = if pv > 1e-12 { (vol_pv / pv) * 24.0 } else { 0.0 };

        let (sparkline, change_7d_pct) = extract_sparkline(line);

        rows.push(MarketRow {
            id: id.to_string(),
            name: name.to_string(),
            base_type: None,
            category: item_cat.unwrap_or_else(|| category.label()).to_string(),
            price_div,
            price_chaos,
            price_ex,
            volume_24h,
            sparkline,
            change_7d_pct,
            listing_count: None,
            icon_url: img.map(str::to_string),
        });
    }

    rows.sort_by(|a, b| {
        b.price_div
            .total_cmp(&a.price_div)
            .then_with(|| a.name.cmp(&b.name))
    });

    Ok(MarketCatalogSnapshot {
        league: league.to_string(),
        category,
        fetched_at,
        ex_per_div,
        chaos_per_div,
        rows,
    })
}

/// Parse a `poe.ninja` PoE2 Stash/Unique JSON response (`/poe2/api/economy/stash/current/item/overview`).
pub fn parse_unique_catalog(
    league: &str,
    category: MarketCategory,
    body: &str,
    fetched_at: DateTime<Utc>,
) -> Result<MarketCatalogSnapshot> {
    let v: serde_json::Value =
        serde_json::from_str(body).context("failed to parse poe.ninja uniques JSON")?;
    let Some(lines) = v.get("lines").and_then(|l| l.as_array()) else {
        bail!("poe.ninja uniques payload missing lines array");
    };

    let (to_div, ex_per_div, chaos_per_div) = extract_rates(&v);

    // Deduplicate uncorrupted variants by `(name, baseType)`, keeping the highest listing count.
    let mut best_by_key: HashMap<(String, String), MarketRow> = HashMap::new();
    for line in lines {
        if line
            .get("corrupted")
            .and_then(|x| x.as_bool())
            .unwrap_or(false)
        {
            continue;
        }
        let base = line.get("baseType").and_then(|x| x.as_str()).unwrap_or("");
        if base.starts_with("Runemastered ") || base.starts_with("Runeforged ") {
            continue;
        }
        let Some(name) = line.get("name").and_then(|x| x.as_str()) else {
            continue;
        };
        let Some(pv) = line.get("primaryValue").and_then(|x| x.as_f64()) else {
            continue;
        };
        if !pv.is_finite() || pv < 0.0 {
            continue;
        }
        let listings = line
            .get("listingCount")
            .and_then(|x| x.as_u64())
            .unwrap_or(0) as u32;
        let id = line
            .get("detailsId")
            .and_then(|x| x.as_str())
            .or_else(|| line.get("itemId").and_then(|x| x.as_str()))
            .map(str::to_string)
            .unwrap_or_else(|| {
                line.get("id")
                    .map(|x| x.to_string())
                    .unwrap_or_else(|| name.to_string())
            });
        let sub_cat = line
            .get("category")
            .and_then(|x| x.as_str())
            .unwrap_or_else(|| category.label());
        let icon = line.get("icon").and_then(|x| x.as_str()).map(str::to_string);
        let (sparkline, change_7d_pct) = extract_sparkline(line);

        let price_div = pv * to_div;
        let row = MarketRow {
            id,
            name: name.to_string(),
            base_type: (!base.is_empty()).then(|| base.to_string()),
            category: sub_cat.to_string(),
            price_div,
            price_chaos: price_div * chaos_per_div,
            price_ex: price_div * ex_per_div,
            volume_24h: listings as f64,
            sparkline,
            change_7d_pct,
            listing_count: Some(listings),
            icon_url: icon,
        };

        let key = (name.to_string(), base.to_string());
        best_by_key
            .entry(key)
            .and_modify(|existing| {
                if listings > existing.listing_count.unwrap_or(0) {
                    *existing = row.clone();
                }
            })
            .or_insert(row);
    }

    let mut rows: Vec<MarketRow> = best_by_key.into_values().collect();
    rows.sort_by(|a, b| {
        b.price_div
            .total_cmp(&a.price_div)
            .then_with(|| a.name.cmp(&b.name))
    });

    Ok(MarketCatalogSnapshot {
        league: league.to_string(),
        category,
        fetched_at,
        ex_per_div,
        chaos_per_div,
        rows,
    })
}

/// Path to `market_cache/<category>.json` for a league.
pub fn market_cache_path(state_dir: &Path, league: &str, category: MarketCategory) -> PathBuf {
    league_state_dir(state_dir, league)
        .join("market_cache")
        .join(format!("{}.json", category.slug()))
}

/// Path to `market_favorites.json` for a league.
pub fn market_favorites_path(state_dir: &Path, league: &str) -> PathBuf {
    league_state_dir(state_dir, league).join("market_favorites.json")
}

/// Load persisted market favorites (`HashSet<String>`) for `league`.
pub fn load_market_favorites(state_dir: &Path, league: &str) -> HashSet<String> {
    let path = market_favorites_path(state_dir, league);
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<HashSet<String>>(&raw).ok())
        .unwrap_or_default()
}

/// Atomically persist market favorites (`HashSet<String>`) for `league`.
pub fn save_market_favorites(
    state_dir: &Path,
    league: &str,
    favorites: &HashSet<String>,
) -> Result<()> {
    let path = market_favorites_path(state_dir, league);
    let mut sorted: Vec<&String> = favorites.iter().collect();
    sorted.sort();
    atomic_write_json(&path, &sorted)
}

/// Live `poe.ninja` PoE2 Market Browser client with 5-minute per-category disk cache.
pub struct MarketBrowserClient {
    state_dir: PathBuf,
    agent: ureq::Agent,
    last_req: Mutex<Option<Instant>>,
}

impl MarketBrowserClient {
    const BASE: &'static str = "https://poe.ninja";
    pub const CACHE_TTL: Duration = Duration::from_secs(300);
    const SPACING: Duration = Duration::from_millis(450);

    pub fn new(state_dir: impl AsRef<Path>) -> Self {
        let cfg = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(USER_AGENT)
            .build();
        Self {
            state_dir: state_dir.as_ref().to_path_buf(),
            agent: cfg.into(),
            last_req: Mutex::new(None),
        }
    }

    /// Returns `true` if `snap` is younger than the 5-minute TTL.
    pub fn is_fresh(snap: &MarketCatalogSnapshot) -> bool {
        (Utc::now() - snap.fetched_at)
            .to_std()
            .is_ok_and(|age| age < Self::CACHE_TTL)
    }

    /// Synchronously read cached snapshot for `category` from disk (0ms, zero network).
    pub fn load_cached_category(
        &self,
        league: &str,
        category: MarketCategory,
    ) -> Option<MarketCatalogSnapshot> {
        let path = market_cache_path(&self.state_dir, league, category);
        let raw = std::fs::read_to_string(&path).ok()?;
        serde_json::from_str::<MarketCatalogSnapshot>(&raw).ok()
    }

    /// Synchronously load all disk-cached categories for `league` (used on tab open & Favorites).
    pub fn load_all_cached_categories(
        &self,
        league: &str,
    ) -> HashMap<MarketCategory, MarketCatalogSnapshot> {
        let mut out = HashMap::new();
        for cat in MarketCategory::all_fetchable() {
            if let Some(snap) = self.load_cached_category(league, cat) {
                out.insert(cat, snap);
            }
        }
        out
    }

    /// Fetch a single market category, returning the 5-minute disk cache immediately unless
    /// stale or `force_refresh` is `true`. Falls back to stale disk cache on transient network failure.
    pub fn fetch_category(
        &self,
        league: &str,
        category: MarketCategory,
        force_refresh: bool,
    ) -> Result<MarketCatalogSnapshot> {
        let Some(api_type) = category.api_type() else {
            bail!("Favorites is a virtual category and cannot be fetched directly");
        };

        let existing = self.load_cached_category(league, category);
        if !force_refresh
            && let Some(ref snap) = existing
            && Self::is_fresh(snap)
        {
            return Ok(snap.clone());
        }

        // Polite request pacing between live poe.ninja requests
        {
            let mut guard = self.last_req.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(prev) = *guard {
                let elapsed = prev.elapsed();
                if elapsed < Self::SPACING {
                    std::thread::sleep(Self::SPACING - elapsed);
                }
            }
            *guard = Some(Instant::now());
        }

        let enc_league = url_encode(league);
        let url = if category.is_exchange() {
            format!(
                "{}/poe2/api/economy/exchange/current/overview?league={enc_league}&type={api_type}",
                Self::BASE
            )
        } else {
            format!(
                "{}/poe2/api/economy/stash/current/item/overview?league={enc_league}&type={api_type}",
                Self::BASE
            )
        };

        match self.agent.get(&url).call() {
            Ok(mut resp) => {
                let body = resp
                    .body_mut()
                    .read_to_string()
                    .context("failed to read poe.ninja response body")?;
                let now = Utc::now();
                let snap = if category.is_exchange() {
                    parse_exchange_catalog(league, category, &body, now)?
                } else {
                    parse_unique_catalog(league, category, &body, now)?
                };
                let cache_path = market_cache_path(&self.state_dir, league, category);
                let _ = atomic_write_json(&cache_path, &snap);
                Ok(snap)
            }
            Err(err) => {
                if let Some(stale) = existing {
                    Ok(stale)
                } else {
                    Err(err).with_context(|| {
                        format!(
                            "poe.ninja request failed for {} ({})",
                            category.label(),
                            league
                        )
                    })
                }
            }
        }
    }

    /// Collect all favorited rows across all cached categories for `league`.
    pub fn collect_favorites_rows(
        snapshots: &HashMap<MarketCategory, MarketCatalogSnapshot>,
        favorites: &HashSet<String>,
    ) -> Vec<MarketRow> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for cat in MarketCategory::all_fetchable() {
            if let Some(snap) = snapshots.get(&cat) {
                for row in &snap.rows {
                    let key = row.favorite_key();
                    if favorites.contains(&key) && seen.insert(key) {
                        out.push(row.clone());
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_exchange_catalog_extracts_prices_volume_and_sparkline() {
        let sample = r#"{
            "core": {
                "rates": { "exalted": 280.0, "chaos": 20.0 },
                "primary": "divine",
                "secondary": "chaos"
            },
            "lines": [
                {
                    "id": "reaver-catalyst",
                    "primaryValue": 0.25,
                    "volumePrimaryValue": 1250.0,
                    "sparkline": { "totalChange": 15.2, "data": [0.0, -5.0, 10.0, 15.2] }
                },
                {
                    "id": "breachstone",
                    "primaryValue": 0.50,
                    "volumePrimaryValue": 300.0,
                    "sparkline": { "totalChange": -46.2, "data": [0.0, -20.0, -46.2] }
                }
            ],
            "items": [
                { "id": "reaver-catalyst", "name": "Reaver Catalyst", "image": "https://assets.poe.ninja/reaver.webp", "category": "Breach" },
                { "id": "breachstone", "name": "Breachstone", "image": "https://assets.poe.ninja/breachstone.webp", "category": "Breach" }
            ]
        }"#;

        let now = Utc::now();
        let snap = parse_exchange_catalog("Conquerors of Wraeclast", MarketCategory::Breach, sample, now)
            .expect("parse exchange");
        assert_eq!(snap.rows.len(), 2);
        assert!((snap.ex_per_div - 280.0).abs() < 1e-6);
        assert!((snap.chaos_per_div - 20.0).abs() < 1e-6);

        // Sorted descending by price_div -> Breachstone first
        let first = &snap.rows[0];
        assert_eq!(first.name, "Breachstone");
        assert!((first.price_div - 0.50).abs() < 1e-6);
        assert!((first.price_chaos - 10.0).abs() < 1e-6);
        assert!((first.price_ex - 140.0).abs() < 1e-6);
        assert!((first.volume_24h - 14_400.0).abs() < 1e-3);
        assert!((first.change_7d_pct - (-46.2)).abs() < 1e-6);
        assert_eq!(first.sparkline, vec![0.0, -20.0, -46.2]);

        let second = &snap.rows[1];
        assert_eq!(second.name, "Reaver Catalyst");
        assert!((second.volume_24h - 120_000.0).abs() < 1e-3);
        assert_eq!(format_volume_compact(second.volume_24h, None), "120K");
    }

    #[test]
    fn parse_unique_catalog_filters_corrupted_dedupes_and_handles_null_sparkline() {
        let sample = r#"{
            "core": {
                "rates": { "exalted": 260.0, "chaos": 20.0 },
                "primary": "divine"
            },
            "lines": [
                {
                    "id": 1,
                    "detailsId": "temporalis-silk-robe",
                    "name": "Temporalis",
                    "baseType": "Silk Robe",
                    "category": "Body Armour",
                    "primaryValue": 1300.0,
                    "listingCount": 16,
                    "corrupted": false,
                    "sparkLine": { "totalChange": 188.9, "data": [null, 0.0, 98.2, 188.9] }
                },
                {
                    "id": 2,
                    "detailsId": "temporalis-silk-robe-corrupted",
                    "name": "Temporalis",
                    "baseType": "Silk Robe",
                    "category": "Body Armour",
                    "primaryValue": 900.0,
                    "listingCount": 50,
                    "corrupted": true,
                    "sparkLine": { "totalChange": -10.0, "data": [0.0, -10.0] }
                },
                {
                    "id": 3,
                    "detailsId": "pragmatism-runemastered",
                    "name": "Pragmatism",
                    "baseType": "Runemastered Explorer Armour",
                    "category": "Body Armour",
                    "primaryValue": 80.0,
                    "listingCount": 2,
                    "corrupted": false
                }
            ]
        }"#;

        let snap = parse_unique_catalog("Conquerors of Wraeclast", MarketCategory::UniqueArmours, sample, Utc::now())
            .expect("parse unique");
        assert_eq!(snap.rows.len(), 1);
        let row = &snap.rows[0];
        assert_eq!(row.name, "Temporalis");
        assert_eq!(row.base_type.as_deref(), Some("Silk Robe"));
        assert_eq!(row.listing_count, Some(16));
        assert_eq!(row.sparkline, vec![0.0, 98.2, 188.9]);
        assert!((row.change_7d_pct - 188.9).abs() < 1e-6);
        assert_eq!(format_volume_compact(row.volume_24h, row.listing_count), "16 listed");
    }

    #[test]
    fn category_slug_roundtrip_and_favorites_disk_persistence() {
        for cat in MarketCategory::all_fetchable() {
            assert_eq!(MarketCategory::from_slug(cat.slug()), Some(cat));
            assert_eq!(
                MarketCategory::from_slug(cat.api_type().unwrap()),
                Some(cat)
            );
        }
        assert_eq!(MarketCategory::from_slug("favorites"), Some(MarketCategory::Favorites));

        let tmp = std::env::temp_dir().join(format!(
            "poe2_market_browser_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let mut favs = HashSet::new();
        favs.insert("Breach:reaver-catalyst".to_string());
        favs.insert("Currency:divine".to_string());
        save_market_favorites(&tmp, "Conquerors of Wraeclast", &favs).expect("save favs");
        let loaded = load_market_favorites(&tmp, "Conquerors of Wraeclast");
        assert_eq!(loaded, favs);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn format_volume_and_price_units() {
        assert_eq!(format_volume_compact(109_400.0, None), "109K");
        assert_eq!(format_volume_compact(12_900.0, None), "12.9K");
        assert_eq!(format_volume_compact(6_630.0, None), "6.63K");
        assert_eq!(format_volume_compact(420.0, None), "420");
        assert_eq!(format_volume_compact(1_450_000.0, None), "1.45M");

        let row = MarketRow {
            id: "reaver".into(),
            name: "Reaver Catalyst".into(),
            base_type: None,
            category: "Breach".into(),
            price_div: 0.25,
            price_chaos: 5.0,
            price_ex: 70.0,
            volume_24h: 109_000.0,
            sparkline: vec![0.0, 5.0],
            change_7d_pct: 5.0,
            listing_count: None,
            icon_url: None,
        };
        assert_eq!(row.format_price(MarketPriceUnit::All), ("5".into(), "chaos"));
        assert_eq!(row.format_price(MarketPriceUnit::Divine), ("0.25".into(), "div"));
        assert_eq!(row.format_price(MarketPriceUnit::Exalted), ("70".into(), "ex"));
    }
}
