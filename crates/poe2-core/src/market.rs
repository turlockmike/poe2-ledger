//! Market pricing clients: poe.ninja (15 exchange + 9 unique categories, disk cache + ETag + 1s spacing)
//! and PoE2 Trade API (`status: securable` / `available`, `X-Rate-Limit-Ip` tracking, circuit breaker,
//! price-fixer second-cheapest filter, 10m query cache).

use crate::models::PriceTier;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const USER_AGENT: &str = concat!(
    "poe2-crafting-bench/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/turlockmike/poe2-ledger)"
);

pub const EXCHANGE_TYPES: &[&str] = &[
    "Currency",
    "Ritual",
    "Fragments",
    "Forgemarks",
    "Essences",
    "SoulCores",
    "Idols",
    "Runes",
    "Delirium",
    "Verisium",
    "Expedition",
    "Abyss",
    "Breach",
    "UncutGems",
    "LineageSupportGems",
];

pub const UNIQUE_TYPES: &[&str] = &[
    "UniqueArmours",
    "UniqueWeapons",
    "UniqueAccessories",
    "UniqueJewels",
    "UniqueFlasks",
    "UniqueCharms",
    "UniqueSanctumRelics",
    "UniqueTablets",
    "PrecursorTablets",
];

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub divine: f64,
    pub exalted: f64,
    pub chaos: f64,
    pub listings: Option<u32>,
    pub category: String,
    /// True when cross-source comparison (GGG Hourly CX vs poe.ninja) detected a >=10x ratio
    /// discrepancy (fat-finger or manipulation spike).
    #[serde(default, skip_serializing_if = "is_false")]
    pub price_outlier: bool,
    /// True when GGG Hourly CX shows fewer than 10 traded units over the 1-6h adaptive window
    /// or no single trading pair holds >= 20% volume share.
    #[serde(default, skip_serializing_if = "is_false")]
    pub thin_liquidity: bool,
    /// Optional GGG Hourly CX widest-volume-path price in Divine Orbs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cx_divine: Option<f64>,
    /// Optional GGG Hourly CX total traded units across the adaptive 1-6h window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cx_volume_units: Option<u64>,
    /// Original poe.ninja Divine price preserved whenever `apply_cx_guard` overrides an outlier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ninja_divine: Option<f64>,
}

impl Price {
    /// Construct a standard [`Price`] with default cross-source quality metadata.
    pub fn simple(divine: f64, exalted: f64, chaos: f64, category: impl Into<String>) -> Self {
        Self {
            divine,
            exalted,
            chaos,
            listings: None,
            category: category.into(),
            ..Default::default()
        }
    }
    /// Color tiers in Divines:
    /// - `< 1.0d`        -> Low (grey)
    /// - `1.0d ..= 5.0d` -> High (light yellow)
    /// - `> 5.0d`        -> Divine (green)
    pub fn tier(&self) -> PriceTier {
        if self.divine > 5.0 {
            PriceTier::Divine
        } else if self.divine >= 1.0 {
            PriceTier::High
        } else {
            PriceTier::Low
        }
    }

    pub fn format_in(&self, unit: &str) -> String {
        let prefix = if self.listings.is_some_and(|l| l < 5) {
            "~"
        } else {
            ""
        };
        if unit == "div" || unit == "d" || unit == "divine" {
            return format!("{prefix}{:.2}d", self.divine);
        }
        if self.divine >= 1.0 {
            format!("{prefix}{:.2}d", self.divine)
        } else if unit == "chaos" && self.chaos > 0.0 {
            format!("{prefix}{} chaos", trim_dec(self.chaos, 2))
        } else {
            format!("{prefix}{} ex", trim_dec(self.exalted, 1))
        }
    }

    pub fn below_floor(&self, floor_val: f64, floor_unit: &str, ex_per_div: f64, chaos_per_div: f64) -> bool {
        if floor_val <= 0.0 {
            return false;
        }
        let floor_div = match floor_unit {
            "div" | "divine" => floor_val,
            "chaos" if chaos_per_div > 0.0 => floor_val / chaos_per_div,
            _ if ex_per_div > 0.0 => floor_val / ex_per_div,
            _ => 0.0,
        };
        let displayed_div = if self.divine >= 1.0 {
            (self.divine * 100.0).round() / 100.0
        } else if floor_unit == "chaos" && chaos_per_div > 0.0 {
            ((self.chaos * 100.0).round() / 100.0) / chaos_per_div
        } else if ex_per_div > 0.0 {
            ((self.exalted * 10.0).round() / 10.0) / ex_per_div
        } else {
            self.divine
        };
        displayed_div + 1e-9 < floor_div
    }
}

fn trim_dec(v: f64, places: usize) -> String {
    let s = format!("{v:.places$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PriceBook {
    pub league: String,
    pub fetched_at: Option<DateTime<Utc>>,
    pub ex_per_div: f64,
    pub chaos_per_div: f64,
    currency_rate_locked: bool,
    pub by_name: HashMap<String, Price>,
    pub images: HashMap<String, (String, String)>,
    /// GGG/poe.ninja exchange slug (`"divine"`, `"exalted"`, `"perfect-exalted-orb"`) -> canonical item name.
    #[serde(default)]
    pub id_to_name: HashMap<String, String>,
}

impl PriceBook {
    pub fn new(league: impl Into<String>) -> Self {
        Self {
            league: league.into(),
            ..Default::default()
        }
    }

    pub fn find(&self, name: &str) -> Option<&Price> {
        self.by_name.get(name)
    }

    pub fn parse_exchange_json(&mut self, category: &str, body: &str) -> anyhow::Result<usize> {
        let v: serde_json::Value = serde_json::from_str(body)?;
        let Some(lines) = v.get("lines").and_then(|l| l.as_array()) else {
            anyhow::bail!("poe.ninja exchange missing lines array");
        };
        if lines.is_empty() {
            return Ok(0);
        }

        let (to_div, ex_per_div, chaos_per_div) = extract_rates(&v);
        if (category == "Currency" || !self.currency_rate_locked) && ex_per_div > 0.0 {
            self.ex_per_div = ex_per_div;
            self.chaos_per_div = chaos_per_div;
            if category == "Currency" {
                self.currency_rate_locked = true;
            }
        }

        let mut id_to_item: HashMap<&str, (&str, Option<&str>)> = HashMap::new();
        if let Some(items) = v.get("items").and_then(|i| i.as_array()) {
            for it in items {
                if let (Some(id), Some(name)) = (
                    it.get("id").and_then(|x| x.as_str()),
                    it.get("name").and_then(|x| x.as_str()),
                ) {
                    let img = it.get("image").and_then(|x| x.as_str());
                    id_to_item.insert(id, (name, img));
                    self.id_to_name
                        .insert(id.to_ascii_lowercase(), name.to_string());
                }
            }
        }

        let mut added = 0usize;
        for line in lines {
            let Some(id) = line.get("id").and_then(|x| x.as_str()) else {
                continue;
            };
            let Some(pv) = line.get("primaryValue").and_then(|x| x.as_f64()) else {
                continue;
            };
            let Some(&(name, img)) = id_to_item.get(id) else {
                continue;
            };
            if let Some(im) = img {
                self.images
                    .insert(name.to_string(), (im.to_string(), category.to_string()));
            }
            let divine = pv * to_div;
            let ex = divine * self.ex_per_div;
            let ch = divine * self.chaos_per_div;
            self.by_name.insert(
                name.to_string(),
                Price {
                    divine,
                    exalted: ex,
                    chaos: ch,
                    listings: None,
                    category: category.to_string(),
                    ..Default::default()
                },
            );
            added += 1;
        }
        Ok(added)
    }

    pub fn parse_uniques_json(&mut self, category: &str, body: &str) -> anyhow::Result<usize> {
        let v: serde_json::Value = serde_json::from_str(body)?;
        let Some(lines) = v.get("lines").and_then(|l| l.as_array()) else {
            anyhow::bail!("poe.ninja uniques missing lines array");
        };
        if lines.is_empty() {
            return Ok(0);
        }
        let (to_div, ex_per_div, chaos_per_div) = extract_rates(&v);
        if !self.currency_rate_locked && self.ex_per_div == 0.0 && ex_per_div > 0.0 {
            self.ex_per_div = ex_per_div;
            self.chaos_per_div = chaos_per_div;
        }

        let mut best_by_name: HashMap<String, (u32, f64)> = HashMap::new();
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
            let listings = line
                .get("listingCount")
                .and_then(|x| x.as_u64())
                .unwrap_or(0) as u32;
            best_by_name
                .entry(name.to_string())
                .and_modify(|e| {
                    if listings > e.0 {
                        *e = (listings, pv);
                    }
                })
                .or_insert((listings, pv));
        }

        let added = best_by_name.len();
        for (name, (listings, pv)) in best_by_name {
            let divine = pv * to_div;
            self.by_name.insert(
                name,
                Price {
                    divine,
                    exalted: divine * self.ex_per_div,
                    chaos: divine * self.chaos_per_div,
                    listings: Some(listings),
                    category: category.to_string(),
                    ..Default::default()
                },
            );
        }
        Ok(added)
    }
}

pub(crate) fn extract_rates(v: &serde_json::Value) -> (f64, f64, f64) {
    let core = v.get("core");
    let primary = core
        .and_then(|c| c.get("primary"))
        .and_then(|p| p.as_str())
        .unwrap_or("divine");
    let rates = core.and_then(|c| c.get("rates")).and_then(|r| r.as_object());
    let rate = |id: &str| -> f64 {
        if id == primary {
            1.0
        } else {
            rates
                .and_then(|m| m.get(id))
                .and_then(|x| x.as_f64())
                .unwrap_or(0.0)
        }
    };
    let to_div = rate("divine");
    if to_div <= 0.0 {
        return (1.0, 0.0, 0.0);
    }
    let ex_per_div = rate("exalted") / to_div;
    let chaos_per_div = rate("chaos") / to_div;
    (to_div, ex_per_div, chaos_per_div)
}

// ----------------------------------------------------------------------------- NinjaClient (disk cache + ETag)

#[derive(Debug, Serialize, Deserialize)]
struct CachedBody {
    fetched_at: DateTime<Utc>,
    etag: Option<String>,
    body: String,
}

pub struct NinjaClient {
    cache_dir: PathBuf,
    agent: ureq::Agent,
    last_req: Mutex<Option<Instant>>,
}

impl NinjaClient {
    const BASE: &'static str = "https://poe.ninja";
    const TTL: Duration = Duration::from_secs(300);
    const SPACING: Duration = Duration::from_secs(1);

    pub fn new(cache_dir: impl AsRef<Path>) -> Self {
        let cfg = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(USER_AGENT)
            .build();
        Self {
            cache_dir: cache_dir.as_ref().to_path_buf(),
            agent: cfg.into(),
            last_req: Mutex::new(None),
        }
    }

    pub fn list_leagues(&self) -> anyhow::Result<Vec<String>> {
        let url = format!("{}/poe2/api/economy/leagues", Self::BASE);
        let cache = self.cache_dir.join("leagues.json");
        let (body, _) = self.get_cached(&url, &cache, false)?;
        let arr: Vec<serde_json::Value> = serde_json::from_str(&body)?;
        let mut out = Vec::new();
        for item in &arr {
            if let Some(name) = item.get("name").and_then(|n| n.as_str())
                && !name.is_empty()
                && !out.iter().any(|existing: &String| existing == name)
            {
                out.push(name.to_string());
            }
        }
        if out.is_empty() {
            out.push("Standard".to_string());
        }
        Ok(out)
    }

    pub fn default_league(&self) -> anyhow::Result<String> {
        let leagues = self.list_leagues()?;
        for name in &leagues {
            if !name.starts_with("HC ")
                && name != "Standard"
                && name != "Hardcore"
                && name != "Early Access"
            {
                return Ok(name.clone());
            }
        }
        Ok(leagues
            .into_iter()
            .next()
            .unwrap_or_else(|| "Standard".to_string()))
    }

    /// Synchronously load any existing on-disk `poe.ninja` cache for `league` (~10ms, zero network)
    /// so PoE2 Crafting Bench renders real prices on Frame 1 while a fresh background sync runs.
    pub fn load_cached_book(&self, league: &str) -> PriceBook {
        let mut book = PriceBook::new(league);
        let safe_league: String = league
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let league_dir = self.cache_dir.join(&safe_league);
        if !league_dir.is_dir() {
            return book;
        }
        let mut latest_fetched: Option<DateTime<Utc>> = None;
        for &cat in EXCHANGE_TYPES {
            let cache = league_dir.join(format!("{cat}.json"));
            if let Ok(raw) = std::fs::read_to_string(&cache)
                && let Ok(c) = serde_json::from_str::<CachedBody>(&raw)
                && book.parse_exchange_json(cat, &c.body).is_ok()
            {
                latest_fetched = Some(latest_fetched.map_or(c.fetched_at, |p| p.max(c.fetched_at)));
            }
        }
        for &cat in UNIQUE_TYPES {
            let cache = league_dir.join(format!("{cat}.json"));
            if let Ok(raw) = std::fs::read_to_string(&cache)
                && let Ok(c) = serde_json::from_str::<CachedBody>(&raw)
                && book.parse_uniques_json(cat, &c.body).is_ok()
            {
                latest_fetched = Some(latest_fetched.map_or(c.fetched_at, |p| p.max(c.fetched_at)));
            }
        }
        book.fetched_at = if book.by_name.is_empty() {
            None
        } else {
            latest_fetched
        };
        book
    }

    /// Load the cached `poe.ninja` `PriceBook` for `league` in `0ms` when fresh (`<= max_age_secs`),
    /// or transparently refresh ONLY the `EXCHANGE_TYPES` categories when the cache is missing or
    /// stale (`> max_age_secs`). Falls back cleanly to the cached book on any network error.
    pub fn load_or_refresh_exchange(&self, league: &str, max_age_secs: u64) -> PriceBook {
        let mut book = self.load_cached_book(league);
        if !book.by_name.is_empty()
            && let Some(ts) = book.fetched_at
        {
            let age_s = (Utc::now() - ts).num_seconds();
            if age_s >= 0 && (age_s as u64) <= max_age_secs {
                return book;
            }
        }
        let safe_league: String = league
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let league_dir = self.cache_dir.join(&safe_league);
        if std::fs::create_dir_all(&league_dir).is_err() {
            return book;
        }
        let enc_league = url_encode(league);
        let mut latest_fetched = book.fetched_at;
        for &cat in EXCHANGE_TYPES {
            let url = format!(
                "{}/poe2/api/economy/exchange/current/overview?league={enc_league}&type={cat}",
                Self::BASE
            );
            let cache = league_dir.join(format!("{cat}.json"));
            if let Ok((body, ts)) = self.get_cached(&url, &cache, false)
                && book.parse_exchange_json(cat, &body).is_ok()
            {
                latest_fetched = Some(latest_fetched.map_or(ts, |prev| prev.max(ts)));
            }
        }
        if !book.by_name.is_empty() {
            book.fetched_at = latest_fetched;
        }
        book
    }

    pub fn fetch_book(&self, league: &str, force_refresh: bool) -> anyhow::Result<PriceBook> {
        let mut book = PriceBook::new(league);
        let safe_league: String = league
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let league_dir = self.cache_dir.join(&safe_league);
        std::fs::create_dir_all(&league_dir)?;
        let enc_league = url_encode(league);
        let mut latest_fetched: Option<DateTime<Utc>> = None;

        for &cat in EXCHANGE_TYPES {
            let url = format!(
                "{}/poe2/api/economy/exchange/current/overview?league={enc_league}&type={cat}",
                Self::BASE
            );
            let cache = league_dir.join(format!("{cat}.json"));
            if let Ok((body, ts)) = self.get_cached(&url, &cache, force_refresh)
                && book.parse_exchange_json(cat, &body).is_ok()
            {
                latest_fetched = Some(latest_fetched.map_or(ts, |prev| prev.max(ts)));
            }
        }
        for &cat in UNIQUE_TYPES {
            let url = format!(
                "{}/poe2/api/economy/stash/current/item/overview?league={enc_league}&type={cat}",
                Self::BASE
            );
            let cache = league_dir.join(format!("{cat}.json"));
            if let Ok((body, ts)) = self.get_cached(&url, &cache, force_refresh)
                && book.parse_uniques_json(cat, &body).is_ok()
            {
                latest_fetched = Some(latest_fetched.map_or(ts, |prev| prev.max(ts)));
            }
        }
        book.fetched_at = if book.by_name.is_empty() {
            None
        } else {
            latest_fetched
        };
        Ok(book)
    }

    fn get_cached(
        &self,
        url: &str,
        cache_path: &Path,
        force: bool,
    ) -> anyhow::Result<(String, DateTime<Utc>)> {
        let existing: Option<CachedBody> = std::fs::read_to_string(cache_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());
        if !force
            && let Some(ref c) = existing
            && (Utc::now() - c.fetched_at).to_std().unwrap_or(Self::TTL) < Self::TTL
        {
            return Ok((c.body.clone(), c.fetched_at));
        }

        // Enforce 1s spacing between live poe.ninja requests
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

        let mut req = self.agent.get(url);
        if let Some(etag) = existing.as_ref().and_then(|c| c.etag.as_deref()) {
            req = req.header("If-None-Match", etag);
        }

        match req.call() {
            Ok(mut resp) => {
                let status = resp.status().as_u16();
                if status == 304
                    && let Some(mut c) = existing
                {
                    let now = Utc::now();
                    c.fetched_at = now;
                    let _ = atomic_write_json(cache_path, &c);
                    return Ok((c.body, now));
                }
                let etag = resp
                    .headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string());
                let body = resp.body_mut().read_to_string()?;
                let now = Utc::now();
                let entry = CachedBody {
                    fetched_at: now,
                    etag,
                    body: body.clone(),
                };
                let _ = atomic_write_json(cache_path, &entry);
                Ok((body, now))
            }
            Err(e) => {
                if let Some(c) = existing {
                    Ok((c.body, c.fetched_at))
                } else {
                    Err(e.into())
                }
            }
        }
    }
}

// ----------------------------------------------------------------------------- Trade2 Client (rate limited, securable)

#[derive(Debug, Clone)]
pub struct RateBucket {
    rules: Vec<(usize, Duration)>,
    hits: VecDeque<Instant>,
    blocked_until: Option<Instant>,
}

impl Default for RateBucket {
    fn default() -> Self {
        Self {
            rules: vec![(3, Duration::from_secs(10))],
            hits: VecDeque::new(),
            blocked_until: None,
        }
    }
}

impl RateBucket {
    pub fn with_rules(rules: Vec<(usize, Duration)>) -> Self {
        Self {
            rules,
            hits: VecDeque::new(),
            blocked_until: None,
        }
    }

    fn parse_rules(header: &str) -> Vec<(usize, Duration)> {
        let mut parsed = Vec::new();
        for part in header.split(',') {
            let cols: Vec<&str> = part.trim().split(':').collect();
            if cols.len() >= 2
                && let (Ok(max), Ok(secs)) = (cols[0].parse::<usize>(), cols[1].parse::<u64>())
            {
                parsed.push((max.saturating_sub(1).max(1), Duration::from_secs(secs)));
            }
        }
        parsed
    }

    pub fn update_from_header(&mut self, header: &str) {
        let parsed = Self::parse_rules(header);
        if !parsed.is_empty() {
            self.rules = parsed;
        }
    }

    fn apply_state_header_with_rules(&mut self, state_header: &str, rules: &[(usize, Duration)]) {
        let now = Instant::now();
        for (idx, part) in state_header.split(',').enumerate() {
            let cols: Vec<&str> = part.trim().split(':').collect();
            if cols.len() >= 3
                && let (Ok(cur), Ok(secs), Ok(penalty)) = (
                    cols[0].parse::<usize>(),
                    cols[1].parse::<u64>(),
                    cols[2].parse::<u64>(),
                )
            {
                if penalty > 0 {
                    self.block_until(now + Duration::from_secs(penalty + 2));
                } else if let Some(&(safe_max, _)) = rules.get(idx) {
                    let max_hits = safe_max.saturating_add(1);
                    if cur >= safe_max {
                        // Another client on this IP (or our own burst) reached the safe ceiling
                        // for this window — honor the full window (up to 300s + 1s buffer)
                        // instead of clamping GGG's 300s rule down to 65s and tripping a 600s 429 penalty.
                        self.block_until(now + Duration::from_secs(secs.clamp(1, 300) + 1));
                    } else if cur.saturating_mul(2) >= max_hits {
                        // Reserve 50% headroom across short and long (60s/300s) sliding windows
                        // matching `poe2_merchant::rate_limit` so multi-query buyout sweeps never
                        // burst into GGG's 600s search IP penalty.
                        let window_ms = secs.clamp(1, 300).saturating_mul(1000);
                        let remaining = max_hits.saturating_sub(cur).max(1) as u64;
                        let spread_ms = window_ms / remaining;
                        let avg_slot_ms = window_ms / (max_hits.max(1) as u64);
                        let pace_ms = if cur.saturating_mul(10) >= max_hits.saturating_mul(8) {
                            spread_ms.max(avg_slot_ms).min(window_ms)
                        } else {
                            avg_slot_ms.saturating_mul(2).max(3_000).min(window_ms)
                        };
                        self.block_until(now + Duration::from_millis(pace_ms));
                    }
                }
            }
        }
    }

    /// Incorporate GGG's `x-rate-limit-ip-state` (`cur:secs:penalty,...`) header so shared IP
    /// usage (browser / Studio) paces cleanly before hitting 429.
    pub fn update_from_state_header(&mut self, state_header: &str) {
        let rules = self.rules.clone();
        self.apply_state_header_with_rules(state_header, &rules);
    }

    /// Apply a `(rules_header, state_header)` pair (e.g. `x-rate-limit-account` +
    /// `x-rate-limit-account-state`) without clobbering primary IP rules unless
    /// `replace_rules` is true.
    pub fn update_from_named_headers(
        &mut self,
        rules_header: Option<&str>,
        state_header: Option<&str>,
        replace_rules: bool,
    ) {
        let parsed = rules_header.map(Self::parse_rules).filter(|r| !r.is_empty());
        if replace_rules
            && let Some(ref r) = parsed
        {
            self.rules = r.clone();
        }
        if let Some(shdr) = state_header {
            let rules_owned = match parsed {
                Some(r) => r,
                None => self.rules.clone(),
            };
            self.apply_state_header_with_rules(shdr, &rules_owned);
        }
    }

