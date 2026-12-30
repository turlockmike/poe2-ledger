//! Calling Trade2 within its rate limits.

use super::*;

/// Apply unified cross-process search pacing (`trade2_rate_limit.json` + lockfile + sliding
/// windows) before a Trade2 `/api/trade2/search` call.
/// Returns `Ok(Some(stale_hit))` if we are in a `>5s` cooldown and a stale cached comp exists;
/// returns `Err(...)` if we are in a `>5s` cooldown with no stale fallback.
pub(super) fn check_cross_process_rate_limit(
    rl_path: &Path,
    cache_path: &Path,
    query_hash: &str,
) -> Result<Option<LiveCompsResult>> {
    match crate::rate_limit::wait_for_search_rate_limit_with_max(rl_path, 5_000) {
        Ok(_) => Ok(None),
        Err(err) => {
            if let Some(stale) = lookup_stale_cached_live_comps(cache_path, query_hash) {
                return Ok(Some(stale));
            }
            Err(err)
        }
    }
}

enum Trade2JsonOutcome {
    Json(serde_json::Value),
    Stale(Box<LiveCompsResult>),
}

/// Execute a Trade2 JSON request with unified cross-process header recording (persisting `+5s`
/// safety margin on any HTTP 429), 1 short `<= 5s` 429 retry, stale-cache fallback on prolonged
/// 429, and HTTP >= 400 error reporting.
fn trade2_json_with_retry<F>(
    label: &str,
    rl_path: &Path,
    cache_path: &Path,
    query_hash: &str,
    mut send: F,
) -> Result<Trade2JsonOutcome>
where
    F: FnMut() -> Result<ureq::http::Response<ureq::Body>>,
{
    let mut resp_opt = None;
    for attempt in 0..2u8 {
        let resp = send()?;
        let status = resp.status().as_u16();
        let (ra_opt, _pace_ms) = crate::rate_limit::record_response_headers(
            rl_path,
            resp.headers(),
            status == 429,
        );
        if status == 429 {
            let ra_secs = ra_opt.unwrap_or(60).max(1);
            if ra_secs <= 5 && attempt == 0 {
                std::thread::sleep(Duration::from_secs(
                    ra_secs + crate::rate_limit::RETRY_AFTER_SAFETY_MARGIN_SECS,
                ));
                continue;
            }
            if let Some(stale) = lookup_stale_cached_live_comps(cache_path, query_hash) {
                return Ok(Trade2JsonOutcome::Stale(Box::new(stale)));
            }
            bail!("HTTP 429 cooldown ({ra_secs}s remaining)");
        }
        resp_opt = Some(resp);
        break;
    }
    let mut resp = resp_opt.ok_or_else(|| anyhow::anyhow!("Trade2 {label} returned no response"))?;
    let status = resp.status().as_u16();
    if status >= 400 {
        let body = resp.body_mut().read_to_string().unwrap_or_default();
        bail!(
            "Trade2 {label} HTTP {status}: {}",
            body.chars().take(240).collect::<String>()
        );
    }
    let parsed: serde_json::Value = resp
        .body_mut()
        .read_json()
        .with_context(|| format!("invalid JSON from Trade2 {label}"))?;
    Ok(Trade2JsonOutcome::Json(parsed))
}

/// Drop extreme leading bait / price-fixer listings from an ascending price slice when at least
/// 4 listings remain. Pure statistical outlier trimming (zero hardcoded thresholds): drops leading
/// `p` while `remaining.len() >= 4 && p < median * 0.25 && p < next * 0.40`.
pub fn trim_bottom_price_outliers(sorted_prices: &[f64]) -> &[f64] {
    let mut slice = sorted_prices;
    while slice.len() >= 4 {
        let Some(&p) = slice.first() else {
            break;
        };
        let Some(&next) = slice.get(1) else {
            break;
        };
        let Some(median) = sorted_percentile(slice, 0.50) else {
            break;
        };
        if median > 0.0 && p < median * 0.25 && p < next * 0.40 {
            slice = &slice[1..];
        } else {
            break;
        }
    }
    slice
}

