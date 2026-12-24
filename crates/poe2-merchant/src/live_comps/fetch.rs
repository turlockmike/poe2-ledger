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
    match crate::live_surface::rate_limit::wait_for_search_rate_limit_with_max(rl_path, 5_000) {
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
        let (ra_opt, _pace_ms) = crate::live_surface::rate_limit::record_response_headers(
            rl_path,
            resp.headers(),
            status == 429,
        );
        if status == 429 {
            let ra_secs = ra_opt.unwrap_or(60).max(1);
            if ra_secs <= 5 && attempt == 0 {
                std::thread::sleep(Duration::from_secs(
                    ra_secs + crate::live_surface::rate_limit::RETRY_AFTER_SAFETY_MARGIN_SECS,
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
    let mut resp = resp_opt.expect("trade2 response set");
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
    let t0 = Instant::now();
    let built = build_live_comp_search_query(input);
    let cache_path = live_comps_cache_path(league_dir);
    let rl_path = trade2_rate_limit_path(league_dir);
    let now_s = now_epoch_secs();

    if !no_cache
        && let Some(hit) = lookup_cached_live_comps(
            &cache_path,
            &built.query_hash,
            now_s,
            LIVE_COMPS_CACHE_TTL_SECS,
        )
    {
        return Ok(hit);
    }

    if let Some(stale) = check_cross_process_rate_limit(&rl_path, &cache_path, &built.query_hash)? {
        return Ok(stale);
    }

    let league = if input.league.trim().is_empty() {
        "Standard"
    } else {
        input.league.trim()
    };
    let league_enc = url_encode_segment(league);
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
        &built.query_hash,
        || {
            agent
                .post(&search_url)
                .header("User-Agent", TRADE2_USER_AGENT)
                .header("Accept", "application/json")
                .send_json(&built.query_body)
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
        // Strictly enforce rolling 305s unauth /fetch budget & >= 2.5s pacing before calling Trade2 /fetch
        if let Err(err) = crate::live_surface::rate_limit::wait_for_fetch_rate_limit_with_max(
            &rl_path,
            crate::live_surface::rate_limit::FETCH_MIN_PACE_MS,
            5_000,
        ) {
            if let Some(stale) = lookup_stale_cached_live_comps(&cache_path, &built.query_hash) {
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
            &built.query_hash,
            || {
                agent
                    .get(&fetch_url)
                    .header("User-Agent", TRADE2_USER_AGENT)
                    .header("Accept", "application/json")
                    .call()
                    .context("Trade2 fetch GET failed")
            },
        )? {
            Trade2JsonOutcome::Json(v) => v,
            Trade2JsonOutcome::Stale(stale) => return Ok(*stale),
        };

        if let Some(arr) = fetch_json.get("result").and_then(|v| v.as_array()) {
            for entry in arr {
                let Some(id) = entry.get("id").and_then(|v| v.as_str()) else {
                    continue;
                };
                let Some(item) = entry.get("item") else {
                    continue;
                };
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
                let price_div = (convert_price_to_div(amount, currency, chaos_per_div, ex_per_div)
                    * 10_000.0)
                    .round()
                    * 0.0001;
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
                });

                ingested_records.push(IngestedLiveCompRecord {
                    schema_version: LIVE_COMPS_SCHEMA_VERSION,
                    ingested_at_utc: now_utc.clone(),
                    league: league.to_string(),
                    slot_key: input.slot_key.clone(),
                    query_hash: built.query_hash.clone(),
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
    let floor_div = div_prices.first().copied();
    let median_div = if div_prices.is_empty() {
        None
    } else {
        let mid = div_prices.len() / 2;
        let m = if div_prices.len() % 2 == 1 {
            div_prices[mid]
        } else {
            0.5 * (div_prices[mid - 1] + div_prices[mid])
        };
        Some((m * 10_000.0).round() * 0.0001)
    };

    let ingested_path = live_comps_ingested_path(league_dir);
    let ingested_new = append_ingested_live_comps(&ingested_path, &ingested_records).unwrap_or(0);

    let result = LiveCompsResult {
        schema_version: LIVE_COMPS_SCHEMA_VERSION,
        league: league.to_string(),
        slot_key: input.slot_key.clone(),
        query_hash: built.query_hash,
        search_id,
        trade_url,
        fetched_at_utc: now_utc,
        fetched_at_epoch_s: now_s,
        from_cache: false,
        stale: false,
        elapsed_ms: (t0.elapsed().as_secs_f64() * 10000.0).round() * 0.1,
        total_matches,
        comp_count: listings.len(),
        floor_div,
        median_div,
        ingested_new,
        filter_summary: built.filter_summary,
        listings,
    };

    let _ = save_cached_live_comps_atomic(&cache_path, &result);
    Ok(result)
}