    pub fn block_for(&mut self, dur: Duration) {
        self.block_until(Instant::now() + dur);
    }

    pub fn block_until(&mut self, until: Instant) {
        self.blocked_until = Some(match self.blocked_until {
            Some(prev) => prev.max(until),
            None => until,
        });
    }

    pub fn wait_needed(&mut self) -> Duration {
        self.wait_needed_at(Instant::now())
    }

    pub fn wait_needed_at(&mut self, now: Instant) -> Duration {
        let mut wait = Duration::ZERO;
        if let Some(until) = self.blocked_until
            && until > now
        {
            wait = wait.max(until - now);
        }
        let max_window = self
            .rules
            .iter()
            .map(|&(_, w)| w)
            .max()
            .unwrap_or(Duration::ZERO);
        while self
            .hits
            .front()
            .is_some_and(|&t| now.saturating_duration_since(t) >= max_window)
        {
            self.hits.pop_front();
        }
        for &(max, window) in &self.rules {
            if max == 0 {
                continue;
            }
            let mut in_window = self
                .hits
                .iter()
                .copied()
                .filter(|&t| now.saturating_duration_since(t) < window);
            let count = in_window.clone().count();
            if count >= max
                && let Some(oldest) = in_window.nth(count - max)
            {
                let rem = window.saturating_sub(now.saturating_duration_since(oldest));
                wait = wait.max(rem);
            }
        }
        wait
    }

    pub fn record_hit(&mut self) {
        self.record_hit_at(Instant::now());
    }

    pub fn record_hit_at(&mut self, now: Instant) {
        self.hits.push_back(now);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TradeQuote {
    pub divine: f64,
    pub total_listings: u32,
    pub sampled_prices: Vec<f64>,
}

/// One item fetched from a public account buyout stash search on Trade2
/// (e.g. Wisdom-priced Craft Stash tabs at `997`/`998`/`999 wisdom`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TradeStashEntry {
    pub id: String,
    pub tab: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub price_tag: String,
    pub name: String,
    pub base_type: String,
    pub rarity: String,
    pub ilvl: u8,
    pub item_text: String,
}

/// One item fetched from a public account instant-buyout (`status: securable`) Merchant Tab
/// search on Trade2. Preserves `indexed_utc`, exact buyout `price_amount`/`price_currency`,
/// stash placement, and canonical PoE2 `item_text` for native repricing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TradeMerchantEntry {
    pub id: String,
    pub tab: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub price_amount: f64,
    pub price_currency: String,
    pub price_tag: String,
    pub indexed_utc: String,
    pub name: String,
    pub base_type: String,
    pub rarity: String,
    pub ilvl: u8,
    pub item_text: String,
}

pub struct TradeClient {
    agent: ureq::Agent,
    state: Mutex<TradeState>,
    rate_limit_path: Option<PathBuf>,
    state_dir: Option<PathBuf>,
}

#[derive(Default)]
struct TradeState {
    search_limit: RateBucket,
    fetch_limit: RateBucket,
    failures: u32,
    circuit_until: Option<Instant>,
    session_cookie: Option<String>,
    static_currencies: HashMap<String, String>,
    static_currencies_retry_after: Option<Instant>,
    cache: HashMap<String, (Instant, TradeQuote)>,
}

fn normalize_session_cookie_token(raw: Option<String>) -> Option<String> {
    let raw = raw?;
    let trimmed = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let candidate = if let Some(idx) = lower.find("poesessid=") {
        let after = &trimmed[idx + "poesessid=".len()..];
        after
            .split(|c: char| c == ';' || c.is_whitespace() || c == '"' || c == '\'')
            .next()
            .unwrap_or("")
    } else {
        trimmed
            .split(|c: char| c == ';' || c.is_whitespace() || c == '"' || c == '\'')
            .next()
            .unwrap_or("")
    };
    let clean: String = candidate
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect();
    (!clean.is_empty()).then_some(clean)
}

fn update_bucket_from_headers<T>(bucket: &mut RateBucket, resp: &ureq::http::Response<T>) {
    let ip_hdr = resp
        .headers()
        .get("x-rate-limit-ip")
        .and_then(|v| v.to_str().ok());
    let ip_state = resp
        .headers()
        .get("x-rate-limit-ip-state")
        .and_then(|v| v.to_str().ok());
    bucket.update_from_named_headers(ip_hdr, ip_state, true);

    let acct_hdr = resp
        .headers()
        .get("x-rate-limit-account")
        .and_then(|v| v.to_str().ok());
    let acct_state = resp
        .headers()
        .get("x-rate-limit-account-state")
        .and_then(|v| v.to_str().ok());
    if acct_hdr.is_some() || acct_state.is_some() {
        bucket.update_from_named_headers(acct_hdr, acct_state, ip_hdr.is_none());
    }
}

impl TradeClient {
    const BASE: &'static str = "https://www.pathofexile.com";
    const MAX_WAIT: Duration = Duration::from_secs(30);
    const CACHE_TTL: Duration = Duration::from_secs(600);
    const STATIC_RETRY_COOLDOWN: Duration = Duration::from_secs(300);