/// Defensively check whether a fetched Trade2 `item` violates a clean-item filter (`corrupted` or
/// `sanctified` listing returned when the query requested clean items).
pub(crate) fn should_skip_fetched_item(
    item: &serde_json::Value,
    skip_corrupted: bool,
    skip_sanctified: bool,
) -> bool {
    let item_corrupted = item
        .get("corrupted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let item_sanctified = item
        .get("sanctified")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    (skip_corrupted && item_corrupted) || (skip_sanctified && item_sanctified)
}

/// Execute a built Trade2 search + fetch query with 15-minute disk cache (`live_comps_cache.json`),
/// cross-process pacing (`trade2_rate_limit.json`), optional `POESESSID` auth (`45/305s` fetch
/// budget vs `14/305s` unauth), graceful stale fallback on HTTP 429, and durable JSONL auto-ingest.
#[allow(clippy::too_many_arguments)]
fn execute_trade2_comp_query(
    query_body: &serde_json::Value,
    query_hash: &str,
    filter_summary: Vec<String>,
    slot_key: &str,
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    no_cache: bool,
    poesessid: Option<&str>,
    relaxed: bool,
) -> Result<LiveCompsResult> {
    let t0 = Instant::now();
    let cache_path = live_comps_cache_path(league_dir);
    let rl_path = trade2_rate_limit_path(league_dir);
    let now_s = now_epoch_secs();

    let cookie_header: Option<String> = poesessid
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let sid = s.strip_prefix("POESESSID=").unwrap_or(s).trim();
            format!("POESESSID={sid}")
        });
    let authenticated = cookie_header.is_some();

    if !no_cache
        && let Some(hit) = lookup_cached_live_comps(
            &cache_path,
            query_hash,
            now_s,
            LIVE_COMPS_CACHE_TTL_SECS,
        )
    {
        return Ok(hit);
    }

    if let Some(stale) = check_cross_process_rate_limit(&rl_path, &cache_path, query_hash)? {
        return Ok(stale);
    }

    let eff_league = if league.trim().is_empty() {
        "Standard"
    } else {
        league.trim()
    };
    let league_enc = url_encode_segment(eff_league);
    let search_url = format!("https://www.pathofexile.com/api/trade2/search/poe2/{league_enc}");

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .build()
        .new_agent();

    let search_json = match trade2_json_with_retry(
        "search",
        &rl_path,
        &cache_path,
        query_hash,
        || {
            let mut req = agent
                .post(&search_url)
                .header("User-Agent", TRADE2_USER_AGENT)
                .header("Accept", "application/json");
            if let Some(ref c) = cookie_header {
                req = req.header("Cookie", c);
            }
            req.send_json(query_body)
                .context("Trade2 search POST failed")
        },
    )? {
        Trade2JsonOutcome::Json(v) => v,
        Trade2JsonOutcome::Stale(stale) => return Ok(*stale),
    };

    let search_id = search_json
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let total_matches = search_json
        .get("total")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let trade_url = if !search_id.is_empty() {
        format!("https://www.pathofexile.com/trade2/search/poe2/{league_enc}/{search_id}")
    } else {
        String::new()
    };

    let ids: Vec<String> = search_json
        .get("result")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .take(MAX_FETCH_LISTINGS)
                .collect()
        })
        .unwrap_or_default();

    let mut listings: Vec<LiveCompListing> = Vec::new();
    let mut ingested_records: Vec<IngestedLiveCompRecord> = Vec::new();
    let now_utc = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();

    if !ids.is_empty() && !search_id.is_empty() {
        // Strictly enforce rolling 305s /fetch budget (`<= 45` auth, `<= 14` unauth) & >= 2.5s pacing
        if let Err(err) = crate::rate_limit::wait_for_fetch_rate_limit_with_options(
            &rl_path,
            crate::rate_limit::FETCH_MIN_PACE_MS,
            5_000,
            authenticated,
            5_000,
        ) {
            if let Some(stale) = lookup_stale_cached_live_comps(&cache_path, query_hash) {
                return Ok(stale);
            }
            return Err(err);
        }
        let fetch_url = format!(
            "https://www.pathofexile.com/api/trade2/fetch/{}?query={search_id}&realm=poe2",
            ids.join(",")
        );
        let fetch_json = match trade2_json_with_retry(
            "fetch",
            &rl_path,
            &cache_path,
            query_hash,
            || {
                let mut req = agent
                    .get(&fetch_url)
                    .header("User-Agent", TRADE2_USER_AGENT)
                    .header("Accept", "application/json");
                if let Some(ref c) = cookie_header {
                    req = req.header("Cookie", c);
                }
                req.call().context("Trade2 fetch GET failed")
            },
        )? {
            Trade2JsonOutcome::Json(v) => v,
            Trade2JsonOutcome::Stale(stale) => return Ok(*stale),
        };

        let corrupted_opt = query_body
            .pointer("/query/filters/misc_filters/filters/corrupted/option")
            .and_then(|v| v.as_str());
        let sanctified_opt = query_body
            .pointer("/query/filters/misc_filters/filters/sanctified/option")
            .and_then(|v| v.as_str());
        let skip_corrupted = corrupted_opt.is_some_and(|s| s.eq_ignore_ascii_case("false"));
        let skip_sanctified = sanctified_opt.is_some_and(|s| s.eq_ignore_ascii_case("false"))
            || (skip_corrupted && !sanctified_opt.is_some_and(|s| s.eq_ignore_ascii_case("true")));

        if let Some(arr) = fetch_json.get("result").and_then(|v| v.as_array()) {
            for entry in arr {
                let Some(id) = entry.get("id").and_then(|v| v.as_str()) else {
                    continue;
                };
                let Some(item) = entry.get("item") else {
                    continue;
                };
                if should_skip_fetched_item(item, skip_corrupted, skip_sanctified) {
                    continue;
                }
                let Some(listing) = entry.get("listing") else {
                    continue;
                };
                let Some(price) = listing.get("price") else {
                    continue;
                };
                let Some(amount) = price.get("amount").and_then(|v| v.as_f64()) else {
                    continue;
                };
                let Some(currency) = price.get("currency").and_then(|v| v.as_str()) else {
                    continue;
                };
                if !amount.is_finite() || amount <= 0.0 {
                    continue;
                }
                let Some(raw_div) =
                    convert_price_to_div(amount, currency, chaos_per_div, ex_per_div)
                else {
                    continue;
                };
                let price_div = (raw_div * 10_000.0).round() * 0.0001;
                let name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let base_type = item
                    .get("baseType")
                    .or_else(|| item.get("typeLine"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let ilvl = item.get("ilvl").and_then(|v| v.as_u64()).unwrap_or(0) as u8;
                let indexed_utc = listing
                    .get("indexed")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();

                let key_stats = extract_listing_key_stats(item, ilvl);
                let (l_es, l_ev, l_ar, l_dps, l_sockets, l_quality, l_mods, l_implicits) =
                    extract_listing_parsed_fields(item);

                listings.push(LiveCompListing {
                    id: id.to_string(),
                    name,
                    base_type,
                    ilvl,
                    price_amount: amount,
                    price_currency: currency.to_string(),
                    price_div,
                    price_label: format_price_label(amount, currency),
                    indexed_utc,
                    key_stats,
                    es: l_es,
                    ev: l_ev,
                    ar: l_ar,
                    total_dps: l_dps,
                    sockets: l_sockets,
                    quality: l_quality,
                    mods: l_mods,
                    implicits: l_implicits,
                });

                ingested_records.push(IngestedLiveCompRecord {
                    schema_version: LIVE_COMPS_SCHEMA_VERSION,
                    ingested_at_utc: now_utc.clone(),
                    league: eff_league.to_string(),
                    slot_key: slot_key.to_string(),
                    query_hash: query_hash.to_string(),
                    id: id.to_string(),
                    price_amount: amount,
                    price_currency: currency.to_string(),
                    item: item.clone(),
                    listing: listing.clone(),
                });
            }
        }
    }

    let mut div_prices: Vec<f64> = listings
        .iter()
        .map(|l| l.price_div)
        .filter(|p| p.is_finite() && *p > 0.0)
        .collect();
    div_prices.sort_by(f64::total_cmp);
    let trimmed_prices = trim_bottom_price_outliers(&div_prices);
    let floor_div = trimmed_prices.first().copied();
    let q25_div = sorted_percentile(trimmed_prices, 0.25);
    let median_div = sorted_percentile(trimmed_prices, 0.50);
    let q75_div = sorted_percentile(trimmed_prices, 0.75);
    let median_age_hours = compute_median_age_hours(&listings, now_s);
    let reliability = compute_price_reliability(
        listings.len(),
        q25_div.unwrap_or(0.0),
        q75_div.unwrap_or(0.0),
        median_age_hours.unwrap_or(f64::INFINITY),
    );

    let ingested_path = live_comps_ingested_path(league_dir);
    let ingested_new = append_ingested_live_comps(&ingested_path, &ingested_records).unwrap_or(0);

    let result = LiveCompsResult {
        schema_version: LIVE_COMPS_SCHEMA_VERSION,
        league: eff_league.to_string(),
        slot_key: slot_key.to_string(),
        query_hash: query_hash.to_string(),
        search_id,
        trade_url,
        fetched_at_utc: now_utc,
        fetched_at_epoch_s: now_s,
        from_cache: false,
        stale: false,
        relaxed,
        elapsed_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() * 0.1,
        total_matches,
        comp_count: listings.len(),
        floor_div,
        q25_div,
        median_div,
        q75_div,
        median_age_hours,
        reliability,
        ingested_new,
        filter_summary,
        listings,
    };

    let _ = save_cached_live_comps_atomic(&cache_path, &result);
    Ok(result)
}

/// Fetch live Trade2 comps for `input` with 15-minute disk cache (`live_comps_cache.json`),
/// cross-process pacing (`trade2_rate_limit.json`), graceful stale fallback on HTTP 429,
/// and durable raw JSONL auto-ingest (`live_comps_ingested.jsonl`).
pub fn fetch_live_comps(
    input: &LiveCompQueryInput,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    no_cache: bool,
) -> Result<LiveCompsResult> {
    let built = build_live_comp_search_query(input);
    execute_trade2_comp_query(
        &built.query_body,
        &built.query_hash,
        built.filter_summary,
        &input.slot_key,
        &input.league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        no_cache,
        None,
        false,
    )
}

/// Fetch live Trade2 comps with 2-step auto-relaxation:
/// - **Step 1 (Tight):** Top 3-4 weighted mods at ~85% roll mins + exact base/sockets/quality
///   (optional `POESESSID` auth unlocking `45/305s` fetch budget).
/// - **Step 2 (Auto-Relaxed):** ONLY if Step 1 succeeds without HTTP 429 / stale fallback AND
///   returns `< 3` listings, drops the lowest-weight stat filter (keeping `>= 2`) and relaxes
///   continuous numeric minimums to ~70%, re-querying once and marking `relaxed = true`.
pub fn fetch_live_comps_auto(
    input: &LiveCompQueryInput,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    no_cache: bool,
    poesessid: Option<&str>,
) -> Result<LiveCompsResult> {
    fetch_live_comps_auto_with_model(
        input,
        None,
        None,
        league_dir,
        chaos_per_div,
        ex_per_div,
        no_cache,
        poesessid,
    )
}

/// Model-aware 2-step auto-relaxing live Trade2 comp fetcher using [`build_live_comp_query_with_model`]
/// so the dynamic PoE2 1.0 stat catalog ranks defences + value-driving modifiers by learned `|log_mult|`.
#[allow(clippy::too_many_arguments)]
pub fn fetch_live_comps_auto_with_model(
    input: &LiveCompQueryInput,
    model: Option<&crate::local_model::LocalFactorModel>,
    overrides: Option<&crate::local_model::ModelOverridesFile>,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    no_cache: bool,
    poesessid: Option<&str>,
) -> Result<LiveCompsResult> {
    let tight = build_live_comp_query_with_model(input, model, overrides, false);
    let step1 = execute_trade2_comp_query(
        &tight.query_body,
        &tight.query_hash,
        tight.filter_summary,
        &input.slot_key,
        &input.league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        no_cache,
        poesessid,
        false,
    )?;

    // Never fire Step 2 if Step 1 already found >= 3 comps or fell back to stale cache due to 429
    if step1.comp_count >= 3 || step1.stale {
        return Ok(step1);
    }

    let relaxed_q = build_live_comp_query_with_model(input, model, overrides, true);
    if relaxed_q.query_hash == tight.query_hash {
        return Ok(step1);
    }

    match execute_trade2_comp_query(
        &relaxed_q.query_body,
        &relaxed_q.query_hash,
        relaxed_q.filter_summary,
        &input.slot_key,
        &input.league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        no_cache,
        poesessid,
        true,
    ) {
        Ok(mut step2) => {
            step2.relaxed = true;
            if step2.comp_count > step1.comp_count {
                Ok(step2)
            } else {
                Ok(step1)
            }
        }
        // Gracefully keep Step 1 if Step 2 hits rate limit or transient error
        Err(_) => Ok(step1),
    }
}

/// Build the deterministic `(query_hash, query_body, unique_name)` tuple for a Unique item's
/// roll-filtered Trade2 comp query (used for both `<1ms` disk cache lookup and live fetches).
pub fn unique_high_roll_query_hash(
    item_text: &str,
    league: &str,
) -> Option<(String, serde_json::Value, String)> {
    let query_body = build_unique_high_roll_query(item_text)?;
    let name = query_body
        .get("query")
        .and_then(|q| q.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("Unique")
        .to_string();
    let eff_league = if league.trim().is_empty() {
        "Standard"
    } else {
        league.trim()
    };
    let canonical = serde_json::to_string(&query_body).unwrap_or_default();
    let hash = query_hash_hex(eff_league, &canonical);
    Some((hash, query_body, name))
}

/// Zero-network `<1ms` disk cache lookup for a Unique item's roll-filtered Trade2 comps.
pub fn lookup_cached_unique_high_roll_comps(
    item_text: &str,
    league: &str,
    league_dir: &Path,
) -> Option<LiveCompsResult> {
    let (hash, _, _) = unique_high_roll_query_hash(item_text, league)?;
    let cache_path = live_comps_cache_path(league_dir);
    lookup_cached_live_comps(
        &cache_path,
        &hash,
        now_epoch_secs(),
        LIVE_COMPS_CACHE_TTL_SECS,
    )
}

/// Fetch live roll-filtered Trade2 comps for a `Rarity: Unique` item (using `build_unique_high_roll_query`
/// with `>= 90%` explicit stat minimums on up to 4 top stats, optional `POESESSID` auth for
/// `45/305s` fetch budget, 15-minute disk cache, and `PriceReliability` grading).
pub fn fetch_unique_high_roll_comps(
    item_text: &str,
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    no_cache: bool,
    poesessid: Option<&str>,
) -> Result<LiveCompsResult> {
    let Some((hash, query_body, unique_name)) = unique_high_roll_query_hash(item_text, league)
    else {
        bail!("Item text is not a valid Rarity: Unique item for live roll-filtered Trade2 query");
    };
    let stat_count = query_body
        .pointer("/query/stats/0/filters")
        .and_then(|v| v.as_array())
        .map_or(0, Vec::len);
    let mut summary = vec![format!("unique:{unique_name}")];
    if stat_count > 0 {
        summary.push(format!("{stat_count} roll filter(s) >=90%"));
    } else {
        summary.push("exact unique floor".to_string());
    }
    execute_trade2_comp_query(
        &query_body,
        &hash,
        summary,
        "Unique",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        no_cache,
        poesessid,
        false,
    )
}

/// Linearly interpolated percentile over a non-empty sorted slice, rounded to 4 decimals.
pub(crate) fn sorted_percentile(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    if sorted.len() == 1 {
        return Some((sorted[0] * 10_000.0).round() * 0.0001);
    }
    let idx = p.clamp(0.0, 1.0) * ((sorted.len() - 1) as f64);
    let lo = idx.floor() as usize;
    let hi = idx.ceil() as usize;
    let frac = idx - (lo as f64);
    let v = sorted[lo] * (1.0 - frac) + sorted[hi] * frac;
    Some((v * 10_000.0).round() * 0.0001)
}

fn compute_median_age_hours(listings: &[LiveCompListing], now_epoch_s: u64) -> Option<f64> {
    let mut ages: Vec<f64> = listings
        .iter()
        .filter_map(|l| {
            let ts = chrono::DateTime::parse_from_rfc3339(l.indexed_utc.trim())
                .ok()?
                .timestamp();
            let diff_s = (now_epoch_s as i64).saturating_sub(ts).max(0) as f64;
            Some(diff_s / 3600.0)
        })
        .collect();
    if ages.is_empty() {
        return None;
    }
    ages.sort_by(f64::total_cmp);
    sorted_percentile(&ages, 0.50).map(|h| (h * 10.0).round() * 0.1)
}
