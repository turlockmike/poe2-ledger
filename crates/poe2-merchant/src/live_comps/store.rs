//! The on-disk cache, the saved listings and price labels.

use super::*;

fn lookup_cached_entry(
    cache_path: &Path,
    query_hash: &str,
    ttl_check: Option<(u64, u64)>,
) -> Option<LiveCompsResult> {
    let raw = fs::read_to_string(cache_path).ok()?;
    let cache: LiveCompsCacheFile = serde_json::from_str(&raw).ok()?;
    let entry = cache.entries.get(query_hash)?;
    if let Some((now_epoch_s, ttl_secs)) = ttl_check
        && now_epoch_s.saturating_sub(entry.fetched_at_epoch_s) > ttl_secs
    {
        return None;
    }
    let mut hit = entry.clone();
    hit.from_cache = true;
    hit.stale = ttl_check.is_none();
    hit.elapsed_ms = 0.0;
    hit.ingested_new = 0;
    Some(hit)
}

/// Look up a cached [`LiveCompsResult`] by `query_hash` if within `ttl_secs`.
/// Returns `None` on miss, stale TTL, or missing/corrupt cache file.
pub fn lookup_cached_live_comps(
    cache_path: &Path,
    query_hash: &str,
    now_epoch_s: u64,
    ttl_secs: u64,
) -> Option<LiveCompsResult> {
    lookup_cached_entry(cache_path, query_hash, Some((now_epoch_s, ttl_secs)))
}

/// Look up any cached [`LiveCompsResult`] by `query_hash` regardless of TTL expiry (for graceful
/// stale fallback when GGG Trade2 returns HTTP 429).
pub fn lookup_stale_cached_live_comps(cache_path: &Path, query_hash: &str) -> Option<LiveCompsResult> {
    lookup_cached_entry(cache_path, query_hash, None)
}

/// Load cross-process Trade2 rate-limit state from `trade2_rate_limit.json`.
pub fn load_trade2_rate_limit(path: &Path) -> Trade2RateLimitState {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// Atomically persist cross-process Trade2 rate-limit state to `trade2_rate_limit.json`.
pub fn save_trade2_rate_limit(path: &Path, state: &Trade2RateLimitState) {
    if let Ok(bytes) = serde_json::to_vec(state) {
        let _ = atomic_write_bytes(path, &bytes);
    }
}

/// Atomically save/update a [`LiveCompsResult`] entry in `live_comps_cache.json`.
pub fn save_cached_live_comps_atomic(
    cache_path: &Path,
    result: &LiveCompsResult,
) -> Result<()> {
    let mut cache: LiveCompsCacheFile = fs::read_to_string(cache_path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| LiveCompsCacheFile {
            schema_version: LIVE_COMPS_SCHEMA_VERSION,
            entries: HashMap::new(),
        });
    cache.schema_version = LIVE_COMPS_SCHEMA_VERSION;
    cache.entries.insert(result.query_hash.clone(), result.clone());

    // Prune oldest entries if cache grows beyond MAX_CACHE_ENTRIES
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

    let bytes = serde_json::to_vec_pretty(&cache).context("serialize live_comps_cache.json")?;
    atomic_write_bytes(cache_path, &bytes)
}

/// Append raw GGG Trade2 comp records to `live_comps_ingested.jsonl`, skipping any listing `id`
/// already present in the file. Returns the number of newly appended records.
pub fn append_ingested_live_comps(
    jsonl_path: &Path,
    records: &[IngestedLiveCompRecord],
) -> Result<usize> {
    if records.is_empty() {
        return Ok(0);
    }
    let mut seen_ids: HashSet<String> = HashSet::new();
    if let Ok(file) = fs::File::open(jsonl_path) {
        let reader = BufReader::new(file);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed)
                && let Some(id) = v.get("id").and_then(|x| x.as_str())
            {
                seen_ids.insert(id.to_string());
            }
        }
    }

    let mut to_write: Vec<String> = Vec::new();
    for rec in records {
        if rec.id.is_empty() || !seen_ids.insert(rec.id.clone()) {
            continue;
        }
        let line = serde_json::to_string(rec).context("serialize IngestedLiveCompRecord")?;
        to_write.push(line);
    }
    if to_write.is_empty() {
        return Ok(0);
    }

    if let Some(parent) = jsonl_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("create dir {}", parent.display()))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(jsonl_path)
        .with_context(|| format!("open {}", jsonl_path.display()))?;
    for line in &to_write {
        writeln!(file, "{line}")?;
    }
    file.flush()?;
    Ok(to_write.len())
}

pub(crate) fn convert_price_to_div(amount: f64, currency: &str, cpd: f64, epd: f64) -> f64 {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 { cpd } else { 22.5 };
    let eff_epd = if epd.is_finite() && epd > 0.0 { epd } else { 250.0 };
    match currency.trim().to_ascii_lowercase().as_str() {
        "divine" | "div" | "d" => amount,
        "chaos" | "c" => amount / eff_cpd,
        "exalted" | "ex" | "exalt" => amount / eff_epd,
        "mirror" => amount * 1000.0,
        "alch" | "alchemy" | "vaal" | "regal" | "augment" | "transmute" => amount / (eff_epd * 4.0),
        _ => amount / eff_epd,
    }
}

pub(crate) fn format_price_label(amount: f64, currency: &str) -> String {
    let cur_low = currency.trim().to_ascii_lowercase();
    let short_cur = match cur_low.as_str() {
        "divine" | "div" | "d" => "d",
        "chaos" | "c" => "c",
        "exalted" | "ex" => "ex",
        other => other,
    };
    if (amount - amount.round()).abs() < 1e-6 {
        format!("{}{}", amount.round() as i64, short_cur)
    } else {
        format!("{amount:.1}{short_cur}")
    }
}

pub(crate) fn url_encode_segment(s: &str) -> String {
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