    fn build_agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(USER_AGENT)
            .http_status_as_error(false)
            .build()
            .into()
    }

    pub fn new() -> Self {
        Self {
            agent: Self::build_agent(),
            state: Mutex::new(TradeState::default()),
            rate_limit_path: None,
            state_dir: None,
        }
    }

    /// Construct a [`TradeClient`] pinned to an explicit cross-process `trade2_rate_limit.json`
    /// path (used by league-scoped workers and isolated unit tests).
    pub fn with_rate_limit_path(rate_limit_path: impl Into<PathBuf>) -> Self {
        Self {
            agent: Self::build_agent(),
            state: Mutex::new(TradeState::default()),
            rate_limit_path: Some(rate_limit_path.into()),
            state_dir: None,
        }
    }

    /// Construct a [`TradeClient`] bound to a state root directory so every call resolves the
    /// exact per-league `trade2_rate_limit.json` / `trade2_rate_limit.lock` shared with
    /// `poe2-merchant` (`rate_limit`, `live_comps`, `sheet`) and `pcb.exe`.
    pub fn with_state_dir(state_dir: impl Into<PathBuf>) -> Self {
        Self {
            agent: Self::build_agent(),
            state: Mutex::new(TradeState::default()),
            rate_limit_path: None,
            state_dir: Some(state_dir.into()),
        }
    }

    /// Attach or clear an optional `POESESSID` cookie token so Trade2 `/search` & `/fetch`
    /// requests benefit from authenticated rate-limit tiers (`100/300s` vs unauth `14/305s`).
    pub fn set_session_cookie(&self, sid: Option<String>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.session_cookie = normalize_session_cookie_token(sid);
    }

    /// Builder variant of [`Self::set_session_cookie`].
    pub fn with_session_cookie(self, sid: Option<String>) -> Self {
        self.set_session_cookie(sid);
        self
    }

    pub fn current_session_cookie(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .session_cookie
            .clone()
    }

    /// Resolve the shared cross-process `trade2_rate_limit.json` path for `league`.
    pub fn rate_limit_path_for_league(&self, league: &str) -> PathBuf {
        if let Some(ref p) = self.rate_limit_path {
            return p.clone();
        }
        if let Some(ref sd) = self.state_dir {
            let lg_dir = crate::state::league_state_dir(sd, league);
            return poe2_merchant::trade2_rate_limit_path(&lg_dir);
        }
        let lg_dir = poe2_merchant::resolve_league_dir(league);
        poe2_merchant::trade2_rate_limit_path(&lg_dir)
    }

    /// Lock-free read of remaining cross-process Trade2 cooldown seconds for `league`.
    pub fn remaining_cooldown_secs(&self, league: &str) -> u64 {
        let rl_path = self.rate_limit_path_for_league(league);
        poe2_merchant::remaining_cooldown_secs(&rl_path)
    }

    /// Execute a Trade2 search + fetch (top 10 listings), applying price-fixer filter
    /// (second cheapest when >= 4 listings, else cheapest).
    pub fn query_price(
        &self,
        league: &str,
        query_body: &serde_json::Value,
        book: &PriceBook,
    ) -> anyhow::Result<Option<TradeQuote>> {
        let canonical = serde_json::to_string(query_body)?;
        let cache_key = format!("{league}\n{canonical}");

        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(until) = st.circuit_until
                && until > Instant::now()
            {
                anyhow::bail!("trade circuit breaker active");
            }
            if let Some((at, q)) = st.cache.get(&cache_key)
                && at.elapsed() < Self::CACHE_TTL
            {
                return Ok(Some(q.clone()));
            }
        }

        let rl_path = self.rate_limit_path_for_league(league);
        self.ensure_static_currencies(&rl_path);

        let search_url = format!(
            "{}/api/trade2/search/poe2/{}",
            Self::BASE,
            url_encode(league)
        );
        let sjson = match self.post_search_with_backoff(&rl_path, &search_url, query_body, Self::MAX_WAIT) {
            Ok(v) => v,
            Err(e) => {
                let msg = e.to_string().to_ascii_lowercase();
                if !msg.contains("429") && !msg.contains("cooldown") && !msg.contains("rate limit") {
                    self.trip_failure();
                }
                return Err(e);
            }
        };
        let Some(qid) = sjson.get("id").and_then(|x| x.as_str()) else {
            return Ok(None);
        };
        let total = sjson.get("total").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let ids: Vec<&str> = sjson
            .get("result")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .take(10)
                    .filter_map(|v| v.as_str())
                    .collect()
            })
            .unwrap_or_default();
        if ids.is_empty() {
            return Ok(None);
        }

        let fetch_url = format!(
            "{}/api/trade2/fetch/{}?query={qid}&realm=poe2",
            Self::BASE,
            ids.join(",")
        );
        let fjson = match self.get_fetch_with_backoff(&rl_path, &fetch_url, Self::MAX_WAIT) {
            Ok(v) => v,
            Err(e) => {
                let msg = e.to_string().to_ascii_lowercase();
                if !msg.contains("429") && !msg.contains("cooldown") && !msg.contains("rate limit") {
                    self.trip_failure();
                }
                return Err(e);
            }
        };
        let static_map = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .static_currencies
            .clone();

        let mut prices = Vec::new();
        if let Some(res) = fjson.get("result").and_then(|r| r.as_array()) {
            for entry in res {
                let Some(price) = entry.get("listing").and_then(|l| l.get("price")) else {
                    continue;
                };
                let Some(amount) = price.get("amount").and_then(|a| a.as_f64()) else {
                    continue;
                };
                let Some(curr) = price.get("currency").and_then(|c| c.as_str()) else {
                    continue;
                };
                let div = match curr {
                    "divine" => Some(amount),
                    "exalted" if book.ex_per_div > 0.0 => Some(amount / book.ex_per_div),
                    "chaos" if book.chaos_per_div > 0.0 => Some(amount / book.chaos_per_div),
                    other => static_map
                        .get(other)
                        .and_then(|name| book.find(name))
                        .map(|p| p.divine * amount),
                };
                if let Some(d) = div
                    && d > 0.0
                {
                    prices.push(d);
                }
            }
        }
        prices.sort_by(|a, b| a.total_cmp(b));
        if prices.is_empty() {
            return Ok(None);
        }
        let picked = if prices.len() >= 4 {
            prices[1]
        } else {
            prices[0]
        };
        let quote = TradeQuote {
            divine: picked,
            total_listings: total,
            sampled_prices: prices,
        };
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.failures = 0;
        st.circuit_until = None;
        if !st.static_currencies.is_empty() {
            st.cache.insert(cache_key, (Instant::now(), quote.clone()));
        }
        Ok(Some(quote))
    }

    /// Fetch all items listed by `account` in `league` at exact buyout prices in `prices`
    /// for `currency` (e.g. `currency = "wisdom"`, `prices = &[997, 998, 999]`).
    ///
    /// Deduplicates by item ID across price queries, respects cross-process `trade2_rate_limit.json`
    /// + `trade2_rate_limit.lock`, and fetches full item JSONs in batches of 10.
    pub fn fetch_account_buyout_stash(
        &self,
        league: &str,
        account: &str,
        currency: &str,
        prices: &[u32],
    ) -> anyhow::Result<Vec<TradeStashEntry>> {
        let mut cache = HashMap::new();
        self.fetch_account_buyout_stash_cached(league, account, currency, prices, &mut cache)
    }

    /// Cache-aware Trade2 public buyout stash fetcher with automatic 50+/100+ item pagination.
    ///
    /// Groups contiguous buyout prices into inclusive `(lo, hi)` ranges (e.g. `[997, 998, 999]` ->
    /// `1` range search `min: 997, max: 999`) to minimize `POST /api/trade2/search` hits. When
    /// Trade2 truncates `result` below `total` (its 50-ID per-search cap), splits any multi-price
    /// range down to individual prices, runs a single reversed `sort: { indexed: "desc" }` pass
    /// whenever `total <= 2 * returned_len` (covering up to 100 items per tab in 2 searches!), and
    /// only fans out across rarity buckets (`normal`, `magic`, `rare`, `unique`) and disjoint
    /// `ilvl` bands (`(1, 79)` + `(80, 100)`, never re-querying `1..=100`) when a bucket exceeds
    /// 100 items. Reuses any listing ID already present in `cache` to skip `/api/trade2/fetch`.
    pub fn fetch_account_buyout_stash_cached(
        &self,
        league: &str,
        account: &str,
        currency: &str,
        prices: &[u32],
        cache: &mut HashMap<String, TradeStashEntry>,
    ) -> anyhow::Result<Vec<TradeStashEntry>> {
        self.fetch_account_buyout_stash_cached_with_checkpoint(
            league, account, currency, prices, cache, None,
        )
    }

    /// Auto-discover and fetch ALL public stash listings for `account` in `league` priced in
    /// `currency` (`min: 1`, e.g. every `~price N wisdom` tab such as `995`, `997`, `998`, `999`
    /// without hardcoding price integers).
    ///
    /// Starts with a single `min: 1` (`sort: { price: "asc" }`) search. When Trade2's 50-ID cap is
    /// exceeded (`total > returned_len`), probes `sort: { price: "desc" }` to bracket the active
    /// price range, then dynamically splits into exact discovered prices and unexplored interior
    /// gaps via [`plan_buyout_discovery_subranges`]. Any single price bucket exceeding 50 items
    /// falls back to the exact `indexed` asc/desc + rarity + `ilvl` splitters so tabs with 100+
    /// items (e.g. a 134-jewel `995 wisdom` tab) are captured completely.
    pub fn fetch_account_buyout_all_stash_cached_with_checkpoint(
        &self,
        league: &str,
        account: &str,
        currency: &str,
        cache: &mut HashMap<String, TradeStashEntry>,
        checkpoint_path: Option<&Path>,
    ) -> anyhow::Result<Vec<TradeStashEntry>> {
        let acct = account.trim();
        if acct.is_empty() {
            anyhow::bail!("Trade2 buyout stash scan requires a non-empty account name");
        }
        let curr = if currency.trim().is_empty() {
            "wisdom"
        } else {
            currency.trim()
        };

        let rl_path = self.rate_limit_path_for_league(league);
        let search_url = format!(
            "{}/api/trade2/search/poe2/{}",
            Self::BASE,
            url_encode(league)
        );
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut out: Vec<TradeStashEntry> = Vec::new();
        let mut root_seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        self.fetch_buyout_discover_range(
            &rl_path,
            &search_url,
            acct,
            curr,
            1,
            None,
            0,
            &mut seen_ids,
            &mut root_seen,
            cache,
            &mut out,
            checkpoint_path,
        )?;
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_buyout_discover_range(
        &self,
        rl_path: &Path,
        search_url: &str,
        account: &str,
        currency: &str,
        lo: u32,
        hi: Option<u32>,
        depth: u8,
        seen_ids: &mut std::collections::HashSet<String>,
        parent_seen: &mut std::collections::HashSet<String>,
        cache: &mut HashMap<String, TradeStashEntry>,
        out: &mut Vec<TradeStashEntry>,
        checkpoint_path: Option<&Path>,
    ) -> anyhow::Result<()> {
        if let Some(h) = hi
            && lo > h
        {
            return Ok(());
        }
        let mut range_seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let before_len = out.len();

        // Exact single-price bucket: use indexed asc/desc + rarity + ilvl splitters directly.
        if hi == Some(lo) {
            let single_query = build_buyout_range_search_query_sorted(
                account, currency, lo, lo, None, None, "indexed", "asc",
            );
            let (p_total, p_ret) = self.fetch_buyout_query_batch(
                rl_path,
                search_url,
                &single_query,
                seen_ids,
                &mut range_seen,
                cache,
                out,
                checkpoint_path,
            )?;
            if p_total > p_ret {
                if p_ret > 0 && p_total <= p_ret.saturating_mul(2) {
                    let rev_query = build_buyout_range_search_query_sorted(
                        account, currency, lo, lo, None, None, "indexed", "desc",
                    );
                    let _ = self.fetch_buyout_query_batch(
                        rl_path,
                        search_url,
                        &rev_query,
                        seen_ids,
                        &mut range_seen,
                        cache,
                        out,
                        checkpoint_path,
                    )?;
                }
                if p_total >= 10_000 || range_seen.len() < p_total {
                    self.fetch_buyout_rarity_split(
                        rl_path,
                        search_url,
                        account,
                        currency,
                        lo,
                        p_total,
                        seen_ids,
                        &mut range_seen,
                        cache,
                        out,
                        checkpoint_path,
                    )?;
                }
            }
            parent_seen.extend(range_seen);
            return Ok(());
        }

        let asc_query = build_buyout_all_search_query_sorted(
            account, currency, lo, hi, None, None, "price", "asc",
        );
        let (total, ret_asc) = self.fetch_buyout_query_batch(
            rl_path,
            search_url,
            &asc_query,
            seen_ids,
            &mut range_seen,
            cache,
            out,
            checkpoint_path,
        )?;
        if total == 0 || total <= ret_asc || depth >= 10 {
            parent_seen.extend(range_seen);
            return Ok(());
        }

        // Probe descending end of the same `(lo, hi)` range to discover the highest active price
        // and collect up to 50 additional IDs in one search.
        let desc_query = build_buyout_all_search_query_sorted(
            account, currency, lo, hi, None, None, "price", "desc",
        );
        let _ = self.fetch_buyout_query_batch(
            rl_path,
            search_url,
            &desc_query,
            seen_ids,
            &mut range_seen,
            cache,
            out,
            checkpoint_path,
        )?;

        if total < 10_000 && range_seen.len() >= total {
            parent_seen.extend(range_seen);
            return Ok(());
        }

        // Gather every observed integer buyout price from items matched in this range (from both
        // newly appended `out[before_len..]` and any previously cached entries in `range_seen`).
        let mut observed_prices: Vec<u32> = Vec::new();
        for id in &range_seen {
            if let Some(entry) = cache.get(id)
                && let Some(p) = extract_buyout_price_amount(entry)
                && p >= lo
                && hi.is_none_or(|h| p <= h)
            {
                observed_prices.push(p);
            }
        }
        for entry in &out[before_len..] {
            if let Some(p) = extract_buyout_price_amount(entry)
                && p >= lo
                && hi.is_none_or(|h| p <= h)
            {
                observed_prices.push(p);
            }
        }

        let subranges = plan_buyout_discovery_subranges(lo, hi, &observed_prices);
        for (sub_lo, sub_hi) in subranges {
            if total < 10_000 && range_seen.len() >= total {
                break;
            }
            if sub_lo == lo && sub_hi == hi {
                continue;
            }
            self.fetch_buyout_discover_range(
                rl_path,
                search_url,
                account,
                currency,
                sub_lo,
                sub_hi,
                depth.saturating_add(1),
                seen_ids,
                &mut range_seen,
                cache,
                out,
                checkpoint_path,
            )?;
        }
        parent_seen.extend(range_seen);
        Ok(())
    }

    /// Like [`Self::fetch_account_buyout_stash_cached`], but atomically checkpoints `cache` to
    /// `checkpoint_path` after every `/fetch` chunk so an interrupted multi-tab scan never loses
    /// already-fetched items.
    pub fn fetch_account_buyout_stash_cached_with_checkpoint(
        &self,
        league: &str,
        account: &str,
        currency: &str,
        prices: &[u32],
        cache: &mut HashMap<String, TradeStashEntry>,
        checkpoint_path: Option<&Path>,
    ) -> anyhow::Result<Vec<TradeStashEntry>> {
        let acct = account.trim();
        if acct.is_empty() {
            anyhow::bail!("Trade2 buyout stash scan requires a non-empty account name");
        }
        let curr = if currency.trim().is_empty() {
            "wisdom"
        } else {
            currency.trim()
        };
        if prices.is_empty() {
            anyhow::bail!("Trade2 buyout stash scan requires at least one buyout price");
        }

        let rl_path = self.rate_limit_path_for_league(league);
        let search_url = format!(
            "{}/api/trade2/search/poe2/{}",
            Self::BASE,
            url_encode(league)
        );
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut out: Vec<TradeStashEntry> = Vec::new();

        for (lo, hi) in group_contiguous_prices(prices) {
            let mut range_seen: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            let range_query = build_buyout_range_search_query_sorted(
                acct, curr, lo, hi, None, None, "indexed", "asc",
            );
            let (total, returned_len) = self.fetch_buyout_query_batch(
                &rl_path,
                &search_url,
                &range_query,
                &mut seen_ids,
                &mut range_seen,
                cache,
                &mut out,
                checkpoint_path,
            )?;

            if total > returned_len {
                if lo < hi {
                    for price in lo..=hi {
                        if total < 10_000 && range_seen.len() >= total {
                            break;
                        }
                        let mut price_seen: std::collections::HashSet<String> =
                            std::collections::HashSet::new();
                        let single_query = build_buyout_range_search_query_sorted(
                            acct, curr, price, price, None, None, "indexed", "asc",
                        );
                        let (p_total, p_ret) = self.fetch_buyout_query_batch(
                            &rl_path,
                            &search_url,
                            &single_query,
                            &mut seen_ids,
                            &mut price_seen,
                            cache,
                            &mut out,
                            checkpoint_path,
                        )?;
                        if p_total > p_ret {
                            if p_ret > 0 && p_total <= p_ret.saturating_mul(2) {
                                let rev_query = build_buyout_range_search_query_sorted(
                                    acct, curr, price, price, None, None, "indexed", "desc",
                                );
                                let _ = self.fetch_buyout_query_batch(
                                    &rl_path,
                                    &search_url,
                                    &rev_query,
                                    &mut seen_ids,
                                    &mut price_seen,
                                    cache,
                                    &mut out,
                                    checkpoint_path,
                                )?;
                            }
                            if p_total >= 10_000 || price_seen.len() < p_total {
                                self.fetch_buyout_rarity_split(
                                    &rl_path,
                                    &search_url,
                                    acct,
                                    curr,
                                    price,
                                    p_total,
                                    &mut seen_ids,
                                    &mut price_seen,
                                    cache,
                                    &mut out,
                                    checkpoint_path,
                                )?;
                            }
                        }
                        range_seen.extend(price_seen);
                    }
                } else {
                    if returned_len > 0 && total <= returned_len.saturating_mul(2) {
                        let rev_query = build_buyout_range_search_query_sorted(
                            acct, curr, lo, lo, None, None, "indexed", "desc",
                        );
                        let _ = self.fetch_buyout_query_batch(
                            &rl_path,
                            &search_url,
                            &rev_query,
                            &mut seen_ids,
                            &mut range_seen,
                            cache,
                            &mut out,
                            checkpoint_path,
                        )?;
                    }
                    if total >= 10_000 || range_seen.len() < total {
                        self.fetch_buyout_rarity_split(
                            &rl_path,
                            &search_url,
                            acct,
                            curr,
                            lo,
                            total,
                            &mut seen_ids,
                            &mut range_seen,
                            cache,
                            &mut out,
                            checkpoint_path,
                        )?;
                    }
                }
            }
        }

        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_buyout_rarity_split(
        &self,
        rl_path: &Path,
        search_url: &str,
        account: &str,
        currency: &str,
        price: u32,
        total: usize,
        seen_ids: &mut std::collections::HashSet<String>,
        price_seen: &mut std::collections::HashSet<String>,
        cache: &mut HashMap<String, TradeStashEntry>,
        out: &mut Vec<TradeStashEntry>,
        checkpoint_path: Option<&Path>,
    ) -> anyhow::Result<()> {
        const RARITIES: [&str; 4] = ["normal", "magic", "rare", "unique"];
        for rarity in RARITIES {
            if total < 10_000 && price_seen.len() >= total {
                break;
            }
            let mut rarity_seen: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            let rarity_query = build_buyout_range_search_query_sorted(
                account,
                currency,
                price,
                price,
                Some(rarity),
                None,
                "indexed",
                "asc",
            );
            let (r_total, r_ret) = self.fetch_buyout_query_batch(
                rl_path,
                search_url,
                &rarity_query,
                seen_ids,
                &mut rarity_seen,
                cache,
                out,
                checkpoint_path,
            )?;
            if r_total > r_ret {
                if r_ret > 0 && r_total <= r_ret.saturating_mul(2) {
                    let rev_query = build_buyout_range_search_query_sorted(
                        account,
                        currency,
                        price,
                        price,
                        Some(rarity),
                        None,
                        "indexed",
                        "desc",
                    );
                    let _ = self.fetch_buyout_query_batch(
                        rl_path,
                        search_url,
                        &rev_query,
                        seen_ids,
                        &mut rarity_seen,
                        cache,
                        out,
                        checkpoint_path,
                    )?;
                }
                if r_total >= 10_000 || rarity_seen.len() < r_total {
                    // Split directly into disjoint low/endgame bands without re-querying (1, 100).
                    for (lo, hi) in initial_ilvl_split_ranges() {
                        if r_total < 10_000 && rarity_seen.len() >= r_total {
                            break;
                        }
                        self.fetch_buyout_ilvl_split(
                            rl_path,
                            search_url,
                            account,
                            currency,
                            price,
                            rarity,
                            lo,
                            hi,
                            seen_ids,
                            &mut rarity_seen,
                            cache,
                            out,
                            checkpoint_path,
                        )?;
                    }
                }
            }
            price_seen.extend(rarity_seen);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_buyout_ilvl_split(
        &self,
        rl_path: &Path,
        search_url: &str,
        account: &str,
        currency: &str,
        price: u32,
        rarity: &str,
        lo: u8,
        hi: u8,
        seen_ids: &mut std::collections::HashSet<String>,
        price_seen: &mut std::collections::HashSet<String>,
        cache: &mut HashMap<String, TradeStashEntry>,
        out: &mut Vec<TradeStashEntry>,
        checkpoint_path: Option<&Path>,
    ) -> anyhow::Result<()> {
        let mut band_seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let query_body = build_buyout_range_search_query_sorted(
            account,
            currency,
            price,
            price,
            Some(rarity),
            Some((lo, hi)),
            "indexed",
            "asc",
        );
        let (total, returned_len) = self.fetch_buyout_query_batch(
            rl_path,
            search_url,
            &query_body,
            seen_ids,
            &mut band_seen,
            cache,
            out,
            checkpoint_path,
        )?;
        if total > returned_len {
            if returned_len > 0 && (total <= returned_len.saturating_mul(2) || lo >= hi) {
                let rev_query = build_buyout_range_search_query_sorted(
                    account,
                    currency,
                    price,
                    price,
                    Some(rarity),
                    Some((lo, hi)),
                    "indexed",
                    "desc",
                );
                let _ = self.fetch_buyout_query_batch(
                    rl_path,
                    search_url,
                    &rev_query,
                    seen_ids,
                    &mut band_seen,
                    cache,
                    out,
                    checkpoint_path,
                )?;
            }
            if (total >= 10_000 || band_seen.len() < total)
                && let Some(((l1, h1), (l2, h2))) = split_ilvl_range(lo, hi)
            {
                self.fetch_buyout_ilvl_split(
                    rl_path,
                    search_url,
                    account,
                    currency,
                    price,
                    rarity,
                    l1,
                    h1,
                    seen_ids,
                    &mut band_seen,
                    cache,
                    out,
                    checkpoint_path,
                )?;
                if total >= 10_000 || band_seen.len() < total {
                    self.fetch_buyout_ilvl_split(
                        rl_path,
                        search_url,
                        account,
                        currency,
                        price,
                        rarity,
                        l2,
                        h2,
                        seen_ids,
                        &mut band_seen,
                        cache,
                        out,
                        checkpoint_path,
                    )?;
                }
            }
        }
        price_seen.extend(band_seen);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_buyout_query_batch(
        &self,
        rl_path: &Path,
        search_url: &str,
        query_body: &serde_json::Value,
        seen_ids: &mut std::collections::HashSet<String>,
        price_seen: &mut std::collections::HashSet<String>,
        cache: &mut HashMap<String, TradeStashEntry>,
        out: &mut Vec<TradeStashEntry>,
        checkpoint_path: Option<&Path>,
    ) -> anyhow::Result<(usize, usize)> {
        const BATCH_WINDOW_MAX_WAIT: Duration = Duration::from_secs(320);
        const BATCH_429_MAX_WAIT: Duration = Duration::from_secs(65);

        let sjson = self.post_search_with_backoff_opts(
            rl_path,
            search_url,
            query_body,
            BATCH_WINDOW_MAX_WAIT,
            BATCH_429_MAX_WAIT,
        )?;
        let Some(qid) = sjson.get("id").and_then(|v| v.as_str()) else {
            return Ok((0, 0));
        };
        let total = sjson.get("total").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let ids: Vec<&str> = sjson
            .get("result")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let returned_len = ids.len();

        let mut missing_ids: Vec<String> = Vec::new();
        for id in ids {
            price_seen.insert(id.to_string());
            if !seen_ids.insert(id.to_string()) {
                continue;
            }
            if let Some(hit) = cache.get(id) {
                out.push(hit.clone());
            } else {
                missing_ids.push(id.to_string());
            }
        }

        for chunk in missing_ids.chunks(10) {
            let fetch_url = format!(
                "{}/api/trade2/fetch/{}?query={qid}&realm=poe2",
                Self::BASE,
                chunk.join(",")
            );
            let fjson = self.get_fetch_with_backoff_opts(
                rl_path,
                &fetch_url,
                BATCH_WINDOW_MAX_WAIT,
                BATCH_429_MAX_WAIT,
            )?;
            let mut inserted_any = false;
            if let Some(res) = fjson.get("result").and_then(|r| r.as_array()) {
                for entry in res {
                    if let Some(parsed) = parse_trade2_stash_entry(entry) {
                        cache.insert(parsed.id.clone(), parsed.clone());
                        out.push(parsed);
                        inserted_any = true;
                    }
                }
            }
            if inserted_any
                && let Some(cp) = checkpoint_path
                && let Ok(bytes) = serde_json::to_vec(cache)
            {
                let _ = atomic_write_bytes(cp, &bytes);
            }
        }

        Ok((total, returned_len))
    }

    /// Fetch all instant-buyout (`status: securable`) Merchant Tab listings for `account` in
    /// `league`, optionally excluding a currency (e.g. `Some("wisdom")`).
    pub fn fetch_account_merchant_stash(
        &self,
        league: &str,
        account: &str,
        exclude_currency: Option<&str>,
    ) -> anyhow::Result<Vec<TradeMerchantEntry>> {
        let mut cache = HashMap::new();
        self.fetch_account_merchant_stash_cached(league, account, exclude_currency, &mut cache)
    }

    /// Cache-aware Trade2 Merchant Tab (`status: securable`) fetcher.
    ///
    /// Queries `/api/trade2/search/poe2/{league}` with `status: { option: "securable" }` and
    /// `account.input = account`. When the account has more than 100 securable listings,
    /// automatically fans out across `divine >= 1`, `chaos >= 1`, and `exalted >= 1` price bands
    /// (with `desc` + `asc` fallback if any band exceeds 100) so high-value tabs are captured
    /// completely. Reuses any listing ID already present in `cache` to skip `/api/trade2/fetch`.
    pub fn fetch_account_merchant_stash_cached(
        &self,
        league: &str,
        account: &str,
        exclude_currency: Option<&str>,
        cache: &mut HashMap<String, TradeMerchantEntry>,
    ) -> anyhow::Result<Vec<TradeMerchantEntry>> {
        let acct = account.trim();
        if acct.is_empty() {
            anyhow::bail!("Trade2 merchant stash scan requires a non-empty account name");
        }

        let rl_path = self.rate_limit_path_for_league(league);
        let search_url = format!(
            "{}/api/trade2/search/poe2/{}",
            Self::BASE,
            url_encode(league)
        );
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut out: Vec<TradeMerchantEntry> = Vec::new();

        // 1) Broad securable search sorted highest-value first so <=100 item shops take 1 search.
        let broad_query = build_merchant_search_query(acct, None, "desc");
        let (broad_total, broad_returned) = self.fetch_merchant_query_batch(
            &rl_path,
            &search_url,
            &broad_query,
            &mut seen_ids,
            cache,
            &mut out,
        )?;

        // 2) If >100 securable listings exist, fan out cleanly across currency bands so high-value
        //    Divine/Chaos/Exalted tabs are never truncated by Trade2's 100-ID per-search cap.
        if broad_total > broad_returned {
            for &(curr, min_val) in &[("divine", 1u32), ("chaos", 1u32), ("exalted", 1u32)] {
                if exclude_currency.is_some_and(|ex| ex.eq_ignore_ascii_case(curr)) {
                    continue;
                }
                let q_desc = build_merchant_search_query(acct, Some((curr, min_val)), "desc");
                let (band_total, band_ret) = self.fetch_merchant_query_batch(
                    &rl_path,
                    &search_url,
                    &q_desc,
                    &mut seen_ids,
                    cache,
                    &mut out,
                )?;
                if band_total > band_ret {
                    let q_asc = build_merchant_search_query(acct, Some((curr, min_val)), "asc");
                    let _ = self.fetch_merchant_query_batch(
                        &rl_path,
                        &search_url,
                        &q_asc,
                        &mut seen_ids,
                        cache,
                        &mut out,
                    )?;
                }
            }
        }

        Ok(filter_merchant_entries(out, exclude_currency))
    }

    fn fetch_merchant_query_batch(
        &self,
        rl_path: &Path,
        search_url: &str,
        query_body: &serde_json::Value,
        seen_ids: &mut std::collections::HashSet<String>,
        cache: &mut HashMap<String, TradeMerchantEntry>,
        out: &mut Vec<TradeMerchantEntry>,
    ) -> anyhow::Result<(usize, usize)> {
        const BATCH_WINDOW_MAX_WAIT: Duration = Duration::from_secs(320);
        const BATCH_429_MAX_WAIT: Duration = Duration::from_secs(65);

        let sjson = self.post_search_with_backoff_opts(
            rl_path,
            search_url,
            query_body,
            BATCH_WINDOW_MAX_WAIT,
            BATCH_429_MAX_WAIT,
        )?;
        let Some(qid) = sjson.get("id").and_then(|v| v.as_str()) else {
            return Ok((0, 0));
        };
        let total = sjson.get("total").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let ids: Vec<&str> = sjson
            .get("result")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let returned_len = ids.len();

        let (hits, missing_ids) = partition_cached_listing_ids(&ids, seen_ids, cache);
        out.extend(hits);

        for chunk in missing_ids.chunks(10) {
            let fetch_url = format!(
                "{}/api/trade2/fetch/{}?query={qid}&realm=poe2",
                Self::BASE,
                chunk.join(",")
            );
            let fjson = self.get_fetch_with_backoff_opts(
                rl_path,
                &fetch_url,
                BATCH_WINDOW_MAX_WAIT,
                BATCH_429_MAX_WAIT,
            )?;
            if let Some(res) = fjson.get("result").and_then(|r| r.as_array()) {
                for entry in res {
                    if let Some(parsed) = parse_trade2_merchant_entry(entry) {
                        cache.insert(parsed.id.clone(), parsed.clone());
                        out.push(parsed);
                    }
                }
            }
        }

        Ok((total, returned_len))
    }

    fn post_search_with_backoff(
        &self,
        rl_path: &Path,
        url: &str,
        body: &serde_json::Value,
        max_wait: Duration,
    ) -> anyhow::Result<serde_json::Value> {
        self.post_search_with_backoff_opts(rl_path, url, body, max_wait, max_wait)
    }

    fn post_search_with_backoff_opts(
        &self,
        rl_path: &Path,
        url: &str,
        body: &serde_json::Value,
        max_wait: Duration,
        max_429_wait: Duration,
    ) -> anyhow::Result<serde_json::Value> {
        let max_wait_ms = max_wait.as_millis().min(u64::MAX as u128) as u64;
        let max_429_wait_ms = max_429_wait.as_millis().min(u64::MAX as u128) as u64;
        let sid_opt = self.current_session_cookie();
        for attempt in 0..2 {
            // 0. Check local search bucket BEFORE reserving a cross-process slot so an
            //    already-exceeded local wait never persists a phantom hit in `trade2_rate_limit.json`.
            let pre_local_wait = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .search_limit
                .wait_needed();
            if pre_local_wait > max_wait {
                anyhow::bail!("trade search rate limit wait {:?} exceeds max", pre_local_wait);
            }

            // 1. Unified cross-process search sliding-window guard (`>= 4.5s`, <=3/12s, <=9/65s,
            //    <=30/310s, plus persistent 429 cooldown) under `trade2_rate_limit.lock`.
            let _ = poe2_merchant::wait_for_search_rate_limit_with_options(
                rl_path,
                max_wait_ms,
                max_429_wait_ms,
            )?;

            let local_wait = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .search_limit
                .wait_needed();
            if local_wait > max_wait {
                anyhow::bail!("trade search rate limit wait {:?} exceeds max", local_wait);
            }
            if !local_wait.is_zero() {
                std::thread::sleep(local_wait);
            }
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .search_limit
                .record_hit();

            let mut req = self.agent.post(url).header("Accept", "application/json");
            if let Some(ref sid) = sid_opt {
                req = req.header("Cookie", format!("POESESSID={sid}"));
            }
            let mut resp = req.send_json(body)?;
            let status = resp.status().as_u16();

            // 2. IMMEDIATELY persist ALL GGG `/search` rate-limit headers (including 429
            //    Retry-After + 5s) to shared `trade2_rate_limit.json` under `trade2_rate_limit.lock`
            //    without contaminating `/fetch` pacing on 200 responses.
            let (ra_opt, _pace_ms) = poe2_merchant::rate_limit::record_search_response_headers(
                rl_path,
                resp.headers(),
                status == 429,
            );
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                update_bucket_from_headers(&mut st.search_limit, &resp);
            }

            if status == 429 {
                let retry_s = ra_opt.unwrap_or(60);
                let padded_s = retry_s.saturating_add(poe2_merchant::RETRY_AFTER_SAFETY_MARGIN_SECS);
                self.state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .search_limit
                    .block_for(Duration::from_secs(padded_s));
                // 3. NEVER blindly retry a 429 if Retry-After > 60s!
                if attempt == 0
                    && retry_s <= poe2_merchant::MAX_RETRYABLE_429_SECS
                    && Duration::from_secs(padded_s) <= max_429_wait.min(max_wait)
                {
                    continue;
                }
                anyhow::bail!("trade search rate limited (429), retry after {retry_s}s");
            }
            if !(200..300).contains(&status) {
                anyhow::bail!("trade search HTTP {status}");
            }
            return Ok(resp.body_mut().read_json()?);
        }
        anyhow::bail!("trade search failed after retry")
    }

    fn get_fetch_with_backoff(
        &self,
        rl_path: &Path,
        url: &str,
        max_wait: Duration,
    ) -> anyhow::Result<serde_json::Value> {
        self.get_fetch_with_backoff_opts(rl_path, url, max_wait, max_wait)
    }

    fn get_fetch_with_backoff_opts(
        &self,
        rl_path: &Path,
        url: &str,
        max_wait: Duration,
        max_429_wait: Duration,
    ) -> anyhow::Result<serde_json::Value> {
        let max_wait_ms = max_wait.as_millis().min(u64::MAX as u128) as u64;
        let max_429_wait_ms = max_429_wait.as_millis().min(u64::MAX as u128) as u64;
        let sid_opt = self.current_session_cookie();
        let authenticated = sid_opt.is_some();
        for attempt in 0..2 {
            // 0. Check local fetch bucket BEFORE reserving a cross-process slot so an
            //    already-exceeded local wait never persists a phantom hit in `trade2_rate_limit.json`.
            let pre_local_wait = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .fetch_limit
                .wait_needed();
            if pre_local_wait > max_wait {
                anyhow::bail!("trade fetch rate limit wait {:?} exceeds max", pre_local_wait);
            }

            // 1. Unified cross-process fetch sliding-window guard (`>= 2.5s`, <=45/305s auth or
            //    <=14/305s unauth, plus persistent 429 cooldown) under `trade2_rate_limit.lock`.
            let _ = poe2_merchant::wait_for_fetch_rate_limit_with_options(
                rl_path,
                poe2_merchant::FETCH_MIN_PACE_MS,
                max_wait_ms,
                authenticated,
                max_429_wait_ms,
            )?;

            let local_wait = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .fetch_limit
                .wait_needed();
            if local_wait > max_wait {
                anyhow::bail!("trade fetch rate limit wait {:?} exceeds max", local_wait);
            }
            if !local_wait.is_zero() {
                std::thread::sleep(local_wait);
            }
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .fetch_limit
                .record_hit();

            let mut req = self.agent.get(url).header("Accept", "application/json");
            if let Some(ref sid) = sid_opt {
                req = req.header("Cookie", format!("POESESSID={sid}"));
            }
            let mut resp = req.call()?;
            let status = resp.status().as_u16();

            // 2. IMMEDIATELY persist ALL GGG `/fetch` rate-limit headers (including 429
            //    Retry-After + 5s) to shared `trade2_rate_limit.json` under `trade2_rate_limit.lock`
            //    without contaminating `/search` pacing on 200 responses.
            let (ra_opt, _pace_ms) = poe2_merchant::rate_limit::record_fetch_response_headers(
                rl_path,
                resp.headers(),
                status == 429,
            );
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                update_bucket_from_headers(&mut st.fetch_limit, &resp);
            }

            if status == 429 {
                let retry_s = ra_opt.unwrap_or(60);
                let padded_s = retry_s.saturating_add(poe2_merchant::RETRY_AFTER_SAFETY_MARGIN_SECS);
                self.state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .fetch_limit
                    .block_for(Duration::from_secs(padded_s));
                // 3. NEVER blindly retry a 429 if Retry-After > 60s!
                if attempt == 0
                    && retry_s <= poe2_merchant::MAX_RETRYABLE_429_SECS
                    && Duration::from_secs(padded_s) <= max_429_wait.min(max_wait)
                {
                    continue;
                }
                anyhow::bail!("trade fetch rate limited (429), retry after {retry_s}s");
            }
            if !(200..300).contains(&status) {
                anyhow::bail!("trade fetch HTTP {status}");
            }
            return Ok(resp.body_mut().read_json()?);
        }
        anyhow::bail!("trade fetch failed after retry")
    }

    fn should_attempt_static_currencies(&self, rl_path: &Path) -> bool {
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.static_currencies.is_empty() {
                return false;
            }
            if let Some(until) = st.static_currencies_retry_after
                && until > Instant::now()
            {
                return false;
            }
        }
        let rem_cd = poe2_merchant::remaining_cooldown_secs(rl_path);
        if rem_cd > 0 {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let target = Instant::now() + Duration::from_secs(rem_cd.max(1));
            st.static_currencies_retry_after = Some(match st.static_currencies_retry_after {
                Some(prev) => prev.max(target),
                None => target,
            });
            return false;
        }
        true
    }

    fn note_static_currencies_failure(&self, cooldown: Duration) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let target = Instant::now() + cooldown;
        st.static_currencies_retry_after = Some(match st.static_currencies_retry_after {
            Some(prev) => prev.max(target),
            None => target,
        });
    }

    fn ensure_static_currencies(&self, rl_path: &Path) {
        if !self.should_attempt_static_currencies(rl_path) {
            return;
        }
        let max_wait_ms = Self::MAX_WAIT.as_millis().min(u64::MAX as u128) as u64;
        if poe2_merchant::wait_for_fetch_rate_limit_with_max(
            rl_path,
            poe2_merchant::FETCH_MIN_PACE_MS,
            max_wait_ms,
        )
        .is_err()
        {
            self.note_static_currencies_failure(Self::STATIC_RETRY_COOLDOWN);
            return;
        }

        let url = format!("{}/api/trade2/data/static", Self::BASE);
        match self.agent.get(&url).header("Accept", "application/json").call() {
            Ok(mut resp) => {
                let status = resp.status().as_u16();
                let (ra_opt, _) = poe2_merchant::rate_limit::record_fetch_response_headers(
                    rl_path,
                    resp.headers(),
                    status == 429,
                );
                if status == 429 {
                    let retry_s = ra_opt
                        .unwrap_or(60)
                        .saturating_add(poe2_merchant::RETRY_AFTER_SAFETY_MARGIN_SECS);
                    self.note_static_currencies_failure(
                        Duration::from_secs(retry_s).max(Self::STATIC_RETRY_COOLDOWN),
                    );
                    return;
                }
                if status == 200
                    && let Ok(v) = resp.body_mut().read_json::<serde_json::Value>()
                    && let Some(groups) = v.get("result").and_then(|r| r.as_array())
                {
                    let mut map = HashMap::new();
                    for g in groups {
                        if let Some(entries) = g.get("entries").and_then(|e| e.as_array()) {
                            for e in entries {
                                if let (Some(id), Some(text)) = (
                                    e.get("id").and_then(|x| x.as_str()),
                                    e.get("text").and_then(|x| x.as_str()),
                                ) {
                                    map.insert(id.to_string(), text.to_string());
                                }
                            }
                        }
                    }
                    if !map.is_empty() {
                        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                        st.static_currencies = map;
                        st.static_currencies_retry_after = None;
                        return;
                    }
                }
                self.note_static_currencies_failure(Self::STATIC_RETRY_COOLDOWN);
            }
            Err(_) => {
                self.note_static_currencies_failure(Self::STATIC_RETRY_COOLDOWN);
            }
        }
    }

    fn trip_failure(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.failures = st.failures.saturating_add(1);
        let backoff = (60u64 << (st.failures - 1).min(4)).min(600);
        st.circuit_until = Some(Instant::now() + Duration::from_secs(backoff));
    }
}

