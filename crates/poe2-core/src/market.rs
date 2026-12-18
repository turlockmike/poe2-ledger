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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub divine: f64,
    pub exalted: f64,
    pub chaos: f64,
    pub listings: Option<u32>,
    pub category: String,
}

impl Price {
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
                },
            );
        }
        Ok(added)
    }
}

fn extract_rates(v: &serde_json::Value) -> (f64, f64, f64) {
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
            let mut guard = self.last_req.lock().unwrap();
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

    pub fn update_from_header(&mut self, header: &str) {
        let mut parsed = Vec::new();
        for part in header.split(',') {
            let cols: Vec<&str> = part.trim().split(':').collect();
            if cols.len() >= 2
                && let (Ok(max), Ok(secs)) = (cols[0].parse::<usize>(), cols[1].parse::<u64>())
            {
                parsed.push((max.saturating_sub(1).max(1), Duration::from_secs(secs)));
            }
        }
        if !parsed.is_empty() {
            self.rules = parsed;
        }
    }

    /// Incorporate GGG's `x-rate-limit-ip-state` (`cur:secs:penalty,...`) header so shared IP
    /// usage (browser / Studio) paces cleanly before hitting 429.
    pub fn update_from_state_header(&mut self, state_header: &str) {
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
                } else if let Some(&(safe_max, _)) = self.rules.get(idx)
                    && cur >= safe_max
                {
                    // Another client on this IP consumed the bucket; pause briefly before next hit.
                    self.block_until(now + Duration::from_secs(secs.clamp(1, 5)));
                }
            }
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

pub struct TradeClient {
    agent: ureq::Agent,
    state: Mutex<TradeState>,
}

#[derive(Default)]
struct TradeState {
    search_limit: RateBucket,
    fetch_limit: RateBucket,
    failures: u32,
    circuit_until: Option<Instant>,
    static_currencies: HashMap<String, String>,
    cache: HashMap<String, (Instant, TradeQuote)>,
}

impl TradeClient {
    const BASE: &'static str = "https://www.pathofexile.com";
    const MAX_WAIT: Duration = Duration::from_secs(12);
    const CACHE_TTL: Duration = Duration::from_secs(600);

    pub fn new() -> Self {
        let cfg = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(USER_AGENT)
            .http_status_as_error(false)
            .build();
        Self {
            agent: cfg.into(),
            state: Mutex::new(TradeState::default()),
        }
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
            let st = self.state.lock().unwrap();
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

        self.ensure_static_currencies();

        // Wait on search rate bucket
        let wait = self.state.lock().unwrap().search_limit.wait_needed();
        if wait > Self::MAX_WAIT {
            anyhow::bail!("trade rate limit wait {:?} exceeds max", wait);
        }
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }

        let search_url = format!(
            "{}/api/trade2/search/poe2/{}",
            Self::BASE,
            url_encode(league)
        );
        self.state.lock().unwrap().search_limit.record_hit();
        let mut sresp = match self
            .agent
            .post(&search_url)
            .header("Accept", "application/json")
            .send_json(query_body)
        {
            Ok(r) => r,
            Err(e) => {
                self.trip_failure();
                return Err(e.into());
            }
        };
        {
            let mut st = self.state.lock().unwrap();
            if let Some(hdr) = sresp
                .headers()
                .get("x-rate-limit-ip")
                .and_then(|v| v.to_str().ok())
            {
                st.search_limit.update_from_header(hdr);
            }
            if let Some(shdr) = sresp
                .headers()
                .get("x-rate-limit-ip-state")
                .and_then(|v| v.to_str().ok())
            {
                st.search_limit.update_from_state_header(shdr);
            }
        }
        let s_status = sresp.status().as_u16();
        if s_status == 429 {
            let retry_s = parse_retry_after_secs(
                sresp.headers().get("retry-after").and_then(|v| v.to_str().ok()),
            )
            .unwrap_or(60);
            self.state
                .lock()
                .unwrap()
                .search_limit
                .block_for(Duration::from_secs(retry_s));
            anyhow::bail!("trade search rate limited (429), retry after {retry_s}s");
        }
        if !(200..300).contains(&s_status) {
            self.trip_failure();
            anyhow::bail!("trade search HTTP {s_status}");
        }
        let sjson: serde_json::Value = sresp.body_mut().read_json()?;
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

        // Wait on fetch rate bucket
        let fwait = self.state.lock().unwrap().fetch_limit.wait_needed();
        if fwait > Self::MAX_WAIT {
            anyhow::bail!("trade fetch rate limit wait {:?} exceeds max", fwait);
        }
        if !fwait.is_zero() {
            std::thread::sleep(fwait);
        }

        let fetch_url = format!(
            "{}/api/trade2/fetch/{}?query={qid}&realm=poe2",
            Self::BASE,
            ids.join(",")
        );
        self.state.lock().unwrap().fetch_limit.record_hit();
        let mut fresp = match self
            .agent
            .get(&fetch_url)
            .header("Accept", "application/json")
            .call()
        {
            Ok(r) => r,
            Err(e) => {
                self.trip_failure();
                return Err(e.into());
            }
        };
        {
            let mut st = self.state.lock().unwrap();
            if let Some(hdr) = fresp
                .headers()
                .get("x-rate-limit-ip")
                .and_then(|v| v.to_str().ok())
            {
                st.fetch_limit.update_from_header(hdr);
            }
            if let Some(shdr) = fresp
                .headers()
                .get("x-rate-limit-ip-state")
                .and_then(|v| v.to_str().ok())
            {
                st.fetch_limit.update_from_state_header(shdr);
            }
        }
        let f_status = fresp.status().as_u16();
        if f_status == 429 {
            let retry_s = parse_retry_after_secs(
                fresp.headers().get("retry-after").and_then(|v| v.to_str().ok()),
            )
            .unwrap_or(60);
            self.state
                .lock()
                .unwrap()
                .fetch_limit
                .block_for(Duration::from_secs(retry_s));
            anyhow::bail!("trade fetch rate limited (429), retry after {retry_s}s");
        }
        if !(200..300).contains(&f_status) {
            self.trip_failure();
            anyhow::bail!("trade fetch HTTP {f_status}");
        }
        let fjson: serde_json::Value = fresp.body_mut().read_json()?;
        let static_map = self.state.lock().unwrap().static_currencies.clone();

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
        let mut st = self.state.lock().unwrap();
        st.failures = 0;
        st.circuit_until = None;
        if !st.static_currencies.is_empty() {
            st.cache.insert(cache_key, (Instant::now(), quote.clone()));
        }
        Ok(Some(quote))
    }

    fn ensure_static_currencies(&self) {
        if !self.state.lock().unwrap().static_currencies.is_empty() {
            return;
        }
        let url = format!("{}/api/trade2/data/static", Self::BASE);
        if let Ok(mut resp) = self.agent.get(&url).header("Accept", "application/json").call()
            && resp.status().as_u16() == 200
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
            self.state.lock().unwrap().static_currencies = map;
        }
    }

    fn trip_failure(&self) {
        let mut st = self.state.lock().unwrap();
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

fn parse_retry_after_secs(header: Option<&str>) -> Option<u64> {
    header
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&s| s > 0)
}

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
    Err(last_err.unwrap().into())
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
    }
}