impl Default for TradeClient {
    fn default() -> Self {
        Self::new()
    }
}

// ----------------------------------------------------------------------------- Tolerance & Helpers

pub fn lower_with_tolerance(value: i32, pct: i32) -> i32 {
    if pct <= 0 || value <= 0 {
        value
    } else {
        ((value as f64) * (100 - pct) as f64 / 100.0).ceil() as i32
    }
}

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn atomic_write_bytes(path: &Path, data: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let pid = std::process::id();
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("tmp");
    let tmp = path.with_file_name(format!("{fname}.part.{pid}.{seq}"));
    std::fs::write(&tmp, data)?;

    let mut last_err = None;
    for attempt in 0..3 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    match last_err {
        Some(e) => Err(e.into()),
        None => anyhow::bail!("atomic rename failed for {}", path.display()),
    }
}

pub fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let data = serde_json::to_string_pretty(value)?;
    atomic_write_bytes(path, data.as_bytes())
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Strip GGG Trade2 inline bracket markup (`[Term]` -> `Term`, `[Key|Display]` -> `Display`)
/// and `<<set:...>>` localization tags.
pub fn clean_poe2_trade_markup(raw: &str) -> String {
    // Strip leading <<...>> tags if present
    let mut s = raw.trim();
    while let Some(rest) = s.strip_prefix("<<") {
        if let Some(end) = rest.find(">>") {
            s = rest[end + 2..].trim_start();
        } else {
            break;
        }
    }

    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '['
            && let Some(close_rel) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let inner: String = chars[i + 1..i + 1 + close_rel].iter().collect();
            if let Some((_, display)) = inner.rsplit_once('|') {
                out.push_str(display);
            } else {
                out.push_str(&inner);
            }
            i += close_rel + 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn infer_item_class_from_trade2(
    item: &serde_json::Value,
    base_type: &str,
    type_line: &str,
) -> Option<String> {
    if let Some(ext) = item.get("extended") {
        let cat = ext.get("category").and_then(|v| v.as_str()).unwrap_or("");
        let sub = ext
            .get("subcategories")
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let mapped = match (cat, sub) {
            ("armour", "boots") => Some("Boots"),
            ("armour", "gloves") => Some("Gloves"),
            ("armour", "helmet") => Some("Helmets"),
            ("armour", "chest") => Some("Body Armours"),
            ("armour", "shield") => Some("Shields"),
            ("armour", "buckler") => Some("Bucklers"),
            ("armour", "focus") => Some("Foci"),
            ("armour", "quiver") => Some("Quivers"),
            ("accessories", "ring") => Some("Rings"),
            ("accessories", "amulet") => Some("Amulets"),
            ("accessories", "belt") => Some("Belts"),
            ("jewels", _) => Some("Jewels"),
            ("weapons", "wand") => Some("Wands"),
            ("weapons", "sceptre") => Some("Sceptres"),
            ("weapons", "staff") => Some("Staves"),
            ("weapons", "warstaff") | ("weapons", "quarterstaff") => Some("Quarterstaves"),
            ("weapons", "bow") => Some("Bows"),
            ("weapons", "crossbow") => Some("Crossbows"),
            ("weapons", "spear") => Some("Spears"),
            ("weapons", "onemace") => Some("One Hand Maces"),
            ("weapons", "twomace") => Some("Two Hand Maces"),
            ("weapons", "onesword") => Some("One Hand Swords"),
            ("weapons", "twosword") => Some("Two Hand Swords"),
            ("weapons", "oneaxe") => Some("One Hand Axes"),
            ("weapons", "twoaxe") => Some("Two Hand Axes"),
            ("weapons", "dagger") => Some("Daggers"),
            ("weapons", "claw") => Some("Claws"),
            ("weapons", "flail") => Some("Flails"),
            ("weapons", "talisman") => Some("Talismans"),
            _ => None,
        };
        if let Some(cls) = mapped {
            return Some(cls.to_string());
        }
    }

    // Check empty-values properties (e.g., "Helmet", "Ring", "Quarterstaff", "Bow", "Wand")
    if let Some(props) = item.get("properties").and_then(|v| v.as_array()) {
        for prop in props {
            if !prop
                .get("values")
                .and_then(|v| v.as_array())
                .is_some_and(|a| a.is_empty())
            {
                continue;
            }
            let Some(raw_name) = prop.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let cleaned = clean_poe2_trade_markup(raw_name);
            let mapped = match cleaned.to_ascii_lowercase().as_str() {
                "boots" => Some("Boots"),
                "gloves" => Some("Gloves"),
                "helmet" | "helmets" => Some("Helmets"),
                "body armour" | "body armours" => Some("Body Armours"),
                "shield" | "shields" => Some("Shields"),
                "buckler" | "bucklers" => Some("Bucklers"),
                "focus" | "foci" => Some("Foci"),
                "quiver" | "quivers" => Some("Quivers"),
                "ring" | "rings" => Some("Rings"),
                "amulet" | "amulets" => Some("Amulets"),
                "belt" | "belts" => Some("Belts"),
                "jewel" | "jewels" => Some("Jewels"),
                "wand" | "wands" => Some("Wands"),
                "sceptre" | "sceptres" => Some("Sceptres"),
                "staff" | "staves" => Some("Staves"),
                "quarterstaff" | "quarterstaves" => Some("Quarterstaves"),
                "bow" | "bows" => Some("Bows"),
                "crossbow" | "crossbows" => Some("Crossbows"),
                "spear" | "spears" => Some("Spears"),
                "one hand mace" | "one-hand mace" | "one hand maces" => Some("One Hand Maces"),
                "two hand mace" | "two-hand mace" | "two hand maces" => Some("Two Hand Maces"),
                "one hand sword" | "one-hand sword" | "one hand swords" => Some("One Hand Swords"),
                "two hand sword" | "two-hand sword" | "two hand swords" => Some("Two Hand Swords"),
                "one hand axe" | "one-hand axe" | "one hand axes" => Some("One Hand Axes"),
                "two hand axe" | "two-hand axe" | "two hand axes" => Some("Two Hand Axes"),
                "dagger" | "daggers" => Some("Daggers"),
                "claw" | "claws" => Some("Claws"),
                "flail" | "flails" => Some("Flails"),
                "talisman" | "talismans" => Some("Talismans"),
                _ => None,
            };
            if let Some(cls) = mapped {
                return Some(cls.to_string());
            }
        }
    }

    // Fallback to embedded PoE2 1.0 base items database (direct baseType, then canonical magic/prefixed typeLine)
    for candidate in [base_type, type_line] {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(spec) = poe2_craft_solver::lookup_base(trimmed)
            && !spec.item_class.trim().is_empty()
            && !spec.item_class.eq_ignore_ascii_case("Unknown")
        {
            return Some(spec.item_class.clone());
        }
        if let Some(canon) = poe2_craft_solver::extract_canonical_base(trimmed)
            && let Some(spec) = poe2_craft_solver::lookup_base(canon)
            && !spec.item_class.trim().is_empty()
            && !spec.item_class.eq_ignore_ascii_case("Unknown")
        {
            return Some(spec.item_class.clone());
        }
    }

    None
}

fn trade2_rarity_str(item: &serde_json::Value) -> String {
    if let Some(r) = item.get("rarity").and_then(|v| v.as_str())
        && !r.trim().is_empty()
    {
        return r.trim().to_string();
    }
    match item.get("frameType").and_then(|v| v.as_u64()) {
        Some(0) => "Normal".to_string(),
        Some(1) => "Magic".to_string(),
        Some(2) => "Rare".to_string(),
        Some(3) => "Unique".to_string(),
        _ => "Rare".to_string(),
    }
}

fn format_trade2_property(prop: &serde_json::Value) -> Option<String> {
    let raw_name = prop.get("name").and_then(|v| v.as_str())?;
    let name = clean_poe2_trade_markup(raw_name);
    let values = prop.get("values").and_then(|v| v.as_array())?;
    if values.is_empty() {
        return None;
    }

    let mut formatted_vals = Vec::with_capacity(values.len());
    for entry in values {
        let Some(arr) = entry.as_array() else {
            continue;
        };
        let Some(val_str) = arr.first().and_then(|v| v.as_str()) else {
            continue;
        };
        let aug = arr.get(1).and_then(|v| v.as_u64()).unwrap_or(0) != 0;
        if aug && !val_str.contains("(augmented)") {
            formatted_vals.push(format!("{val_str} (augmented)"));
        } else {
            formatted_vals.push(val_str.to_string());
        }
    }
    if formatted_vals.is_empty() {
        return None;
    }

    if name.contains("{0}") {
        let mut rendered = name;
        for (idx, v) in formatted_vals.iter().enumerate() {
            rendered = rendered.replace(&format!("{{{idx}}}"), v);
        }
        Some(rendered)
    } else {
        let clean_label = name.trim_end_matches(':');
        Some(format!("{clean_label}: {}", formatted_vals.join(", ")))
    }
}

fn extract_trade2_mod_str(m: &serde_json::Value) -> Option<&str> {
    if let Some(s) = m.as_str() {
        return Some(s);
    }
    if let Some(obj) = m.as_object() {
        return obj
            .get("description")
            .or_else(|| obj.get("text"))
            .and_then(|v| v.as_str());
    }
    None
}

fn append_mod_lines(
    sections: &mut Vec<Vec<String>>,
    item: &serde_json::Value,
    key: &str,
    suffix: Option<&str>,
) {
    let Some(arr) = item.get(key).and_then(|v| v.as_array()) else {
        return;
    };
    let mut lines = Vec::new();
    for m in arr {
        let Some(raw) = extract_trade2_mod_str(m) else {
            continue;
        };
        for sub in raw.lines() {
            let cleaned = clean_poe2_trade_markup(sub);
            if cleaned.is_empty() {
                continue;
            }
            if let Some(tag) = suffix {
                if cleaned.ends_with(tag) {
                    lines.push(cleaned);
                } else {
                    lines.push(format!("{cleaned} {tag}"));
                }
            } else {
                lines.push(cleaned);
            }
        }
    }
    if !lines.is_empty() {
        sections.push(lines);
    }
}

struct ParsedTrade2ModEntry {
    key: &'static str,
    is_frac: bool,
    is_desec: bool,
    is_craft: bool,
    mod_name: String,
    tier_str: String,
    has_mod_meta: bool,
    lines: Vec<String>,
}

fn append_explicit_mod_sections(
    sections: &mut Vec<Vec<String>>,
    item: &serde_json::Value,
) -> bool {
    const KEYS: [&str; 4] = [
        "fracturedMods",
        "desecratedMods",
        "craftedMods",
        "explicitMods",
    ];
    let mut entries: Vec<ParsedTrade2ModEntry> = Vec::new();
    let mut secondary_mods: Vec<(bool, bool, bool, String, String)> = Vec::new();
    let mut has_any_frac = false;

    for key in KEYS {
        let Some(arr) = item.get(key).and_then(|v| v.as_array()) else {
            continue;
        };
        for m in arr {
            let Some(raw) = extract_trade2_mod_str(m) else {
                continue;
            };
            let cleaned_lines: Vec<String> = raw
                .lines()
                .map(clean_poe2_trade_markup)
                .filter(|s| !s.is_empty())
                .collect();
            if cleaned_lines.is_empty() {
                continue;
            }
            let obj = m.as_object();
            let flags = obj.and_then(|o| o.get("flags")).and_then(|v| v.as_object());
            let dom = obj
                .and_then(|o| o.get("domain"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let outer_is_frac = key == "fracturedMods"
                || dom.eq_ignore_ascii_case("fractured")
                || flags
                    .and_then(|f| f.get("fractured"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let outer_is_desec = key == "desecratedMods"
                || dom.eq_ignore_ascii_case("desecrated")
                || flags
                    .and_then(|f| f.get("desecrated"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let outer_is_craft = key == "craftedMods"
                || dom.eq_ignore_ascii_case("crafted")
                || flags
                    .and_then(|f| f.get("crafted"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let mods_arr = obj.and_then(|o| o.get("mods")).and_then(|v| v.as_array());
            let m0 = mods_arr.and_then(|a| a.first()).and_then(|v| v.as_object());
            let m0_flags = m0.and_then(|o| o.get("flags")).and_then(|v| v.as_object());
            let m0_dom = m0
                .and_then(|o| o.get("domain"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let is_frac = outer_is_frac
                || m0_dom.eq_ignore_ascii_case("fractured")
                || m0_flags
                    .and_then(|f| f.get("fractured"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let is_desec = outer_is_desec
                || m0_dom.eq_ignore_ascii_case("desecrated")
                || m0_flags
                    .and_then(|f| f.get("desecrated"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            let is_craft = outer_is_craft
                || m0_dom.eq_ignore_ascii_case("crafted")
                || m0_flags
                    .and_then(|f| f.get("crafted"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            if is_frac {
                has_any_frac = true;
            }
            let mod_name = m0
                .and_then(|o| o.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let tier_str = m0
                .and_then(|o| o.get("tier"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let has_mod_meta = m0.is_some() && (!tier_str.is_empty() || !mod_name.is_empty());

            // Preserve ALL secondary merged mods (`mods[1..]`) when GGG merges two affixes onto one
            // stat line (e.g. `125% ES` = `%ES + Hybrid %ES`, `+171 Mana` = `Flat Mana + Hybrid Mana`).
            if let Some(arr_m) = mods_arr
                && arr_m.len() > 1
            {
                for mk in arr_m.iter().skip(1) {
                    let Some(mo) = mk.as_object() else {
                        continue;
                    };
                    let s_name = mo
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let s_tier = mo
                        .get("tier")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if s_name.is_empty() && s_tier.is_empty() {
                        continue;
                    }
                    let mk_flags = mo.get("flags").and_then(|v| v.as_object());
                    let mk_dom = mo
                        .get("domain")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let s_frac = mk_flags
                        .and_then(|f| f.get("fractured"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(outer_is_frac || mk_dom.eq_ignore_ascii_case("fractured"));
                    let s_desec = mk_flags
                        .and_then(|f| f.get("desecrated"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(outer_is_desec || mk_dom.eq_ignore_ascii_case("desecrated"));
                    let s_craft = mk_flags
                        .and_then(|f| f.get("crafted"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(outer_is_craft || mk_dom.eq_ignore_ascii_case("crafted"));
                    if s_frac {
                        has_any_frac = true;
                    }
                    secondary_mods.push((s_frac, s_desec, s_craft, s_name, s_tier));
                }
            }

            entries.push(ParsedTrade2ModEntry {
                key,
                is_frac,
                is_desec,
                is_craft,
                mod_name,
                tier_str,
                has_mod_meta,
                lines: cleaned_lines,
            });
        }
    }

    if entries.is_empty() {
        return has_any_frac;
    }

    let any_has_mod_meta = entries.iter().any(|e| e.has_mod_meta) || !secondary_mods.is_empty();
    if any_has_mod_meta {
        // Group hybrid multi-line mods sharing (flags, name, tier) under one `{ ... }` header.
        type GroupKey = (bool, bool, bool, String, String);
        let mut grouped: Vec<(bool, bool, bool, String, String, Vec<String>)> = Vec::new();
        let mut seen_group: HashMap<GroupKey, usize> = HashMap::new();

        for e in entries {
            let can_merge = !e.mod_name.is_empty() && !e.tier_str.is_empty();
            let gkey = (
                e.is_frac,
                e.is_desec,
                e.is_craft,
                e.mod_name.clone(),
                e.tier_str.clone(),
            );
            if can_merge && let Some(&idx) = seen_group.get(&gkey) {
                grouped[idx].5.extend(e.lines);
            } else {
                if can_merge {
                    seen_group.insert(gkey, grouped.len());
                }
                grouped.push((
                    e.is_frac,
                    e.is_desec,
                    e.is_craft,
                    e.mod_name,
                    e.tier_str,
                    e.lines,
                ));
            }
        }

        // Emit any merged secondary mods (`mods[1..]`) whose own stat line did not appear separately,
        // preserving exact Prefix/Suffix counts without double-counting the already-summed stat value.
        for (is_frac, is_desec, is_craft, mod_name, tier_str) in secondary_mods {
            let gkey = (
                is_frac,
                is_desec,
                is_craft,
                mod_name.clone(),
                tier_str.clone(),
            );
            if seen_group.contains_key(&gkey) {
                continue;
            }
            seen_group.insert(gkey, grouped.len());
            grouped.push((
                is_frac,
                is_desec,
                is_craft,
                mod_name,
                tier_str,
                vec!["(merged modifier — value included above)".to_string()],
            ));
        }

        let mut out_lines = Vec::new();
        for (is_frac, is_desec, is_craft, mod_name, tier_str, txts) in grouped {
            let mut flag_words = Vec::new();
            if is_frac {
                flag_words.push("Fractured");
            }
            if is_desec {
                flag_words.push("Desecrated");
            }
            if is_craft {
                flag_words.push("Crafted");
            }
            let flag_prefix = if flag_words.is_empty() {
                String::new()
            } else {
                format!("{} ", flag_words.join(" "))
            };
            let side = if tier_str.starts_with(['S', 's']) {
                "Suffix"
            } else if tier_str.starts_with(['P', 'p']) {
                "Prefix"
            } else if mod_name.to_ascii_lowercase().starts_with("of ") {
                "Suffix"
            } else {
                "Prefix"
            };
            let digits: String = tier_str.chars().filter(|c| c.is_ascii_digit()).collect();
            let tier_num = digits.parse::<u8>().unwrap_or(0);
            if tier_num > 0 {
                out_lines.push(format!(
                    "{{ {flag_prefix}{side} Modifier \"{mod_name}\" (Tier: {tier_num}) }}"
                ));
            } else {
                out_lines.push(format!("{{ {flag_prefix}{side} Modifier \"{mod_name}\" }}"));
            }
            out_lines.extend(txts);
        }
        if !out_lines.is_empty() {
            sections.push(out_lines);
        }
    } else {
        // Fallback: preserve bucket sections and append `(fractured)` / `(desecrated)` / `(crafted)`
        // from JSON key, `domain`, or `flags` when `mods[]` metadata is absent.
        for key in KEYS {
            let mut lines = Vec::new();
            for e in entries.iter().filter(|e| e.key == key) {
                for line in &e.lines {
                    let mut out = line.clone();
                    if e.is_frac && !out.contains("(fractured)") {
                        out.push_str(" (fractured)");
                    }
                    if e.is_desec && !out.contains("(desecrated)") {
                        out.push_str(" (desecrated)");
                    }
                    if e.is_craft && !out.contains("(crafted)") {
                        out.push_str(" (crafted)");
                    }
                    lines.push(out);
                }
            }
            if !lines.is_empty() {
                sections.push(lines);
            }
        }
    }

    has_any_frac
}

/// Convert a GGG Trade2 `result[i].item` JSON object into canonical PoE2 item text
/// compatible with `poe2_craft_solver::parse_poe2_item` and the Craft Lab UI.
pub fn format_trade2_item_text(item: &serde_json::Value) -> String {
    let rarity = trade2_rarity_str(item);
    let name = item
        .get("name")
        .and_then(|v| v.as_str())
        .map(clean_poe2_trade_markup)
        .unwrap_or_default();
    let type_line = item
        .get("typeLine")
        .and_then(|v| v.as_str())
        .map(clean_poe2_trade_markup)
        .unwrap_or_default();
    let base_type = item
        .get("baseType")
        .and_then(|v| v.as_str())
        .map(clean_poe2_trade_markup)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| type_line.clone());

    let mut sections: Vec<Vec<String>> = Vec::new();

    // 1) Header section
    let mut header = Vec::new();
    if let Some(cls) = infer_item_class_from_trade2(item, &base_type, &type_line)
        && !cls.eq_ignore_ascii_case("Unknown")
    {
        header.push(format!("Item Class: {cls}"));
    }
    header.push(format!("Rarity: {rarity}"));
    if !name.is_empty() {
        header.push(name);
        if !base_type.is_empty() {
            header.push(base_type);
        }
    } else if !type_line.is_empty() {
        header.push(type_line);
    } else if !base_type.is_empty() {
        header.push(base_type);
    }
    sections.push(header);

    // 2) Properties (Quality, Defences, Weapon DPS, Spirit, Block)
    if let Some(props) = item.get("properties").and_then(|v| v.as_array()) {
        let mut prop_lines = Vec::new();
        for prop in props {
            if let Some(line) = format_trade2_property(prop) {
                prop_lines.push(line);
            }
        }
        if !prop_lines.is_empty() {
            sections.push(prop_lines);
        }
    }

    // 3) Sockets
    if let Some(sockets) = item.get("sockets").and_then(|v| v.as_array())
        && !sockets.is_empty()
    {
        let s_str = vec!["S"; sockets.len()].join(" ");
        sections.push(vec![format!("Sockets: {s_str}")]);
    }

    // 4) Item Level
    if let Some(ilvl) = item.get("ilvl").and_then(|v| v.as_u64())
        && ilvl > 0
    {
        sections.push(vec![format!("Item Level: {ilvl}")]);
    }

    // 5) Mod sections in canonical PoE2 order
    append_mod_lines(&mut sections, item, "enchantMods", Some("(enchant)"));
    append_mod_lines(&mut sections, item, "implicitMods", Some("(implicit)"));
    append_mod_lines(&mut sections, item, "runeMods", Some("(rune)"));
    let has_any_frac_mod = append_explicit_mod_sections(&mut sections, item);

    // 6) Footer flags
    let mut footer = Vec::new();
    if has_any_frac_mod
        || item
            .get("fractured")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    {
        footer.push("Fractured Item".to_string());
    }
    if item
        .get("corrupted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        footer.push("Corrupted".to_string());
    }
    if item
        .get("duplicated")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        footer.push("Mirrored".to_string());
    }
    if item.get("identified").and_then(|v| v.as_bool()) == Some(false) {
        footer.push("Unidentified".to_string());
    }
    if !footer.is_empty() {
        sections.push(footer);
    }

    sections
        .into_iter()
        .map(|lines| lines.join("\n"))
        .collect::<Vec<_>>()
        .join("\n--------\n")
}

/// Canonical alias for [`format_trade2_item_text`]: convert a raw GGG Trade2 `item` JSON object
/// into PoE2 item text compatible with `poe2_craft_solver::parse_poe2_item`.
pub fn trade2_item_to_text(item: &serde_json::Value) -> String {
    format_trade2_item_text(item)
}

/// Convert a GGG Trade2 JSON payload into canonical PoE2 item text.
///
/// Accepts:
/// 1. A single Trade2 `/api/trade2/fetch` entry `{ "item": { ... }, "listing": { ... } }`
/// 2. A Trade2 `/api/trade2/fetch` response envelope `{ "result": [ { "item": { ... }, ... } ] }`
/// 3. A raw Trade2 `item` JSON object `{ "baseType": "...", "explicitMods": [...], ... }`
///
/// When `listing.price.{amount, currency}` (or `item.note`) is present, appends a canonical
/// `Note: ~b/o <amount> <currency>` section so the solver preserves the exact listed ask price.
pub fn trade2_entry_to_item_text(val: &serde_json::Value) -> anyhow::Result<String> {
    let entry = if val.get("item").and_then(|v| v.as_object()).is_some() {
        val
    } else if let Some(first) = val
        .get("result")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .filter(|e| e.get("item").and_then(|v| v.as_object()).is_some())
    {
        first
    } else {
        val
    };

    let (item, listing) = if let Some(it) = entry.get("item").and_then(|v| v.as_object()) {
        (serde_json::Value::Object(it.clone()), entry.get("listing"))
    } else if entry.as_object().is_some_and(|o| {
        o.contains_key("baseType")
            || o.contains_key("typeLine")
            || o.contains_key("explicitMods")
            || o.contains_key("properties")
            || o.contains_key("ilvl")
    }) {
        (entry.clone(), None)
    } else {
        anyhow::bail!(
            "Trade2 JSON must be a fetch entry `{{\"item\": ..., \"listing\": ...}}`, a fetch response `{{\"result\": [...]}}`, or a raw Trade2 `item` object"
        );
    };

    let mut text = format_trade2_item_text(&item);
    if text.trim().is_empty() {
        anyhow::bail!("Trade2 item JSON produced empty item text");
    }

    if !text.lines().any(|l| {
        let lt = l.trim_start();
        lt.starts_with("Note:") || lt.starts_with("note:")
    }) {
        let buyout_note = listing
            .and_then(|l| l.get("price"))
            .and_then(|p| {
                let amt = p.get("amount")?.as_f64()?;
                let cur = p.get("currency")?.as_str()?.trim();
                if !amt.is_finite() || amt <= 0.0 || cur.is_empty() {
                    return None;
                }
                if (amt - amt.round()).abs() < 1e-6 {
                    Some(format!("Note: ~b/o {} {cur}", amt.round() as i64))
                } else {
                    Some(format!("Note: ~b/o {amt} {cur}"))
                }
            })
            .or_else(|| {
                item.get("note")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| s.starts_with('~'))
                    .map(|s| format!("Note: {s}"))
            });
        if let Some(note_line) = buyout_note {
            text.push_str("\n--------\n");
            text.push_str(&note_line);
        }
    }

    Ok(text)
}

/// Parse one element of a Trade2 `/api/trade2/fetch` `result` array into a [`TradeStashEntry`].
pub fn parse_trade2_stash_entry(entry: &serde_json::Value) -> Option<TradeStashEntry> {
    let id = entry.get("id").and_then(|v| v.as_str())?.to_string();
    let item = entry.get("item")?;
    let listing = entry.get("listing");
    let stash = listing.and_then(|l| l.get("stash"));

    let tab = stash
        .and_then(|s| s.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("Stash")
        .to_string();
    let x = stash
        .and_then(|s| s.get("x"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let y = stash
        .and_then(|s| s.get("y"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let w = item
        .get("w")
        .and_then(|v| v.as_u64())
        .unwrap_or(1)
        .max(1) as u32;
    let h = item
        .get("h")
        .and_then(|v| v.as_u64())
        .unwrap_or(1)
        .max(1) as u32;

    let price_tag = listing
        .and_then(|l| l.get("price"))
        .and_then(|p| {
            let amt = p.get("amount")?.as_f64()?;
            let cur = p.get("currency")?.as_str()?;
            if (amt - amt.round()).abs() < 1e-6 {
                Some(format!("{} {cur}", amt.round() as i64))
            } else {
                Some(format!("{amt} {cur}"))
            }
        })
        .unwrap_or_default();

    let rarity = trade2_rarity_str(item);
    let name = item
        .get("name")
        .and_then(|v| v.as_str())
        .map(clean_poe2_trade_markup)
        .unwrap_or_default();
    let type_line = item
        .get("typeLine")
        .and_then(|v| v.as_str())
        .map(clean_poe2_trade_markup)
        .unwrap_or_default();
    let base_type = item
        .get("baseType")
        .and_then(|v| v.as_str())
        .map(clean_poe2_trade_markup)
        .filter(|s| !s.is_empty())
        .unwrap_or(type_line);
    let ilvl = item.get("ilvl").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
    let item_text = format_trade2_item_text(item);

    Some(TradeStashEntry {
        id,
        tab,
        x,
        y,
        w,
        h,
        price_tag,
        name,
        base_type,
        rarity,
        ilvl,
        item_text,
    })
}

/// Sort, deduplicate, and merge consecutive buyout prices into inclusive `(lo, hi)` ranges
/// (e.g. `[999, 997, 998]` -> `[(997, 999)]`, `[1, 3, 4, 5, 10]` -> `[(1, 1), (3, 5), (10, 10)]`).
pub fn group_contiguous_prices(prices: &[u32]) -> Vec<(u32, u32)> {
    let mut sorted: Vec<u32> = prices.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for p in sorted {
        if let Some((_, hi)) = ranges.last_mut()
            && *hi < u32::MAX
            && p == *hi + 1
        {
            *hi = p;
        } else {
            ranges.push((p, p));
        }
    }
    ranges
}

/// Extract the positive integer buyout price from a [`TradeStashEntry`]'s `price_tag`
/// (e.g. `"995 wisdom"` -> `Some(995)`, `"~price 998 wisdom"` -> `Some(998)`).
pub fn extract_buyout_price_amount(entry: &TradeStashEntry) -> Option<u32> {
    extract_price_amount_from_tag(&entry.price_tag)
}

/// Extract the first positive integer buyout amount from a price tag string
/// (e.g. `"995 wisdom"` -> `Some(995)`).
pub fn extract_price_amount_from_tag(tag: &str) -> Option<u32> {
    for tok in tag.split_whitespace() {
        let clean = tok.trim_matches(|c: char| !c.is_ascii_digit());
        if !clean.is_empty()
            && let Ok(v) = clean.parse::<u32>()
            && v > 0
        {
            return Some(v);
        }
    }
    None
}

/// Plan disjoint, strictly narrower `(lo, hi)` price sub-ranges to resolve an overflowed
/// Trade2 buyout auto-discovery search (`total > returned_len`) after running `price: asc` and
/// `price: desc` on `(lo, hi)`.
///
/// - If all observed items share a single price `p`, returns `[(p, Some(p))]` (hands off to
///   exact-price indexed/rarity/ilvl pagination).
/// - If multiple distinct prices `p_0 < p_1 < ... < p_k` were observed, emits each exact price
///   `(p_i, Some(p_i))` plus every unexplored interior gap `(p_i + 1, Some(p_{i+1} - 1))`.
pub fn plan_buyout_discovery_subranges(
    lo: u32,
    hi: Option<u32>,
    observed_prices: &[u32],
) -> Vec<(u32, Option<u32>)> {
    let mut uniq: Vec<u32> = observed_prices
        .iter()
        .copied()
        .filter(|&p| p >= lo && hi.is_none_or(|h| p <= h))
        .collect();
    uniq.sort_unstable();
    uniq.dedup();
    if uniq.is_empty() {
        return Vec::new();
    }
    if uniq.len() == 1 {
        let p = uniq[0];
        return vec![(p, Some(p))];
    }
    let mut out: Vec<(u32, Option<u32>)> = Vec::with_capacity(uniq.len() * 2 - 1);
    for (idx, &p) in uniq.iter().enumerate() {
        out.push((p, Some(p)));
        if let Some(&next_p) = uniq.get(idx + 1)
            && let Some(gap_lo) = p.checked_add(1)
            && let Some(gap_hi) = next_p.checked_sub(1)
            && gap_lo <= gap_hi
        {
            out.push((gap_lo, Some(gap_hi)));
        }
    }
    out
}

/// Build a Trade2 `/api/trade2/search/poe2/{league}` JSON body for an account's buyout
/// stash listings with `price: { option: currency, min: min_price }` and optional `max: max_price`
/// (omitting `max` discovers ALL public tabs priced in `currency` with amount `>= min_price`).
#[allow(clippy::too_many_arguments)]
pub fn build_buyout_all_search_query_sorted(
    account: &str,
    currency: &str,
    min_price: u32,
    max_price: Option<u32>,
    rarity_opt: Option<&str>,
    ilvl_range: Option<(u8, u8)>,
    sort_field: &str,
    sort_dir: &str,
) -> serde_json::Value {
    let mut price_obj = serde_json::Map::new();
    price_obj.insert(
        "option".to_string(),
        serde_json::Value::String(currency.trim().to_string()),
    );
    price_obj.insert("min".to_string(), serde_json::json!(min_price));
    if let Some(max_p) = max_price {
        price_obj.insert("max".to_string(), serde_json::json!(max_p));
    }
    let mut filters = serde_json::Map::new();
    filters.insert(
        "trade_filters".to_string(),
        serde_json::json!({
            "filters": {
                "account": { "input": account.trim() },
                "price": serde_json::Value::Object(price_obj)
            }
        }),
    );
    if let Some(rarity) = rarity_opt.map(str::trim).filter(|s| !s.is_empty()) {
        filters.insert(
            "type_filters".to_string(),
            serde_json::json!({
                "filters": {
                    "rarity": { "option": rarity }
                }
            }),
        );
    }
    if let Some((lo, hi)) = ilvl_range {
        filters.insert(
            "misc_filters".to_string(),
            serde_json::json!({
                "filters": {
                    "ilvl": {
                        "min": lo,
                        "max": hi
                    }
                }
            }),
        );
    }
    let field = if sort_field.eq_ignore_ascii_case("indexed") {
        "indexed"
    } else {
        "price"
    };
    let dir = if sort_dir.eq_ignore_ascii_case("desc") {
        "desc"
    } else {
        "asc"
    };
    let mut sort = serde_json::Map::new();
    sort.insert(field.to_string(), serde_json::Value::String(dir.to_string()));
    serde_json::json!({
        "query": {
            "status": { "option": "any" },
            "filters": serde_json::Value::Object(filters)
        },
        "sort": serde_json::Value::Object(sort)
    })
}

/// Build a Trade2 `/api/trade2/search/poe2/{league}` JSON body for an account's buyout
/// stash listings across an inclusive price range `[min_price, max_price]` with explicit sort
/// field (`"price"` or `"indexed"`) and direction (`"asc"` or `"desc"`).
#[allow(clippy::too_many_arguments)]
pub fn build_buyout_range_search_query_sorted(
    account: &str,
    currency: &str,
    min_price: u32,
    max_price: u32,
    rarity_opt: Option<&str>,
    ilvl_range: Option<(u8, u8)>,
    sort_field: &str,
    sort_dir: &str,
) -> serde_json::Value {
    build_buyout_all_search_query_sorted(
        account,
        currency,
        min_price,
        Some(max_price),
        rarity_opt,
        ilvl_range,
        sort_field,
        sort_dir,
    )
}

/// Build a Trade2 `/api/trade2/search/poe2/{league}` JSON body for an account's buyout
/// stash listings across an inclusive price range `[min_price, max_price]` (e.g. Wisdom-priced
/// Craft Stash tabs `997..=999`), optionally filtered by rarity (`normal`/`magic`/`rare`/`unique`)
/// and inclusive `ilvl` range (`(min, max)`).
pub fn build_buyout_range_search_query(
    account: &str,
    currency: &str,
    min_price: u32,
    max_price: u32,
    rarity_opt: Option<&str>,
    ilvl_range: Option<(u8, u8)>,
) -> serde_json::Value {
    build_buyout_range_search_query_sorted(
        account, currency, min_price, max_price, rarity_opt, ilvl_range, "price", "asc",
    )
}

/// Disjoint initial `ilvl` split bands (`1..=79` and `80..=100`) used after a full rarity bucket
/// exceeds 100 items, avoiding a redundant `1..=100` re-query while isolating endgame `i80+` bases.
pub fn initial_ilvl_split_ranges() -> [(u8, u8); 2] {
    [(1, 79), (80, 100)]
}

/// Build a Trade2 `/api/trade2/search/poe2/{league}` JSON body for an account's exact-buyout
/// stash listings (e.g. Wisdom-priced Craft Stash tabs), optionally filtered by rarity
/// (`normal`/`magic`/`rare`/`unique`) and inclusive `ilvl` range (`(min, max)`).
pub fn build_buyout_search_query(
    account: &str,
    currency: &str,
    price: u32,
    rarity_opt: Option<&str>,
    ilvl_range: Option<(u8, u8)>,
) -> serde_json::Value {
    build_buyout_range_search_query(account, currency, price, price, rarity_opt, ilvl_range)
}

/// Split an inclusive `[lo, hi]` item-level range at midpoint into two disjoint sub-ranges
/// `[lo, mid]` and `[mid + 1, hi]`. Returns `None` when `lo >= hi` to terminate pagination cleanly.
pub fn split_ilvl_range(lo: u8, hi: u8) -> Option<((u8, u8), (u8, u8))> {
    if lo >= hi {
        return None;
    }
    let mid = lo + (hi - lo) / 2;
    Some(((lo, mid), (mid + 1, hi)))
}

/// Build a Trade2 `/api/trade2/search/poe2/{league}` JSON body for an account's instant-buyout
/// (`status: securable`) Merchant Tab listings, optionally scoped to a currency floor band.
pub fn build_merchant_search_query(
    account: &str,
    price_band: Option<(&str, u32)>,
    sort_dir: &str,
) -> serde_json::Value {
    let mut trade_filters = serde_json::Map::new();
    trade_filters.insert(
        "account".to_string(),
        serde_json::json!({ "input": account.trim() }),
    );
    if let Some((curr, min_val)) = price_band {
        trade_filters.insert(
            "price".to_string(),
            serde_json::json!({
                "option": curr,
                "min": min_val
            }),
        );
    }
    serde_json::json!({
        "query": {
            "status": { "option": "securable" },
            "filters": {
                "trade_filters": {
                    "filters": serde_json::Value::Object(trade_filters)
                }
            }
        },
        "sort": { "price": sort_dir }
    })
}

/// Deduplicate listing IDs across search bands and split into cached hits vs IDs that
/// still require `/api/trade2/fetch`.
pub fn partition_cached_listing_ids(
    ids: &[&str],
    seen_ids: &mut std::collections::HashSet<String>,
    cache: &HashMap<String, TradeMerchantEntry>,
) -> (Vec<TradeMerchantEntry>, Vec<String>) {
    let mut hits = Vec::new();
    let mut missing = Vec::new();
    for &id in ids {
        if !seen_ids.insert(id.to_string()) {
            continue;
        }
        if let Some(hit) = cache.get(id) {
            hits.push(hit.clone());
        } else {
            missing.push(id.to_string());
        }
    }
    (hits, missing)
}

/// Filter fetched [`TradeMerchantEntry`] items by excluding a specific buyout currency
/// (for example `Some("wisdom")` to keep Craft Stash Wisdom tabs out of Merchant Reprice).
pub fn filter_merchant_entries(
    entries: Vec<TradeMerchantEntry>,
    exclude_currency: Option<&str>,
) -> Vec<TradeMerchantEntry> {
    let Some(excl) = exclude_currency.map(str::trim).filter(|s| !s.is_empty()) else {
        return entries;
    };
    entries
        .into_iter()
        .filter(|e| !e.price_currency.eq_ignore_ascii_case(excl))
        .collect()
}

/// Parse one element of a Trade2 `/api/trade2/fetch` `result` array into a [`TradeMerchantEntry`],
/// capturing `listing.indexed`, exact buyout `price_amount`/`price_currency`, stash placement,
/// and canonical PoE2 item text.
pub fn parse_trade2_merchant_entry(entry: &serde_json::Value) -> Option<TradeMerchantEntry> {
    let base = parse_trade2_stash_entry(entry)?;
    let listing = entry.get("listing");
    let indexed_utc = listing
        .and_then(|l| l.get("indexed"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let price = listing.and_then(|l| l.get("price"));
    let price_amount = price
        .and_then(|p| p.get("amount"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let price_currency = price
        .and_then(|p| p.get("currency"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    Some(TradeMerchantEntry {
        id: base.id,
        tab: base.tab,
        x: base.x,
        y: base.y,
        w: base.w,
        h: base.h,
        price_amount,
        price_currency,
        price_tag: base.price_tag,
        indexed_utc,
        name: base.name,
        base_type: base.base_type,
        rarity: base.rarity,
        ilvl: base.ilvl,
        item_text: base.item_text,
    })
}

// ----------------------------------------------------------------------------- Native GGG Hourly Currency Exchange Digest + Cross-Source Outlier Guard

/// Minimum traded units required in the adaptive 1–6h window before an item is considered liquid.
pub const CX_MIN_WINDOW_UNITS: u64 = 10;
/// Minimum share (`0.20` = 20%) of an item's total traded volume that a pair must carry to
/// participate in primary widest-volume-path pricing.
pub const CX_MIN_VOLUME_SHARE: f64 = 0.20;
/// Maximum number of hourly buckets considered by the adaptive window (`1..=6` hours).
pub const CX_MAX_WINDOW_HOURS: usize = 6;
/// Cross-source disagreement ratio threshold (`10x`) between `poe.ninja` and GGG Hourly CX.
pub const CX_OUTLIER_RATIO: f64 = 10.0;
/// Public unauthenticated GGG PoE2 hourly Currency Exchange endpoint base URL.
pub const GGG_CX_POE2_BASE: &str = "https://web.poecdn.com/api/currency-exchange/poe2";

/// One market record inside a GGG hourly Currency Exchange digest payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CxMarketRecord {
    pub league: String,
    pub market_id: String,
    #[serde(default)]
    pub volume_traded: HashMap<String, f64>,
    #[serde(default)]
    pub lowest_stock: HashMap<String, f64>,
    #[serde(default)]
    pub highest_stock: HashMap<String, f64>,
    #[serde(default)]
    pub lowest_ratio: HashMap<String, f64>,
    #[serde(default)]
    pub highest_ratio: HashMap<String, f64>,
}

/// One hourly Currency Exchange snapshot fetched from `web.poecdn.com/api/currency-exchange/poe2/{ts}`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CxHourlySnapshot {
    #[serde(default)]
    pub timestamp_secs: u64,
    #[serde(default)]
    pub next_change_id: Option<u64>,
    #[serde(default)]
    pub markets: Vec<CxMarketRecord>,
}

impl CxHourlySnapshot {
    /// Parse a raw GGG hourly CX JSON payload for `timestamp_secs`.
    pub fn parse_json(timestamp_secs: u64, body: &str) -> anyhow::Result<Self> {
        let mut snap: Self = serde_json::from_str(body)?;
        snap.timestamp_secs = timestamp_secs;
        Ok(snap)
    }
}

/// Aggregated widest-volume-path price for a single currency slug from GGG Hourly CX.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CxItemPrice {
    /// Canonical lowercase GGG currency slug (e.g. `"exalted"`, `"chaos"`, `"perfect-exalted-orb"`).
    pub id: String,
    /// Implied price in Divine Orbs along the widest-volume path from `"divine"`.
    pub divine: f64,
    /// Adaptive window length in hours (`1..=6`) used to reach liquidity.
    pub window_hours: usize,
    /// Total traded units of `id` across all pairs in the selected adaptive window.
    pub total_units: u64,
    /// Bottleneck Divine-equivalent volume along the chosen widest path.
    pub bottleneck_div: f64,
    /// Volume share (`0.0..=1.0`) of the chosen pricing edge among `id`'s trades in the window.
    pub edge_volume_share: f64,
    /// Hop path from `"divine"` to `id` (e.g. `["divine", "exalted", "chaos"]`).
    pub path: Vec<String>,
    /// True if `total_units < 10` after expanding to the full window or `edge_volume_share < 0.20`.
    pub thin_liquidity: bool,
}

/// Complete widest-volume-path pricing digest derived from 1–6 GGG hourly CX snapshots.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CxDigest {
    pub league: String,
    pub hours_loaded: usize,
    pub latest_timestamp_secs: u64,
    pub prices: HashMap<String, CxItemPrice>,
}

/// Summary returned by [`PriceBook::apply_cx_guard`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CxGuardReport {
    pub matched_items: usize,
    pub outlier_count: usize,
    pub thin_liquidity_count: usize,
    pub overridden_with_cx: usize,
    pub flagged_outliers: Vec<CxOutlierFlag>,
}

/// Detailed record of a >=10x cross-source disagreement detected by [`PriceBook::apply_cx_guard`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CxOutlierFlag {
    pub name: String,
    pub cx_id: String,
    pub ninja_divine: f64,
    pub cx_divine: f64,
    pub ratio: f64,
    pub cx_thin_liquidity: bool,
    pub replaced_with_cx: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct EdgeAgg {
    vol_a: f64,
    vol_b: f64,
}

fn parse_market_pair(rec: &CxMarketRecord) -> Option<(String, String, f64, f64)> {
    let (raw_a, raw_b) = rec.market_id.split_once('|')?;
    let a = raw_a.trim().to_ascii_lowercase();
    let b = raw_b.trim().to_ascii_lowercase();
    if a.is_empty() || b.is_empty() || a == b {
        return None;
    }
    let va = rec
        .volume_traded
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(&a))
        .map(|(_, &v)| v)
        .unwrap_or(0.0);
    let vb = rec
        .volume_traded
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(&b))
        .map(|(_, &v)| v)
        .unwrap_or(0.0);
    if !(va.is_finite() && vb.is_finite() && va > 0.0 && vb > 0.0) {
        return None;
    }
    if a < b {
        Some((a, b, va, vb))
    } else {
        Some((b, a, vb, va))
    }
}

type CxPairMap = HashMap<(String, String), EdgeAgg>;
type CxTotalsMap = HashMap<String, f64>;

#[derive(Debug, Clone)]
struct CxAdjEdge {
    target: String,
    vol_u: f64,
    vol_v: f64,
    share_v: f64,
    window_h: usize,
}

fn aggregate_pairs_over_hours(
    snapshots: &[CxHourlySnapshot],
    league: &str,
    hours: usize,
) -> (CxPairMap, CxTotalsMap) {
    let mut edges: HashMap<(String, String), EdgeAgg> = HashMap::new();
    let mut item_totals: HashMap<String, f64> = HashMap::new();
    let take_n = hours.min(snapshots.len());

    for snap in snapshots.iter().take(take_n) {
        for rec in &snap.markets {
            if !league.is_empty() && !rec.league.eq_ignore_ascii_case(league) {
                continue;
            }
            let Some((a, b, va, vb)) = parse_market_pair(rec) else {
                continue;
            };
            let entry = edges.entry((a.clone(), b.clone())).or_default();
            entry.vol_a += va;
            entry.vol_b += vb;
            *item_totals.entry(a).or_insert(0.0) += va;
            *item_totals.entry(b).or_insert(0.0) += vb;
        }
    }
    (edges, item_totals)
}

impl CxDigest {
    /// Build a [`CxDigest`] from up to 6 hourly snapshots ordered newest-first (`snapshots[0]`
    /// is the most recent completed hour).
    ///
    /// Algorithm:
    /// 1. **Adaptive 1–6h volume window:** for each currency item, starts at 1 hour and expands
    ///    up to 6 hours until total traded units `>= 10` AND its strongest trading pair holds
    ///    `>= 20%` of its volume share (otherwise stops at the full available window and flags
    ///    `thin_liquidity = true`).
    /// 2. **Widest-volume-path pricing:** runs a bottleneck maximum-capacity Dijkstra search from
    ///    `"divine"` (`price = 1.0`) where edge capacity is Divine-equivalent traded volume
    ///    `vol_u * price_div[u]`, preferring edges carrying `>= 20%` share of the target item's
    ///    window volume so thin 1-unit side-market spoofs cannot distort prices.
    pub fn from_snapshots(league: &str, snapshots: &[CxHourlySnapshot]) -> Self {
        let mut sorted: Vec<CxHourlySnapshot> = snapshots.to_vec();
        sorted.sort_by_key(|s| std::cmp::Reverse(s.timestamp_secs));
        sorted.truncate(CX_MAX_WINDOW_HOURS);

        let latest_timestamp_secs = sorted.first().map(|s| s.timestamp_secs).unwrap_or(0);
        let hours_loaded = sorted.len();
        if hours_loaded == 0 {
            return Self {
                league: league.to_string(),
                hours_loaded: 0,
                latest_timestamp_secs: 0,
                prices: HashMap::new(),
            };
        }

        // Precompute cumulative edge aggregates for each window length h = 1..=hours_loaded.
        let mut by_hour: Vec<(CxPairMap, CxTotalsMap)> = Vec::with_capacity(hours_loaded);
        for h in 1..=hours_loaded {
            by_hour.push(aggregate_pairs_over_hours(&sorted, league, h));
        }

        let all_items: Vec<String> = by_hour
            .last()
            .map(|(_, totals)| totals.keys().cloned().collect())
            .unwrap_or_default();

        // Step 1: Select each item's adaptive 1..=6h window (`>= 10` units and a pair with >= 20% share).
        let mut item_window: HashMap<String, usize> = HashMap::with_capacity(all_items.len());
        let mut item_window_units: HashMap<String, f64> = HashMap::with_capacity(all_items.len());
        for item in &all_items {
            let mut chosen_h = hours_loaded;
            for h in 1..=hours_loaded {
                let (ref edges, ref totals) = by_hour[h - 1];
                let total_u = totals.get(item).copied().unwrap_or(0.0);
                if total_u < CX_MIN_WINDOW_UNITS as f64 {
                    continue;
                }
                let max_edge_u = edges
                    .iter()
                    .filter_map(|((a, b), agg)| {
                        if a == item {
                            Some(agg.vol_a)
                        } else if b == item {
                            Some(agg.vol_b)
                        } else {
                            None
                        }
                    })
                    .fold(0.0f64, f64::max);
                if total_u > 0.0 && (max_edge_u / total_u) >= CX_MIN_VOLUME_SHARE {
                    chosen_h = h;
                    break;
                }
            }
            let units = by_hour[chosen_h - 1]
                .1
                .get(item)
                .copied()
                .unwrap_or(0.0);
            item_window.insert(item.clone(), chosen_h);
            item_window_units.insert(item.clone(), units);
        }

        // Step 2: Build adjacency list using each target item's selected adaptive window.
        let mut adj: HashMap<String, Vec<CxAdjEdge>> = HashMap::new();
        for item_v in &all_items {
            let h_v = item_window[item_v];
            let (ref edges, ref totals) = by_hour[h_v - 1];
            let total_v = totals.get(item_v).copied().unwrap_or(0.0);
            if total_v <= 0.0 {
                continue;
            }
            for ((a, b), agg) in edges {
                if a == item_v && agg.vol_a > 0.0 && agg.vol_b > 0.0 {
                    let share_v = agg.vol_a / total_v;
                    adj.entry(b.clone()).or_default().push(CxAdjEdge {
                        target: a.clone(),
                        vol_u: agg.vol_b,
                        vol_v: agg.vol_a,
                        share_v,
                        window_h: h_v,
                    });
                } else if b == item_v && agg.vol_a > 0.0 && agg.vol_b > 0.0 {
                    let share_v = agg.vol_b / total_v;
                    adj.entry(a.clone()).or_default().push(CxAdjEdge {
                        target: b.clone(),
                        vol_u: agg.vol_a,
                        vol_v: agg.vol_b,
                        share_v,
                        window_h: h_v,
                    });
                }
            }
        }

        let mut prices: HashMap<String, CxItemPrice> = HashMap::new();
        if !all_items.iter().any(|k| k == "divine") {
            return Self {
                league: league.to_string(),
                hours_loaded,
                latest_timestamp_secs,
                prices,
            };
        }

        // Widest-volume-path Dijkstra from `"divine"` (2 passes: Pass 1 requires >=20% share;
        // Pass 2 fills any remaining disconnected thin-liquidity items without the 20% share gate).
        #[derive(Clone)]
        struct BestNode {
            bottleneck_div: f64,
            divine: f64,
            share: f64,
            window_h: usize,
            path: Vec<String>,
            used_fallback: bool,
        }

        let div_units = item_window_units.get("divine").copied().unwrap_or(0.0);
        let div_h = item_window.get("divine").copied().unwrap_or(1);
        let mut best: HashMap<String, BestNode> = HashMap::new();
        best.insert(
            "divine".to_string(),
            BestNode {
                bottleneck_div: f64::INFINITY,
                divine: 1.0,
                share: 1.0,
                window_h: div_h,
                path: vec!["divine".to_string()],
                used_fallback: false,
            },
        );

        let run_dijkstra = |best: &mut HashMap<String, BestNode>, enforce_share: bool| {
            let mut visited: std::collections::HashSet<String> = std::collections::HashSet::new();
            loop {
                // Pick unvisited node with maximum bottleneck Divine volume
                let next_u = best
                    .iter()
                    .filter(|(k, _)| !visited.contains(*k))
                    .max_by(|a, b| a.1.bottleneck_div.total_cmp(&b.1.bottleneck_div))
                    .map(|(k, v)| (k.clone(), v.clone()));
                let Some((u, u_state)) = next_u else {
                    break;
                };
                visited.insert(u.clone());
                if u_state.path.len() >= 4 {
                    continue; // Limit to 3 hops to avoid noisy long chains
                }
                let Some(neighbors) = adj.get(&u) else {
                    continue;
                };
                for edge in neighbors {
                    let v = &edge.target;
                    if enforce_share && edge.share_v < CX_MIN_VOLUME_SHARE {
                        continue;
                    }
                    if u_state.path.contains(v) {
                        continue;
                    }
                    let edge_div_vol = edge.vol_u * u_state.divine;
                    if !edge_div_vol.is_finite() || edge_div_vol <= 0.0 {
                        continue;
                    }
                    let cand_cap = u_state.bottleneck_div.min(edge_div_vol);
                    let cand_price = u_state.divine * (edge.vol_u / edge.vol_v);
                    if !cand_price.is_finite() || cand_price <= 0.0 {
                        continue;
                    }
                    let improve = match best.get(v) {
                        None => true,
                        Some(cur) => {
                            if !enforce_share && !cur.used_fallback {
                                false // Never overwrite a >=20% share path with a fallback path
                            } else {
                                cand_cap > cur.bottleneck_div
                            }
                        }
                    };
                    if improve {
                        let mut p = u_state.path.clone();
                        p.push(v.clone());
                        best.insert(
                            v.clone(),
                            BestNode {
                                bottleneck_div: cand_cap,
                                divine: cand_price,
                                share: edge.share_v,
                                window_h: edge.window_h,
                                path: p,
                                used_fallback: !enforce_share || u_state.used_fallback,
                            },
                        );
                    }
                }
            }
        };

        run_dijkstra(&mut best, true);
        run_dijkstra(&mut best, false);

        for (id, node) in best {
            let total_units = item_window_units
                .get(&id)
                .copied()
                .unwrap_or(0.0)
                .round() as u64;
            let bottleneck_div = if node.bottleneck_div.is_infinite() {
                div_units
            } else {
                node.bottleneck_div
            };
            let thin_liquidity = total_units < CX_MIN_WINDOW_UNITS
                || node.share < CX_MIN_VOLUME_SHARE
                || node.used_fallback;
            prices.insert(
                id.clone(),
                CxItemPrice {
                    id,
                    divine: node.divine,
                    window_hours: node.window_h,
                    total_units,
                    bottleneck_div,
                    edge_volume_share: node.share,
                    path: node.path,
                    thin_liquidity,
                },
            );
        }

        Self {
            league: league.to_string(),
            hours_loaded,
            latest_timestamp_secs,
            prices,
        }
    }
}

/// Align any Unix epoch timestamp down to the top of its UTC hour (`ts - ts % 3600`).
pub const fn align_cx_hour(epoch_secs: u64) -> u64 {
    epoch_secs - (epoch_secs % 3600)
}

/// Unauthenticated client for GGG's public hourly PoE2 Currency Exchange digest
/// (`https://web.poecdn.com/api/currency-exchange/poe2/{ts}`) with immutable per-hour disk caching.
pub struct CxClient {
    cache_dir: PathBuf,
    agent: ureq::Agent,
    last_req: Mutex<Option<Instant>>,
}

impl CxClient {
    const SPACING: Duration = Duration::from_secs(1);

    pub fn new(cache_dir: impl AsRef<Path>) -> Self {
        let cfg = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .user_agent(USER_AGENT)
            .build();
        Self {
            cache_dir: cache_dir.as_ref().to_path_buf(),
            agent: cfg.into(),
            last_req: Mutex::new(None),
        }
    }

    /// Fetch (or load from immutable per-hour disk cache) a single hourly snapshot at `hour_ts`.
    pub fn fetch_hour(&self, hour_ts: u64) -> anyhow::Result<CxHourlySnapshot> {
        let aligned = align_cx_hour(hour_ts);
        let cache_path = self.cache_dir.join(format!("cx_poe2_{aligned}.json"));
        if let Ok(raw) = std::fs::read_to_string(&cache_path)
            && let Ok(snap) = CxHourlySnapshot::parse_json(aligned, &raw)
        {
            return Ok(snap);
        }

        // Enforce 1s spacing between live web.poecdn.com requests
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

        let url = format!("{GGG_CX_POE2_BASE}/{aligned}");
        let mut resp = self.agent.get(&url).call()?;
        let body = resp.body_mut().read_to_string()?;
        let snap = CxHourlySnapshot::parse_json(aligned, &body)?;
        let _ = std::fs::create_dir_all(&self.cache_dir);
        let _ = std::fs::write(&cache_path, &body);
        Ok(snap)
    }

    /// Fetch up to `max_hours` (`1..=6`) recent completed hourly snapshots ending at
    /// `align_cx_hour(now_epoch_secs) - 3600` and aggregate them into a [`CxDigest`].
    pub fn fetch_recent_digest(
        &self,
        league: &str,
        now_epoch_secs: u64,
        max_hours: usize,
    ) -> anyhow::Result<CxDigest> {
        let n = max_hours.clamp(1, CX_MAX_WINDOW_HOURS);
        let base_hour = align_cx_hour(now_epoch_secs).saturating_sub(3600);
        let mut snaps = Vec::with_capacity(n);
        for i in 0..n {
            let ts = base_hour.saturating_sub((i as u64) * 3600);
            if let Ok(snap) = self.fetch_hour(ts) {
                snaps.push(snap);
            }
        }
        if snaps.is_empty() {
            anyhow::bail!("Could not fetch any GGG hourly CX snapshots from {GGG_CX_POE2_BASE}");
        }
        Ok(CxDigest::from_snapshots(league, &snaps))
    }
}

fn normalize_cx_slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_dash = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch == '\'' || ch == '’' {
            // drop apostrophes ("hinekora's-lock" -> "hinekoras-lock")
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    if out.ends_with('-') {
        out.pop();
    }
    out
}

fn builtin_cx_slug_name(slug: &str) -> Option<&'static str> {
    match slug {
        "divine" => Some("Divine Orb"),
        "exalted" => Some("Exalted Orb"),
        "chaos" => Some("Chaos Orb"),
        "annul" => Some("Orb of Annulment"),
        "mirror" => Some("Mirror of Kalandra"),
        "regal" => Some("Regal Orb"),
        "alch" | "alchemy" => Some("Orb of Alchemy"),
        "vaal" => Some("Vaal Orb"),
        "chance" => Some("Orb of Chance"),
        "transmute" => Some("Orb of Transmutation"),
        "aug" | "augment" => Some("Orb of Augmentation"),
        "greater-exalted-orb" => Some("Greater Exalted Orb"),
        "perfect-exalted-orb" => Some("Perfect Exalted Orb"),
        "greater-chaos-orb" => Some("Greater Chaos Orb"),
        "perfect-chaos-orb" => Some("Perfect Chaos Orb"),
        "fracturing-orb" => Some("Fracturing Orb"),
        _ => None,
    }
}

impl PriceBook {
    /// Cross-check this `poe.ninja`-derived [`PriceBook`] against a GGG Hourly Currency Exchange
    /// [`CxDigest`].
    ///
    /// - Populates `cx_divine`, `cx_volume_units`, and `thin_liquidity` on every matched entry.
    /// - When `poe.ninja` and GGG CX disagree by `>= 10x` ([`CX_OUTLIER_RATIO`]):
    ///   - Sets `price_outlier = true` on the [`Price`] entry.
    ///   - If GGG CX is liquid (`!cx.thin_liquidity` and `cx.total_units >= 10`) AND `poe.ninja`
    ///     spiked `>= 10x` relative to CX, replaces `price.divine` (and `exalted`/`chaos`) with
    ///     the verified CX price while preserving `price.ninja_divine = Some(original)` so
    ///     downstream consumers never trust a fat-finger spike!
    ///   - If GGG CX itself is thin (`cx.thin_liquidity`), preserves `poe.ninja`'s price while
    ///     flagging both `price_outlier = true` and `thin_liquidity = true`.
    pub fn apply_cx_guard(
        &mut self,
        digest: &CxDigest,
        extra_id_to_name: Option<&HashMap<String, String>>,
    ) -> CxGuardReport {
        // Build normalized-slug -> exact key in `self.by_name` lookup for fallback matching
        let mut slug_to_book_name: HashMap<String, String> =
            HashMap::with_capacity(self.by_name.len());
        for name in self.by_name.keys() {
            slug_to_book_name.insert(normalize_cx_slug(name), name.clone());
        }

        let ex_per_div = self.ex_per_div;
        let chaos_per_div = self.chaos_per_div;
        let mut report = CxGuardReport::default();

        for (cx_id, cx_item) in &digest.prices {
            if !cx_item.divine.is_finite() || cx_item.divine <= 0.0 {
                continue;
            }
            let cx_low = cx_id.to_ascii_lowercase();
            let resolved_name = extra_id_to_name
                .and_then(|m| m.get(&cx_low).or_else(|| m.get(cx_id)).cloned())
                .or_else(|| self.id_to_name.get(&cx_low).cloned())
                .or_else(|| builtin_cx_slug_name(&cx_low).map(str::to_string))
                .or_else(|| slug_to_book_name.get(&normalize_cx_slug(&cx_low)).cloned());

            let Some(book_name) = resolved_name else {
                continue;
            };
            let Some(price) = self.by_name.get_mut(&book_name) else {
                continue;
            };

            report.matched_items += 1;
            price.cx_divine = Some(cx_item.divine);
            price.cx_volume_units = Some(cx_item.total_units);
            price.thin_liquidity = cx_item.thin_liquidity;
            if cx_item.thin_liquidity {
                report.thin_liquidity_count += 1;
            }

            if price.divine > 0.0 && price.divine.is_finite() {
                let ratio = (price.divine / cx_item.divine).max(cx_item.divine / price.divine);
                if ratio >= CX_OUTLIER_RATIO {
                    let orig_ninja = price.divine;
                    price.price_outlier = true;
                    price.ninja_divine = Some(orig_ninja);
                    report.outlier_count += 1;

                    let replace_with_cx = !cx_item.thin_liquidity
                        && cx_item.total_units >= CX_MIN_WINDOW_UNITS
                        && cx_item.bottleneck_div >= 1.0;
                    if replace_with_cx {
                        price.divine = cx_item.divine;
                        if ex_per_div > 0.0 {
                            price.exalted = cx_item.divine * ex_per_div;
                        }
                        if chaos_per_div > 0.0 {
                            price.chaos = cx_item.divine * chaos_per_div;
                        }
                        report.overridden_with_cx += 1;
                    }

                    report.flagged_outliers.push(CxOutlierFlag {
                        name: book_name,
                        cx_id: cx_id.clone(),
                        ninja_divine: orig_ninja,
                        cx_divine: cx_item.divine,
                        ratio,
                        cx_thin_liquidity: cx_item.thin_liquidity,
                        replaced_with_cx: replace_with_cx,
                    });
                }
            }
        }

        report
    }
}

#[cfg(test)]
mod cx_digest_tests {
    use super::*;

    #[test]
    fn adaptive_window_expands_1_to_6h_until_10_units_and_flags_thin_liquidity() {
        // Hour 0 (newest): "omen-of-light" only has 4 units; Hours 1 & 2 add 4 + 5 = 13 units (>=10 at h=3).
        // "rare-shard" only gets 2 units across all 4 hours -> must flag `thin_liquidity = true`.
        let h0 = CxHourlySnapshot::parse_json(
            1_735_020_000,
            r#"{
                "next_change_id": 1735023600,
                "markets": [
                    {
                        "league": "Conquerors of Wraeclast",
                        "market_id": "divine|exalted",
                        "volume_traded": { "divine": 100, "exalted": 20000 }
                    },
                    {
                        "league": "Conquerors of Wraeclast",
                        "market_id": "divine|omen-of-light",
                        "volume_traded": { "divine": 40, "omen-of-light": 4 }
                    },
                    {
                        "league": "Conquerors of Wraeclast",
                        "market_id": "divine|rare-shard",
                        "volume_traded": { "divine": 6, "rare-shard": 2 }
                    }
                ]
            }"#,
        )
        .unwrap();

        let h1 = CxHourlySnapshot::parse_json(
            1_735_016_400,
            r#"{
                "markets": [
                    {
                        "league": "Conquerors of Wraeclast",
                        "market_id": "divine|omen-of-light",
                        "volume_traded": { "divine": 44, "omen-of-light": 4 }
                    }
                ]
            }"#,
        )
        .unwrap();

        let h2 = CxHourlySnapshot::parse_json(
            1_735_012_800,
            r#"{
                "markets": [
                    {
                        "league": "Conquerors of Wraeclast",
                        "market_id": "divine|omen-of-light",
                        "volume_traded": { "divine": 46, "omen-of-light": 5 }
                    }
                ]
            }"#,
        )
        .unwrap();

        // Hour 3 should NOT be pulled into omen-of-light because h=3 already hit 13 >= 10 units!
        let h3 = CxHourlySnapshot::parse_json(
            1_735_009_200,
            r#"{
                "markets": [
                    {
                        "league": "Conquerors of Wraeclast",
                        "market_id": "divine|omen-of-light",
                        "volume_traded": { "divine": 900, "omen-of-light": 10 }
                    }
                ]
            }"#,
        )
        .unwrap();

        let digest = CxDigest::from_snapshots("Conquerors of Wraeclast", &[h3, h0, h2, h1]);
        assert_eq!(digest.hours_loaded, 4);

        let ex = digest.prices.get("exalted").expect("exalted priced");
        assert_eq!(ex.window_hours, 1);
        assert!(!ex.thin_liquidity);
        assert!((ex.divine - 0.005).abs() < 1e-9);

        let light = digest.prices.get("omen-of-light").expect("omen-of-light priced");
        assert_eq!(light.window_hours, 3, "must stop expanding at 3h once >=10 units reached");
        assert_eq!(light.total_units, 13);
        assert!(!light.thin_liquidity);
        // (40 + 44 + 46) / (4 + 4 + 5) = 130 / 13 = 10.0 div (h3's 90d spike ignored!)
        assert!((light.divine - 10.0).abs() < 1e-6, "got {}", light.divine);

        let shard = digest.prices.get("rare-shard").expect("rare-shard priced");
        assert_eq!(shard.window_hours, 4);
        assert_eq!(shard.total_units, 2);
        assert!(shard.thin_liquidity, "<10 units over full window must flag thin_liquidity");
    }

    #[test]
    fn widest_volume_path_beats_thin_direct_divine_pair_spoof() {
        // Direct divine|chaos has a 1-unit spoof at 1.0d (volume share 1/2001 = 0.05% < 20%).
        // Wide path divine -> exalted (500 div) -> chaos (2000 chaos for 10000 ex = 50 div)
        // implies 1 chaos = 50 / 2000 = 0.025 div (40c/div).
        let snap = CxHourlySnapshot::parse_json(
            1_735_020_000,
            r#"{
                "markets": [
                    {
                        "league": "Conquerors of Wraeclast",
                        "market_id": "divine|exalted",
                        "volume_traded": { "divine": 500, "exalted": 100000 }
                    },
                    {
                        "league": "Conquerors of Wraeclast",
                        "market_id": "exalted|chaos",
                        "volume_traded": { "exalted": 10000, "chaos": 2000 }
                    },
                    {
                        "league": "Conquerors of Wraeclast",
                        "market_id": "divine|chaos",
                        "volume_traded": { "divine": 1, "chaos": 1 }
                    }
                ]
            }"#,
        )
        .unwrap();

        let digest = CxDigest::from_snapshots("Conquerors of Wraeclast", &[snap]);
        let chaos = digest.prices.get("chaos").expect("chaos priced");
        assert_eq!(chaos.path, vec!["divine", "exalted", "chaos"]);
        assert!(!chaos.thin_liquidity);
        assert!(
            (chaos.divine - 0.025).abs() < 1e-6,
            "widest path must yield 0.025d, got {}",
            chaos.divine
        );
        assert!((chaos.bottleneck_div - 50.0).abs() < 1e-6);
    }

    #[test]
    fn cross_source_guard_rejects_10x_manipulation_spikes_in_both_directions() {
        let snap = CxHourlySnapshot::parse_json(
            1_735_020_000,
            r#"{
                "markets": [
                    {
                        "league": "Conquerors of Wraeclast",
                        "market_id": "divine|exalted",
                        "volume_traded": { "divine": 300, "exalted": 60000 }
                    },
                    {
                        "league": "Conquerors of Wraeclast",
                        "market_id": "divine|omen-of-whittling",
                        "volume_traded": { "divine": 150, "omen-of-whittling": 50 }
                    },
                    {
                        "league": "Conquerors of Wraeclast",
                        "market_id": "divine|obscure-catalyst",
                        "volume_traded": { "divine": 40, "obscure-catalyst": 2 }
                    }
                ]
            }"#,
        )
        .unwrap();

        let digest = CxDigest::from_snapshots("Conquerors of Wraeclast", &[snap]);

        let mut book = PriceBook::new("Conquerors of Wraeclast");
        book.ex_per_div = 200.0;
        book.chaos_per_div = 25.0;
        // 1) Healthy match: Exalted Orb ~0.005d vs CX 0.005d (ratio 1.0x)
        book.by_name.insert(
            "Exalted Orb".into(),
            Price::simple(0.005, 1.0, 0.125, "Currency"),
        );
        // 2) poe.ninja fat-finger spike: Omen of Whittling at 45.0d vs liquid CX 3.0d (15x!)
        book.by_name.insert(
            "Omen of Whittling".into(),
            Price::simple(45.0, 9000.0, 1125.0, "Ritual"),
        );
        // 3) Thin CX manipulation spike: Obscure Catalyst at 0.5d on ninja vs thin CX 20.0d (40x, 2 units!)
        book.by_name.insert(
            "Obscure Catalyst".into(),
            Price::simple(0.5, 100.0, 12.5, "Breach"),
        );

        let guard = book.apply_cx_guard(&digest, None);
        assert_eq!(guard.matched_items, 3);
        assert_eq!(guard.outlier_count, 2);
        assert_eq!(guard.thin_liquidity_count, 1);
        assert_eq!(guard.overridden_with_cx, 1);

        let ex = book.find("Exalted Orb").unwrap();
        assert!(!ex.price_outlier);
        assert!(!ex.thin_liquidity);

        // Liquid CX must override the 15x poe.ninja fat-finger spike and preserve ninja_divine
        let whittle = book.find("Omen of Whittling").unwrap();
        assert!(whittle.price_outlier);
        assert!(!whittle.thin_liquidity);
        assert!((whittle.divine - 3.0).abs() < 1e-6);
        assert_eq!(whittle.ninja_divine, Some(45.0));
        assert_eq!(whittle.cx_divine, Some(3.0));
        assert_eq!(whittle.cx_volume_units, Some(50));

        // Thin CX spike must NOT override poe.ninja, and must flag BOTH price_outlier & thin_liquidity
        let cat = book.find("Obscure Catalyst").unwrap();
        assert!(cat.price_outlier);
        assert!(cat.thin_liquidity);
        assert!((cat.divine - 0.5).abs() < 1e-6);
        assert_eq!(cat.cx_divine, Some(20.0));
    }
}

#[cfg(test)]
mod rate_state_tests {
    use super::*;

    #[test]
    fn rate_bucket_respects_state_header_penalty_and_shared_ip_ceiling() {
        let mut b = RateBucket::default();
        b.update_from_header("5:10:60,15:60:300");
        // Shared IP already hit 4/5 (safe_max = 4) -> must pause >= 1s
        b.update_from_state_header("4:10:0,5:60:0");
        assert!(b.wait_needed() >= Duration::from_secs(1));

        // Active penalty of 30s -> must block at least 30s
        let mut b2 = RateBucket::default();
        b2.update_from_header("5:10:60");
        b2.update_from_state_header("5:10:30");
        assert!(b2.wait_needed() >= Duration::from_secs(30));

        // 60s fetch bucket reaching safe_max (15/16) -> must wait full 60s window, not clamp to 5s
        let mut b3 = RateBucket::default();
        b3.update_from_header("6:4:10,12:12:60,16:60:600");
        b3.update_from_state_header("1:4:0,5:12:0,15:60:0");
        assert!(b3.wait_needed() >= Duration::from_secs(60));
    }

    #[test]
    fn trade2_json_converts_to_canonical_poe2_item_text_and_parses() {
        let entry = serde_json::json!({
            "id": "abc123",
            "listing": {
                "stash": { "name": "WisdomCraft", "x": 4, "y": 2 },
                "price": { "amount": 999, "currency": "wisdom" }
            },
            "item": {
                "w": 2,
                "h": 2,
                "ilvl": 82,
                "frameType": 2,
                "rarity": "Rare",
                "name": "Ghoul Stride",
                "typeLine": "Sekhema Sandals",
                "baseType": "Sekhema Sandals",
                "corrupted": false,
                "fractured": true,
                "sockets": [{ "group": 0 }, { "group": 1 }],
                "properties": [
                    { "name": "Quality", "values": [["+20%", 1]] },
                    { "name": "[Energy Shield]", "values": [["245", 1]] }
                ],
                "implicitMods": ["+10 to [Intelligence]"],
                "runeMods": ["20% increased [Energy Shield]"],
                "fracturedMods": ["35% increased Movement Speed"],
                "desecratedMods": ["+42% to Fire [Resistance|Resistance]"],
                "craftedMods": ["+18 to Intelligence"],
                "explicitMods": ["+48 to maximum [Energy Shield]"],
                "extended": {
                    "category": "armour",
                    "subcategories": ["boots"]
                }
            }
        });

        let parsed_entry = parse_trade2_stash_entry(&entry).expect("parse stash entry");
        assert_eq!(parsed_entry.id, "abc123");
        assert_eq!(parsed_entry.tab, "WisdomCraft");
        assert_eq!((parsed_entry.x, parsed_entry.y, parsed_entry.w, parsed_entry.h), (4, 2, 2, 2));
        assert_eq!(parsed_entry.price_tag, "999 wisdom");
        assert_eq!(parsed_entry.ilvl, 82);

        let txt = &parsed_entry.item_text;
        assert!(txt.contains("Item Class: Boots"), "txt:\n{txt}");
        assert!(txt.contains("Rarity: Rare"), "txt:\n{txt}");
        assert!(txt.contains("Ghoul Stride\nSekhema Sandals"), "txt:\n{txt}");
        assert!(txt.contains("Quality: +20% (augmented)"), "txt:\n{txt}");
        assert!(txt.contains("Energy Shield: 245 (augmented)"), "txt:\n{txt}");
        assert!(txt.contains("Sockets: S S"), "txt:\n{txt}");
        assert!(txt.contains("Item Level: 82"), "txt:\n{txt}");
        assert!(txt.contains("+10 to Intelligence (implicit)"), "txt:\n{txt}");
        assert!(txt.contains("20% increased Energy Shield (rune)"), "txt:\n{txt}");
        assert!(txt.contains("35% increased Movement Speed (fractured)"), "txt:\n{txt}");
        assert!(txt.contains("+42% to Fire Resistance (desecrated)"), "txt:\n{txt}");
        assert!(txt.contains("+18 to Intelligence (crafted)"), "txt:\n{txt}");
        assert!(txt.contains("+48 to maximum Energy Shield"), "txt:\n{txt}");
        assert!(txt.contains("Fractured Item"), "txt:\n{txt}");

        // Round-trip through poe2-craft-solver parser to verify 100% compatibility
        let item = poe2_craft_solver::parse_poe2_item(txt, &poe2_craft_solver::Poe2Db::empty())
            .expect("solver parses Trade2 formatted text");
        assert_eq!(item.slot_key, "Boots (INT)");
        assert_eq!(item.ilvl, 82);
        assert_eq!(item.quality, 20);
        assert_eq!(item.sockets, 2);
        assert!(item.fractured_item);
        assert!(!item.corrupted);
    }

    #[test]
    fn trade2_magic_and_corrupted_items_preserve_type_line_and_flags() {
        let item_json = serde_json::json!({
            "ilvl": 81,
            "frameType": 1,
            "name": "",
            "typeLine": "Cheetah's Sekhema Sandals of the Fox",
            "baseType": "Sekhema Sandals",
            "corrupted": true,
            "explicitMods": ["30% increased Movement Speed", "+22 to Dexterity"],
            "extended": { "category": "armour", "subcategories": ["boots"] }
        });
        let txt = format_trade2_item_text(&item_json);
        assert!(txt.contains("Rarity: Magic"));
        assert!(txt.contains("Cheetah's Sekhema Sandals of the Fox"));
        assert!(txt.contains("Corrupted"));
    }

    #[test]
    fn parse_trade2_merchant_entry_extracts_indexed_price_and_item_text() {
        let entry = serde_json::json!({
            "id": "merch-01",
            "listing": {
                "indexed": "2026-12-18T10:15:30Z",
                "stash": { "name": "2+d", "x": 6, "y": 4 },
                "price": { "amount": 12, "currency": "divine" }
            },
            "item": {
                "w": 2,
                "h": 2,
                "ilvl": 82,
                "frameType": 2,
                "rarity": "Rare",
                "name": "Ghoul Road",
                "typeLine": "Sekhema Sandals",
                "baseType": "Sekhema Sandals",
                "explicitMods": ["35% increased Movement Speed", "+48 to maximum [Energy Shield]"],
                "extended": { "category": "armour", "subcategories": ["boots"] }
            }
        });

        let parsed = parse_trade2_merchant_entry(&entry).expect("parse merchant entry");
        assert_eq!(parsed.id, "merch-01");
        assert_eq!(parsed.tab, "2+d");
        assert_eq!((parsed.x, parsed.y, parsed.w, parsed.h), (6, 4, 2, 2));
        assert!((parsed.price_amount - 12.0).abs() < 1e-9);
        assert_eq!(parsed.price_currency, "divine");
        assert_eq!(parsed.price_tag, "12 divine");
        assert_eq!(parsed.indexed_utc, "2026-12-18T10:15:30Z");
        assert!(parsed.item_text.contains("Item Class: Boots"));
        assert!(parsed.item_text.contains("35% increased Movement Speed"));
    }

    #[test]
    fn merchant_search_query_uses_securable_and_price_bands() {
        let broad = build_merchant_search_query("TestExile#1234", None, "desc");
        assert_eq!(broad["query"]["status"]["option"], "securable");
        assert_eq!(
            broad["query"]["filters"]["trade_filters"]["filters"]["account"]["input"],
            "TestExile#1234"
        );
        assert!(broad["query"]["filters"]["trade_filters"]["filters"].get("price").is_none());
        assert_eq!(broad["sort"]["price"], "desc");

        let div_band = build_merchant_search_query("TestExile#1234", Some(("divine", 1)), "asc");
        assert_eq!(div_band["query"]["status"]["option"], "securable");
        assert_eq!(
            div_band["query"]["filters"]["trade_filters"]["filters"]["price"]["option"],
            "divine"
        );
        assert_eq!(
            div_band["query"]["filters"]["trade_filters"]["filters"]["price"]["min"],
            1
        );
        assert_eq!(div_band["sort"]["price"], "asc");
    }

    #[test]
    fn merchant_filter_excludes_wisdom_currency_case_insensitively() {
        let mk = |id: &str, cur: &str| TradeMerchantEntry {
            id: id.into(),
            tab: "Boots".into(),
            x: 0,
            y: 0,
            w: 2,
            h: 2,
            price_amount: 5.0,
            price_currency: cur.into(),
            price_tag: format!("5 {cur}"),
            indexed_utc: "2026-12-18T10:00:00Z".into(),
            name: "Item".into(),
            base_type: "Sekhema Sandals".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            item_text: String::new(),
        };
        let filtered = filter_merchant_entries(
            vec![mk("a", "divine"), mk("b", "Wisdom"), mk("c", "chaos")],
            Some("wisdom"),
        );
        let ids: Vec<&str> = filtered.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "c"]);
    }

    #[test]
    fn merchant_listing_id_cache_reuses_unchanged_ids_and_deduplicates_across_bands() {
        let mut cache = HashMap::new();
        cache.insert(
            "id-cached".to_string(),
            TradeMerchantEntry {
                id: "id-cached".into(),
                tab: "Boots".into(),
                x: 0,
                y: 0,
                w: 2,
                h: 2,
                price_amount: 8.0,
                price_currency: "divine".into(),
                price_tag: "8 divine".into(),
                indexed_utc: "2026-12-18T08:00:00Z".into(),
                name: "Cached Boot".into(),
                base_type: "Sekhema Sandals".into(),
                rarity: "Rare".into(),
                ilvl: 82,
                item_text: String::new(),
            },
        );

        let mut seen = std::collections::HashSet::new();
        let (hits1, missing1) =
            partition_cached_listing_ids(&["id-cached", "id-new-1"], &mut seen, &cache);
        assert_eq!(hits1.len(), 1);
        assert_eq!(hits1[0].id, "id-cached");
        assert_eq!(missing1, vec!["id-new-1".to_string()]);

        // Overlapping band returns id-cached and id-new-1 again plus id-new-2 -> only id-new-2 is missing
        let (hits2, missing2) = partition_cached_listing_ids(
            &["id-cached", "id-new-1", "id-new-2"],
            &mut seen,
            &cache,
        );
        assert!(hits2.is_empty());
        assert_eq!(missing2, vec!["id-new-2".to_string()]);
    }

    #[test]
    fn trade2_magic_items_serialize_object_and_string_mods_with_valid_item_class() {
        // 1-mod Magic item using PoE2 1.0 object-format explicitMods & no extended.category
        let magic_1mod = serde_json::json!({
            "frameType": 1,
            "rarity": "Magic",
            "name": "",
            "typeLine": "Grand Conjurer Mantle",
            "baseType": "Conjurer Mantle",
            "ilvl": 81,
            "properties": [
                { "name": "Body Armour", "values": [] },
                { "name": "Armour", "values": [["442", 1]] },
                { "name": "Energy Shield", "values": [["126", 1]] }
            ],
            "explicitMods": [
                {
                    "description": "+142 to Armour",
                    "domain": "explicit",
                    "hash": "stat.explicit.stat_1234"
                }
            ]
        });
        let txt1 = format_trade2_item_text(&magic_1mod);
        assert!(txt1.contains("Item Class: Body Armours"), "txt1:\n{txt1}");
        assert!(!txt1.contains("Item Class: Unknown"), "txt1:\n{txt1}");
        assert!(!txt1.contains("{'description':"), "txt1:\n{txt1}");
        assert!(txt1.contains("Rarity: Magic"), "txt1:\n{txt1}");
        assert!(txt1.contains("+142 to Armour"), "txt1:\n{txt1}");
        assert!(!poe2_merchant::is_corrupted_item_text(&txt1));

        // 2-mod Magic item with object-format explicitMods + implicitMods + enchantMods + runeMods
        let magic_2mod = serde_json::json!({
            "frameType": 1,
            "name": "",
            "typeLine": "Dauntless Noble Circlet of the Ice",
            "baseType": "Noble Circlet",
            "ilvl": 82,
            "properties": [
                { "name": "Helmet", "values": [] },
                { "name": "Energy Shield", "values": [["136", 1]] }
            ],
            "enchantMods": [
                { "description": "Allocates Profane Commander" }
            ],
            "implicitMods": [
                { "description": "+10 to maximum Energy Shield" }
            ],
            "explicitMods": [
                { "description": "74% increased Energy Shield", "domain": "explicit" },
                { "description": "+36% to Cold Resistance", "domain": "explicit" }
            ]
        });
        let txt2 = format_trade2_item_text(&magic_2mod);
        assert!(txt2.contains("Item Class: Helmets"), "txt2:\n{txt2}");
        assert!(txt2.contains("Rarity: Magic"), "txt2:\n{txt2}");
        assert!(txt2.contains("Allocates Profane Commander (enchant)"), "txt2:\n{txt2}");
        assert!(txt2.contains("+10 to maximum Energy Shield (implicit)"), "txt2:\n{txt2}");
        assert!(txt2.contains("74% increased Energy Shield"), "txt2:\n{txt2}");
        assert!(txt2.contains("+36% to Cold Resistance"), "txt2:\n{txt2}");
        assert!(!poe2_merchant::is_corrupted_item_text(&txt2));

        // Verify poe2-craft-solver parses the 2-mod Magic item cleanly with 2 explicit mods
        let parsed = poe2_craft_solver::parse_poe2_item(&txt2, &poe2_craft_solver::Poe2Db::empty())
            .expect("parse 2-mod magic helmet");
        assert_eq!(parsed.rarity, "Magic");
        assert_eq!(parsed.item_class, "Helmets");
        assert!(
            parsed.mods.len() >= 2,
            "expected >=2 parsed explicit mods, got {}: {:?}",
            parsed.mods.len(),
            parsed.mods
        );
    }

    #[test]
    fn agony_dome_trade2_json_preserves_domain_flags_mods_and_blocks_essence_of_hysteria() {
        let agony_dome = serde_json::json!({
            "ilvl": 82,
            "frameType": 2,
            "rarity": "Rare",
            "name": "Agony Dome",
            "typeLine": "Ancestral Tiara",
            "baseType": "Ancestral Tiara",
            "fractured": true,
            "corrupted": false,
            "identified": true,
            "duplicated": false,
            "sockets": [{ "group": 0 }],
            "properties": [
                { "name": "Quality", "values": [["+20%", 1]] },
                { "name": "Energy Shield", "values": [["412", 1]] }
            ],
            "explicitMods": [
                {
                    "description": "+2 to Level of all Minion Skills",
                    "domain": "fractured",
                    "flags": { "fractured": true },
                    "mods": [{ "name": "of the Necromancer", "tier": "S1" }]
                },
                {
                    "description": "95% increased Energy Shield",
                    "domain": "explicit",
                    "flags": {},
                    "mods": [{ "name": "Unassailable", "tier": "P1" }]
                },
                {
                    "description": "38% increased Energy Shield",
                    "domain": "explicit",
                    "flags": {},
                    "mods": [{ "name": "Seraphim's", "tier": "P2" }]
                },
                {
                    "description": "+24 to maximum Stun Threshold",
                    "domain": "explicit",
                    "flags": {},
                    "mods": [{ "name": "Seraphim's", "tier": "P2" }]
                },
                {
                    "description": "+25% to Chaos Resistance",
                    "domain": "desecrated",
                    "flags": { "desecrated": true },
                    "mods": [{ "name": "of the Abyss", "tier": "S1" }]
                },
                {
                    "description": "30% increased Effect of Socketed Augments",
                    "domain": "crafted",
                    "flags": { "crafted": true },
                    "mods": [{ "name": "of Hysteria", "tier": "S1" }]
                }
            ],
            "extended": { "category": "armour", "subcategories": ["helmet"] }
        });

        let txt = format_trade2_item_text(&agony_dome);
        assert!(
            txt.contains(r#"{ Fractured Suffix Modifier "of the Necromancer" (Tier: 1) }"#),
            "txt:\n{txt}"
        );
        assert!(
            txt.contains(r#"{ Desecrated Suffix Modifier "of the Abyss" (Tier: 1) }"#),
            "txt:\n{txt}"
        );
        assert!(
            txt.contains(r#"{ Crafted Suffix Modifier "of Hysteria" (Tier: 1) }"#),
            "txt:\n{txt}"
        );
        // Hybrid lines sharing ("Seraphim's", "P2") must be grouped under ONE header
        assert_eq!(
            txt.matches(r#"{ Prefix Modifier "Seraphim's" (Tier: 2) }"#).count(),
            1,
            "hybrid mod must emit exactly 1 header:\n{txt}"
        );
        assert!(txt.contains("Fractured Item"), "txt:\n{txt}");
        assert!(!txt.contains("Mirrored"));
        assert!(!txt.contains("Unidentified"));
        assert!(!poe2_merchant::is_corrupted_item_text(&txt));

        // Round-trip through solver: Essence of Hysteria (ACT_ESSENCE_RARE), Forgemarks, Bloodvials,
        // and Fracturing Orb must ALL be blocked!
        let pdb = poe2_craft_solver::Poe2Db::empty();
        let parsed = poe2_craft_solver::parse_poe2_item(&txt, &pdb).expect("parse Agony Dome");
        let (st, meta) = poe2_craft_solver::state_from_parsed(&parsed);
        assert!(meta.fractured_item);
        assert_ne!(st.flags_union() & poe2_craft_solver::state::FLG_FRAC, 0);
        assert_ne!(st.flags_union() & poe2_craft_solver::state::FLG_CRAFTED, 0);
        assert_ne!(st.flags_union() & poe2_craft_solver::state::FLG_DESEC, 0);

        let pr = poe2_craft_solver::SolverPrices::test_fixture()
            .with_price("Essence of Hysteria", 45.0)
            .with_price("Perfect Essence of Electricity", 15.0)
            .with_price("Omen of Dextral Crystallisation", 10.0)
            .with_price("Omen of Sinistral Crystallisation", 10.0);
        let mut acts = Vec::new();
        poe2_craft_solver::solver::legal_actions_with_pools(&st, &meta, &pr, None, &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == poe2_craft_solver::solver::ACT_ESSENCE_RARE),
            "Agony Dome already has a Crafted mod -> Essence of Hysteria / Perfect Essences must be BLOCKED"
        );
        assert!(
            !acts.iter().any(|a| matches!(
                a.kind,
                poe2_craft_solver::solver::ACT_HIDE_35
                    | poe2_craft_solver::solver::ACT_HIDE_50
                    | poe2_craft_solver::solver::ACT_HIDE_S_35
                    | poe2_craft_solver::solver::ACT_ELDRA
                    | poe2_craft_solver::solver::ACT_UPGRADE_FM
                    | poe2_craft_solver::solver::ACT_FRACTURE
            )),
            "Agony Dome is Fractured -> Forgemarks, Bloodvials & Fracturing Orb must be BLOCKED"
        );

        // Verify duplicated -> Mirrored and identified: false -> Unidentified footers
        let mirrored_unid = serde_json::json!({
            "ilvl": 82,
            "frameType": 2,
            "rarity": "Rare",
            "name": "Mirror Crown",
            "typeLine": "Ancestral Tiara",
            "baseType": "Ancestral Tiara",
            "duplicated": true,
            "identified": false,
            "extended": { "category": "armour", "subcategories": ["helmet"] }
        });
        let m_txt = format_trade2_item_text(&mirrored_unid);
        assert!(m_txt.contains("Mirrored"), "m_txt:\n{m_txt}");
        assert!(m_txt.contains("Unidentified"), "m_txt:\n{m_txt}");

        // Verify stale cached fractured text without any `(fractured)` or `{ Fractured` tag is flagged
        let stale_frac = "Item Class: Helmets\nRarity: Rare\nAgony Dome\nAncestral Tiara\n--------\nItem Level: 82\n--------\n+2 to Level of all Minion Skills\n--------\nFractured Item";
        assert!(poe2_merchant::is_corrupted_item_text(stale_frac));
    }

    #[test]
    fn buyout_search_query_builds_unfiltered_rarity_and_ilvl_pagination_queries() {
        let unfiltered = build_buyout_search_query("TestExile#1234", "wisdom", 999, None, None);
        assert_eq!(unfiltered["query"]["status"]["option"], "any");
        assert_eq!(
            unfiltered["query"]["filters"]["trade_filters"]["filters"]["account"]["input"],
            "TestExile#1234"
        );
        assert_eq!(
            unfiltered["query"]["filters"]["trade_filters"]["filters"]["price"]["option"],
            "wisdom"
        );
        assert_eq!(
            unfiltered["query"]["filters"]["trade_filters"]["filters"]["price"]["min"],
            999
        );
        assert_eq!(
            unfiltered["query"]["filters"]["trade_filters"]["filters"]["price"]["max"],
            999
        );
        assert!(unfiltered["query"]["filters"].get("type_filters").is_none());
        assert!(unfiltered["query"]["filters"].get("misc_filters").is_none());
        assert_eq!(unfiltered["sort"]["price"], "asc");

        let rare_only =
            build_buyout_search_query("TestExile#1234", "wisdom", 999, Some("rare"), None);
        assert_eq!(
            rare_only["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
            "rare"
        );
        assert!(rare_only["query"]["filters"].get("misc_filters").is_none());

        let rare_ilvl = build_buyout_search_query(
            "TestExile#1234",
            "wisdom",
            999,
            Some("rare"),
            Some((51, 100)),
        );
        assert_eq!(
            rare_ilvl["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"],
            "rare"
        );
        assert_eq!(
            rare_ilvl["query"]["filters"]["misc_filters"]["filters"]["ilvl"]["min"],
            51
        );
        assert_eq!(
            rare_ilvl["query"]["filters"]["misc_filters"]["filters"]["ilvl"]["max"],
            100
        );
    }

    #[test]
    fn split_ilvl_range_partitions_cleanly_and_terminates_at_singleton() {
        assert_eq!(split_ilvl_range(1, 100), Some(((1, 50), (51, 100))));
        assert_eq!(split_ilvl_range(80, 81), Some(((80, 80), (81, 81))));
        assert_eq!(split_ilvl_range(82, 82), None);
        assert_eq!(split_ilvl_range(90, 80), None);
    }

    #[test]
    fn group_contiguous_prices_sorts_dedups_and_merges_consecutive_runs() {
        assert_eq!(group_contiguous_prices(&[]), Vec::<(u32, u32)>::new());
        assert_eq!(group_contiguous_prices(&[999, 997, 998]), vec![(997, 999)]);
        assert_eq!(
            group_contiguous_prices(&[999, 997, 998, 998, 997]),
            vec![(997, 999)]
        );
        assert_eq!(
            group_contiguous_prices(&[10, 4, 1, 5, 3, 4]),
            vec![(1, 1), (3, 5), (10, 10)]
        );
        assert_eq!(group_contiguous_prices(&[42]), vec![(42, 42)]);
    }

    #[test]
    fn buyout_range_search_query_sets_min_and_max_price() {
        let q = build_buyout_range_search_query("TestExile#1234", "wisdom", 997, 999, None, None);
        assert_eq!(q["query"]["status"]["option"], "any");
        assert_eq!(
            q["query"]["filters"]["trade_filters"]["filters"]["account"]["input"],
            "TestExile#1234"
        );
        assert_eq!(
            q["query"]["filters"]["trade_filters"]["filters"]["price"]["option"],
            "wisdom"
        );
        assert_eq!(
            q["query"]["filters"]["trade_filters"]["filters"]["price"]["min"],
            997
        );
        assert_eq!(
            q["query"]["filters"]["trade_filters"]["filters"]["price"]["max"],
            999
        );
    }

    #[test]
    fn rate_bucket_preserves_300s_window_and_honors_account_headers() {
        // GGG's 300s search rule reaching safe_max (14/15) must wait ~300s, NOT clamp to 65s
        let mut b = RateBucket::default();
        b.update_from_header("5:10:60,15:60:120,30:300:600");
        b.update_from_state_header("1:10:0,2:60:0,29:300:0");
        assert!(
            b.wait_needed() >= Duration::from_secs(295),
            "expected >= 295s wait for 300s window, got {:?}",
            b.wait_needed()
        );

        // Account rate-limit headers must also trigger blocking without clobbering IP rules
        let mut b2 = RateBucket::default();
        b2.update_from_named_headers(
            Some("5:10:60,15:60:120"),
            Some("1:10:0,2:60:0"),
            true,
        );
        b2.update_from_named_headers(
            Some("10:60:120,20:300:600"),
            Some("1:60:0,19:300:0"),
            false,
        );
        assert!(
            b2.wait_needed() >= Duration::from_secs(295),
            "expected account 300s window to block >= 295s, got {:?}",
            b2.wait_needed()
        );

        // Fix 15: 50% headroom smoothing threshold triggers proactive pacing BEFORE hitting safe_max
        let mut b3 = RateBucket::default();
        b3.update_from_header("5:10:60,15:60:120,30:300:600");
        b3.update_from_state_header("1:10:0,8:60:0,15:300:0");
        assert!(
            b3.wait_needed() >= Duration::from_secs(3),
            "50% headroom on 60s/300s rules must apply smooth pacing >= 3s, got {:?}",
            b3.wait_needed()
        );
    }

    #[test]
    fn trade2_merged_mods_emit_all_affix_headers_without_duplicating_existing_hybrid() {
        // Case 1: 3P/3S Body Armour where hybrid `Seraphim's` merged BOTH its flat ES and %ES
        // into `Resplendent` and `Unfaltering`, so `Seraphim's` ONLY appears as `mods[1]`.
        let item = serde_json::json!({
            "explicitMods": [
                {
                    "description": "+118 to maximum Energy Shield",
                    "mods": [
                        {"name": "Resplendent", "tier": "P1"},
                        {"name": "Seraphim's", "tier": "P2"}
                    ]
                },
                {
                    "description": "125% increased Energy Shield",
                    "mods": [
                        {"name": "Unfaltering", "tier": "P1"},
                        {"name": "Seraphim's", "tier": "P2"}
                    ]
                },
                {
                    "description": "+43% to Fire Resistance",
                    "mods": [{"name": "of Tzteosh", "tier": "S1"}]
                },
                {
                    "description": "+44% to Cold Resistance",
                    "mods": [{"name": "of Haast", "tier": "S1"}]
                },
                {
                    "description": "+24% to Chaos Resistance",
                    "mods": [{"name": "of Bameth", "tier": "S1"}]
                }
            ]
        });
        let mut sections = Vec::new();
        append_explicit_mod_sections(&mut sections, &item);
        assert_eq!(sections.len(), 1);
        let text = sections[0].join("\n");
        let prefix_headers = text.matches("{ Prefix Modifier ").count();
        let suffix_headers = text.matches("{ Suffix Modifier ").count();
        assert_eq!(prefix_headers, 3, "must preserve all 3 prefixes:\n{text}");
        assert_eq!(suffix_headers, 3, "must preserve all 3 suffixes:\n{text}");
        assert_eq!(
            text.matches("Seraphim's").count(),
            1,
            "secondary merged mod must be emitted exactly once even if merged into 2 lines:\n{text}"
        );
        assert_eq!(
            text.matches("125% increased Energy Shield").count(),
            1,
            "must not duplicate numeric stat line:\n{text}"
        );

        // Case 2: Hybrid mod whose second line (`+35 to Stun Threshold`) IS present separately
        // must NOT be emitted twice.
        let item2 = serde_json::json!({
            "explicitMods": [
                {
                    "description": "125% increased Energy Shield",
                    "mods": [
                        {"name": "Unfaltering", "tier": "P1"},
                        {"name": "Djinn's", "tier": "P2"}
                    ]
                },
                {
                    "description": "+35 to Stun Threshold",
                    "mods": [{"name": "Djinn's", "tier": "P2"}]
                }
            ]
        });
        let mut sections2 = Vec::new();
        append_explicit_mod_sections(&mut sections2, &item2);
        let text2 = sections2[0].join("\n");
        assert_eq!(
            text2.matches("{ Prefix Modifier ").count(),
            2,
            "hybrid with separate line must remain 2 prefixes:\n{text2}"
        );
        assert_eq!(text2.matches("Djinn's").count(), 1);
    }

    #[test]
    fn behemoth_grip_trade2_json_preserves_m0_fractured_flags_and_blocks_horror() {
        // Real PoE2 1.0 Trade2 `/api/trade2/fetch` shape where `flags.fractured` lives ONLY inside
        // `mods[0].flags` (outer `flags` is empty and outer `domain` is `"explicit"`).
        let entry = serde_json::json!({
            "id": "behemoth-grip-test",
            "listing": {
                "price": { "type": "~price", "amount": 4, "currency": "divine" }
            },
            "item": {
                "ilvl": 82,
                "frameType": 2,
                "rarity": "Rare",
                "name": "Behemoth Grip",
                "typeLine": "Vaal Gloves",
                "baseType": "Vaal Gloves",
                "fractured": true,
                "corrupted": false,
                "identified": true,
                "sockets": [{ "group": 0 }, { "group": 1 }],
                "properties": [
                    { "name": "Quality", "values": [["+20%", 1]] },
                    { "name": "Energy Shield", "values": [["245", 1]] }
                ],
                "explicitMods": [
                    {
                        "description": "+48 to maximum Energy Shield",
                        "domain": "explicit",
                        "flags": {},
                        "mods": [{ "name": "Incandescent", "tier": "P1", "flags": {} }]
                    },
                    {
                        "description": "125% increased Energy Shield",
                        "domain": "explicit",
                        "flags": {},
                        "mods": [
                            { "name": "Unassailable", "tier": "P1", "flags": {} },
                            { "name": "Seraphim's", "tier": "P2", "flags": {} }
                        ]
                    },
                    {
                        "description": "+33% to Cold Resistance",
                        "domain": "explicit",
                        "flags": {},
                        "mods": [{ "name": "of the Walrus", "tier": "S2", "flags": { "fractured": true } }]
                    },
                    {
                        "description": "+34% to Lightning Resistance",
                        "domain": "explicit",
                        "flags": {},
                        "mods": [{ "name": "of the Tempest", "tier": "S2", "flags": { "fractured": true } }]
                    },
                    {
                        "description": "+25 to Intelligence",
                        "domain": "explicit",
                        "flags": {},
                        "mods": [{ "name": "of the Genius", "tier": "S2", "flags": { "fractured": true } }]
                    }
                ],
                "extended": { "category": "armour", "subcategories": ["gloves"] }
            }
        });

        let raw_txt = trade2_item_to_text(&entry["item"]);
        assert_eq!(
            raw_txt.matches("{ Fractured Suffix Modifier ").count(),
            3,
            "all 3 suffixes with mods[0].flags.fractured=true MUST emit Fractured Suffix headers:\n{raw_txt}"
        );
        assert!(raw_txt.contains("Fractured Item"), "raw_txt:\n{raw_txt}");

        let entry_txt = trade2_entry_to_item_text(&entry).expect("convert Trade2 entry");
        assert!(
            entry_txt.contains("Note: ~b/o 4 divine"),
            "listing.price must be preserved as buyout Note:\n{entry_txt}"
        );

        let pdb = poe2_craft_solver::Poe2Db::empty();
        let parsed = poe2_craft_solver::parse_poe2_item(&entry_txt, &pdb)
            .expect("parse Behemoth Grip from Trade2 entry");
        let frac_suffixes = parsed
            .mods
            .iter()
            .filter(|m| m.side == "suffix" && m.fractured)
            .count();
        assert_eq!(frac_suffixes, 3, "all 3 suffixes must parse as [F] Fractured");
        assert_eq!(parsed.note_buyout, Some((4.0, "divine".to_string())));

        let (st, meta) = poe2_craft_solver::state_from_parsed(&parsed);
        let pr = poe2_craft_solver::SolverPrices::test_fixture()
            .with_price("Essence of Horror", 6.0)
            .with_price("Omen of Dextral Crystallisation", 10.0)
            .with_price("Omen of Sinistral Crystallisation", 6.0);
        let mut acts = Vec::new();
        poe2_craft_solver::solver::legal_actions_with_pools(&st, &meta, &pr, None, &mut acts);
        assert!(
            !acts.iter().any(|a| a.kind == poe2_craft_solver::solver::ACT_ESSENCE_RARE),
            "3/3 fractured suffixes MUST block Essence of Horror and all Suffix Essences"
        );

        // Verify per-mod `mods[0].flags.fractured` does NOT bleed onto an unfractured merged `mods[1]`.
        let merged = serde_json::json!({
            "explicitMods": [
                {
                    "description": "125% increased Energy Shield",
                    "domain": "explicit",
                    "flags": {},
                    "mods": [
                        { "name": "Unassailable", "tier": "P1", "flags": { "fractured": true } },
                        { "name": "Seraphim's", "tier": "P2", "flags": {} }
                    ]
                }
            ]
        });
        let merged_txt = trade2_item_to_text(&merged);
        assert!(
            merged_txt.contains(r#"{ Fractured Prefix Modifier "Unassailable" (Tier: 1) }"#),
            "mods[0] must be fractured:\n{merged_txt}"
        );
        assert!(
            merged_txt.contains(r#"{ Prefix Modifier "Seraphim's" (Tier: 2) }"#),
            "mods[1] with empty flags must NOT inherit mods[0].flags.fractured:\n{merged_txt}"
        );
    }

    #[test]
    fn local_wait_exceeding_max_does_not_persist_phantom_cross_process_hit() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2_market_no_phantom_hit_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let rl_path = tmp.join("trade2_rate_limit.json");

        let client = TradeClient::with_rate_limit_path(&rl_path);
        {
            let mut st = client.state.lock().unwrap();
            st.search_limit.block_for(Duration::from_secs(120));
            st.fetch_limit.block_for(Duration::from_secs(120));
        }

        let err_search = client.post_search_with_backoff(
            &rl_path,
            "http://127.0.0.1:1/unused",
            &serde_json::json!({}),
            Duration::from_secs(5),
        );
        assert!(err_search.is_err());
        assert!(
            !rl_path.exists(),
            "post_search_with_backoff must bail before persisting a phantom search hit"
        );

        let err_fetch = client.get_fetch_with_backoff(
            &rl_path,
            "http://127.0.0.1:1/unused",
            Duration::from_secs(5),
        );
        assert!(err_fetch.is_err());
        assert!(
            !rl_path.exists(),
            "get_fetch_with_backoff must bail before persisting a phantom fetch hit"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn static_currencies_cooldown_skips_rehammering_on_failure_or_active_cooldown() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2_market_static_cd_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let rl_path = tmp.join("trade2_rate_limit.json");

        let client = TradeClient::with_rate_limit_path(&rl_path);
        assert!(client.should_attempt_static_currencies(&rl_path));

        // After recording a failed static fetch, subsequent checks are suppressed for cooldown
        client.note_static_currencies_failure(Duration::from_secs(120));
        assert!(
            !client.should_attempt_static_currencies(&rl_path),
            "failed static fetch must suppress immediate retries"
        );

        // Fresh client must also respect an active cross-process Trade2 cooldown
        poe2_merchant::record_pace(&rl_path, 60_000, Some(60));
        let client2 = TradeClient::with_rate_limit_path(&rl_path);
        assert!(
            !client2.should_attempt_static_currencies(&rl_path),
            "active Trade2 cooldown must prevent hitting /api/trade2/data/static"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn buyout_sorted_query_and_initial_ilvl_split_cover_50_item_cap() {
        let q_asc = build_buyout_range_search_query_sorted(
            "TestExile#1234",
            "wisdom",
            998,
            998,
            None,
            None,
            "indexed",
            "asc",
        );
        assert_eq!(q_asc["sort"]["indexed"], "asc");
        let q_desc = build_buyout_range_search_query_sorted(
            "TestExile#1234",
            "wisdom",
            998,
            998,
            None,
            None,
            "indexed",
            "desc",
        );
        assert_eq!(q_desc["sort"]["indexed"], "desc");

        // Disjoint 1..=79 and 80..=100 cover 1..=100 with zero gap and zero overlap
        let bands = initial_ilvl_split_ranges();
        assert_eq!(bands, [(1, 79), (80, 100)]);
        assert_eq!(bands[0].1 + 1, bands[1].0);
    }

    #[test]
    fn session_cookie_normalization_and_builder() {
        let client = TradeClient::new()
            .with_session_cookie(Some("  POESESSID=abc123def456; Path=/  ".into()));
        assert_eq!(
            client.current_session_cookie().as_deref(),
            Some("abc123def456")
        );
        client.set_session_cookie(Some("   ".into()));
        assert_eq!(client.current_session_cookie(), None);
        client.set_session_cookie(Some("rawtoken999".into()));
        assert_eq!(
            client.current_session_cookie().as_deref(),
            Some("rawtoken999")
        );
    }

    #[test]
    fn k51_auto_discover_wisdom_query_and_dynamic_price_splitting() {
        // 1. Open-ended auto-discovery query (`max_price = None`) sets `option: "wisdom", min: 1`
        //    and omits `max` so ALL wisdom-priced tabs (`995`, `997`, `998`, `999`, etc.) match.
        let q_all = build_buyout_all_search_query_sorted(
            "TestExile#1234",
            "wisdom",
            1,
            None,
            None,
            None,
            "price",
            "asc",
        );
        assert_eq!(q_all["query"]["status"]["option"], "any");
        let price_filter = &q_all["query"]["filters"]["trade_filters"]["filters"]["price"];
        assert_eq!(price_filter["option"], "wisdom");
        assert_eq!(price_filter["min"], 1);
        assert!(
            price_filter.get("max").is_none(),
            "auto-discover query must omit max price: {price_filter}"
        );
        assert_eq!(q_all["sort"]["price"], "asc");

        // Bounded sub-range query includes `max`.
        let q_gap = build_buyout_all_search_query_sorted(
            "TestExile#1234",
            "wisdom",
            996,
            Some(997),
            None,
            None,
            "price",
            "desc",
        );
        assert_eq!(
            q_gap["query"]["filters"]["trade_filters"]["filters"]["price"]["min"],
            996
        );
        assert_eq!(
            q_gap["query"]["filters"]["trade_filters"]["filters"]["price"]["max"],
            997
        );
        assert_eq!(q_gap["sort"]["price"], "desc");

        // 2. Price-tag integer extraction
        assert_eq!(extract_price_amount_from_tag("995 wisdom"), Some(995));
        assert_eq!(extract_price_amount_from_tag("~price 998 wisdom"), Some(998));
        assert_eq!(extract_price_amount_from_tag("no price"), None);

        // 3. Dynamic subrange splitting:
        //    (a) Single price overflow (e.g. 134 jewels at 995 wisdom) -> exact single-price bucket
        assert_eq!(
            plan_buyout_discovery_subranges(1, None, &[995, 995, 995]),
            vec![(995, Some(995))]
        );
        //    (b) Multi-tab discovery (`995`, `998`, `999`) -> exact prices + interior gap `(996, 997)`
        assert_eq!(
            plan_buyout_discovery_subranges(1, None, &[999, 995, 998, 995]),
            vec![
                (995, Some(995)),
                (996, Some(997)),
                (998, Some(998)),
                (999, Some(999)),
            ]
        );
        //    (c) Contiguous prices `[997, 998, 999]` -> exact single-price buckets, zero empty gaps
        assert_eq!(
            plan_buyout_discovery_subranges(997, Some(999), &[997, 998, 999]),
            vec![(997, Some(997)), (998, Some(998)), (999, Some(999))]
        );
        //    (d) Out-of-bounds prices filtered out cleanly
        assert_eq!(
            plan_buyout_discovery_subranges(996, Some(998), &[995, 996, 998, 999]),
            vec![(996, Some(996)), (997, Some(997)), (998, Some(998))]
        );
    }
}
