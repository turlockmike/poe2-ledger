//! Live Trade2 Slot Surface (`live_surface_<slot>.json`) and `< 5µs` [`LiveSurfaceValuator`].
//!
//! Fetches a compact set of stratified live Trade2 queries (`status: securable`, `sort: price asc`,
//! `<= 4` stat filters, unified lockfile `trade2_rate_limit.lock` + `trade2_rate_limit.json` pacing,
//! resumable 65s warming, obsolete tag pruning, 4h TTL) and builds an in-memory, outlier-resistant
//! valuator implementing [`poe2_craft_solver::LeafValuator`].
//!
//! Zero hardcoded prices: all valuations derive from real fetched Trade2 listings normalized to
//! exact `Q20 + sockets × Greater Iron Rune` projected ES/AR/DPS.

#![forbid(unsafe_code)]

pub mod parse;
pub mod queries;
pub mod rate_limit;
pub mod slot_eval;
pub mod types;

#[cfg(test)]
mod tests;

pub use parse::parse_trade2_surface_entry;
pub use queries::{
    SUPPORTED_SURFACE_SLOTS, active_spec_tags, is_live_surface_supported,
    prune_obsolete_surface_tags,
};
pub use rate_limit::{
    FETCH_MIN_PACE_MS, INTERACTIVE_RATE_LIMIT_MAX_WAIT_MS, LONG_COOLDOWN_THRESHOLD_SECS,
    MAX_RETRYABLE_429_SECS, RATE_LIMIT_LOCK_STALE_SECS, RETRY_AFTER_SAFETY_MARGIN_SECS,
    SEARCH_LONG_MAX_HITS, SEARCH_LONG_WINDOW_MS, SEARCH_MID_MAX_HITS, SEARCH_MID_WINDOW_MS,
    SEARCH_MIN_PACE_MS, SEARCH_SHORT_MAX_HITS, SEARCH_SHORT_WINDOW_MS, Trade2RateLimitLock,
    UNAUTH_FETCH_MAX_PER_WINDOW, UNAUTH_FETCH_SOFT_PACE_MS, UNAUTH_FETCH_SOFT_THRESHOLD,
    UNAUTH_FETCH_WINDOW_MS, WARM_FETCH_MIN_PACE_MS, WARM_SEARCH_MIN_PACE_MS,
    WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS, format_cooldown_duration, parse_rate_limit_header_pairs,
    parse_rate_limit_headers, plan_search_slot_at, rate_limit_lock_path, record_pace,
    record_response_headers, remaining_cooldown_secs, wait_for_fetch_rate_limit_with_max,
    wait_for_rate_limit, wait_for_rate_limit_with_max, wait_for_search_rate_limit_with_max,
};
pub use slot_eval::LiveSurfaceValuator;
pub use types::{
    LIVE_SURFACE_SCHEMA_VERSION, LIVE_SURFACE_STALE_WARN_SECS, LIVE_SURFACE_TTL_SECS,
    LiveSlotSurface, SLOT_TWO_HAND_SWORD, StratumSummary, SurfaceCompMatch, SurfaceEntry,
    SurfaceEstimate, SurfaceListing, SurfaceQueryMeta, WarmReport, listing_age_weight,
    parse_iso8601_utc_secs,
};

use crate::paths::{live_surface_path, trade2_rate_limit_path};
use crate::sheet::atomic_write_bytes;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use poe2_craft_solver::state::{
    SLOT_BODY, SLOT_BOOTS, SLOT_CROSSBOW, SLOT_GLOVES, SLOT_HELMET, SLOT_SCEPTRE,
};
use queries::{query_specs_for_slot, resolve_supported_surface_slot};
use slot_eval::{robust_weighted_quantiles, round_surface_div};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::Duration;
use types::{
    SURFACE_USER_AGENT, is_hybrid_gloves_slot, is_str_gloves_slot, now_epoch_secs,
    url_encode_segment,
};

/// Load a persisted [`LiveSlotSurface`] from disk (ignoring TTL and completeness).
pub fn load_live_surface(path: &Path) -> Option<LiveSlotSurface> {
    let raw = fs::read_to_string(path).ok()?;
    let mut surf: LiveSlotSurface = serde_json::from_str(&raw).ok()?;
    if surf.listings.is_empty() {
        return None;
    }
    surf.refresh_completeness();
    Some(surf)
}

/// Load a persisted [`LiveSlotSurface`] from disk only if it is within `ttl_secs` AND complete
/// (every active query spec tag for `slot_key` succeeded with `fetched_count > 0`).
///
/// A partially failed warm (e.g. 2/7 tags fetched before a 429) will NEVER poison the 4h freshness
/// check as "fresh & complete".
pub fn load_fresh_live_surface(
    path: &Path,
    now_epoch_s: u64,
    ttl_secs: u64,
) -> Option<LiveSlotSurface> {
    let surf = load_live_surface(path)?;
    if now_epoch_s.saturating_sub(surf.fetched_at_epoch_s) <= ttl_secs && surf.is_complete() {
        Some(surf)
    } else {
        None
    }
}

/// Atomically write a [`LiveSlotSurface`] to disk.
pub fn save_live_surface_atomic(path: &Path, surface: &LiveSlotSurface) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(surface).context("serialize live_surface JSON")?;
    atomic_write_bytes(path, &bytes)
}

/// Determine which active spec tags from `prev` can be skipped during resumable warming because
/// they already succeeded with `fetched_count > 0` within `resume_window_secs` (default 6h) and
/// `!force`.
pub fn select_resumable_tags(
    prev: Option<&LiveSlotSurface>,
    active_tags: &[&'static str],
    now_epoch_s: u64,
    resume_window_secs: u64,
    force: bool,
) -> HashSet<String> {
    let mut skip = HashSet::new();
    if force {
        return skip;
    }
    let Some(old) = prev else {
        return skip;
    };
    let active_set: HashSet<&str> = active_tags.iter().copied().collect();
    for q in &old.queries {
        if q.fetched_count == 0 || !active_set.contains(q.tag.as_str()) {
            continue;
        }
        let q_ts = if q.fetched_at_epoch_s > 0 {
            q.fetched_at_epoch_s
        } else {
            old.fetched_at_epoch_s
        };
        if q_ts > 0 && now_epoch_s.saturating_sub(q_ts) <= resume_window_secs {
            skip.insert(q.tag.clone());
        }
    }
    skip
}

/// Merge newly fetched surface listings/queries with a pre-warm snapshot (`prev`) so that a
/// mid-warm HTTP 429 NEVER overwrites or wipes previously cached un-fetched strata!
/// All listings from `prev` whose `source_query` is NOT in `completed_tags` are preserved (deduped by `id`).
pub fn merge_surface_with_previous(
    listings: &[SurfaceListing],
    queries_meta: &[SurfaceQueryMeta],
    prev: Option<&LiveSlotSurface>,
    completed_tags: &HashSet<String>,
) -> (Vec<SurfaceListing>, Vec<SurfaceQueryMeta>) {
    let mut out_listings: Vec<SurfaceListing> =
        Vec::with_capacity(listings.len() + prev.map_or(0, |p| p.listings.len()));
    let mut seen_ids: HashSet<String> = HashSet::with_capacity(listings.len() * 2 + 16);
    for l in listings {
        if seen_ids.insert(l.id.clone()) {
            out_listings.push(l.clone());
        }
    }
    let mut out_queries: Vec<SurfaceQueryMeta> = queries_meta.to_vec();
    let mut seen_q: HashSet<String> = out_queries.iter().map(|q| q.tag.clone()).collect();

    if let Some(old_surf) = prev {
        for old in &old_surf.listings {
            if !completed_tags.contains(&old.source_query) && seen_ids.insert(old.id.clone()) {
                out_listings.push(old.clone());
            }
        }
        for oq in &old_surf.queries {
            if !completed_tags.contains(&oq.tag) && seen_q.insert(oq.tag.clone()) {
                out_queries.push(oq.clone());
            }
        }
    }
    (out_listings, out_queries)
}

/// Merge newly fetched surface data with `prev` AND prune any obsolete tags not in `active_tags`.
pub fn merge_and_prune_surface(
    listings: &[SurfaceListing],
    queries_meta: &[SurfaceQueryMeta],
    prev: Option<&LiveSlotSurface>,
    completed_tags: &HashSet<String>,
    active_tags: &[&str],
) -> (Vec<SurfaceListing>, Vec<SurfaceQueryMeta>) {
    let (mut merged_l, mut merged_q) =
        merge_surface_with_previous(listings, queries_meta, prev, completed_tags);
    let _ = prune_obsolete_surface_tags(&mut merged_l, &mut merged_q, active_tags);
    (merged_l, merged_q)
}

/// Compute per-base clean crafting floor (`HashMap<lowercase_base_type, floor_div>`) from surface listings.
pub(crate) fn compute_clean_base_floors_by_base(
    slot_id: u8,
    slot_key: &str,
    listings: &[SurfaceListing],
) -> HashMap<String, f64> {
    let is_hyb_gloves = is_hybrid_gloves_slot(slot_id, slot_key);
    let is_str_gloves = is_str_gloves_slot(slot_id, slot_key);
    let mut by_base: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
    for l in listings {
        if l.corrupted
            || l.fractured
            || l.crafted
            || !l.price_div.is_finite()
            || l.price_div <= 0.0
        {
            continue;
        }
        let is_base_sample = l.source_query.contains("base")
            || match slot_id {
                SLOT_BOOTS => l.ilvl >= 82 && l.sockets >= 2 && l.ms < 25,
                SLOT_GLOVES => {
                    if is_str_gloves {
                        l.ilvl >= 80
                            && l.sockets >= 2
                            && !l.has_horror
                            && l.melee_skills < 2
                            && l.proj_es < 260.0
                    } else {
                        let es_cap = if is_hyb_gloves { 65.0 } else { 115.0 };
                        l.ilvl >= 80 && l.sockets >= 2 && !l.has_horror && l.proj_es < es_cap
                    }
                }
                SLOT_HELMET => l.ilvl >= 80 && l.sockets >= 2 && l.proj_es < 220.0,
                SLOT_BODY => {
                    l.ilvl >= 79 && l.sockets >= 3 && l.quality >= 25 && l.proj_es < 400.0
                }
                SLOT_TWO_HAND_SWORD => l.ilvl >= 82 && l.sockets >= 2 && l.melee_skills < 3,
                SLOT_CROSSBOW => l.ilvl >= 81 && l.sockets >= 2 && l.proj_skills < 5,
                SLOT_SCEPTRE => l.ilvl >= 78 && l.minion_skills < 3 && l.proj_es < 140.0,
                _ => false,
            };
        let is_base_sample = if slot_id == SLOT_SCEPTRE {
            is_base_sample && l.ilvl >= 78 && l.minion_skills < 3 && l.proj_es < 140.0
        } else {
            is_base_sample
        };
        if is_base_sample && !l.base_type.trim().is_empty() {
            by_base
                .entry(l.base_type.trim().to_ascii_lowercase())
                .or_default()
                .push((l.price_div, 1.0));
        }
    }
    let mut out = HashMap::new();
    for (bt, pts) in by_base {
        if !pts.is_empty() {
            let (q25, _) = robust_weighted_quantiles(&pts);
            if q25 > 0.0 {
                out.insert(bt, round_surface_div(q25));
            }
        }
    }
    out
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Two-Hand Sword"`.
pub fn warm_two_hand_sword_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface(
        "Two-Hand Sword",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
    )
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Crossbow"`.
pub fn warm_crossbow_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface(
        "Crossbow",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
    )
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Amulet"`.
pub fn warm_amulet_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface(
        "Amulet",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
    )
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Body Armour (INT)"`.
pub fn warm_body_armour_int_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface(
        "Body Armour (INT)",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
    )
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Boots (INT)"`.
pub fn warm_boots_int_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface(
        "Boots (INT)",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
    )
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Gloves (INT)"`.
pub fn warm_gloves_int_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface(
        "Gloves (INT)",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
    )
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Gloves (STR)"`.
pub fn warm_gloves_str_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface(
        "Gloves (STR)",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
    )
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Helmet (INT)"`.
pub fn warm_helmet_int_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface(
        "Helmet (INT)",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
    )
}

/// Warm (or load fresh from disk cache) the Live Trade2 Slot Surface for `"Focus"`.
pub fn warm_focus_surface(
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface(
        "Focus",
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
    )
}

/// Warm (or resumingly top-up) a Live Trade2 Slot Surface for `slot_key`.
///
/// - Uses unified lockfile pacing (`trade2_rate_limit.lock` + `trade2_rate_limit.json`) with up
///   to `65s` window waits so GGG's 60s sliding window never aborts a warm at 2/7 tags.
/// - Resumable warming: skips any active spec tag that already succeeded with `fetched_count > 0`
///   within `LIVE_SURFACE_STALE_WARN_SECS` (6h) unless `force == true`.
/// - Prunes obsolete query tags on every merge & save and persists `complete` / `missing_tags_count`.
pub fn warm_slot_surface(
    slot_key: &str,
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    let Some((canon_key, slot_id)) = resolve_supported_surface_slot(slot_key) else {
        bail!(
            "Live Trade2 surface warming is not yet configured for slot '{slot_key}' (supported: {})",
            SUPPORTED_SURFACE_SLOTS.join(", ")
        );
    };
    let specs = query_specs_for_slot(canon_key, slot_id);
    let active_tags: Vec<&'static str> = specs.iter().map(|s| s.tag).collect();

    let surf_path = live_surface_path(league_dir, canon_key);
    let rl_path = trade2_rate_limit_path(league_dir);
    let now_s = now_epoch_secs();

    if !force
        && let Some(fresh) = load_fresh_live_surface(&surf_path, now_s, LIVE_SURFACE_TTL_SECS)
    {
        return Ok(fresh);
    }

    // Snapshot existing disk surface BEFORE the query loop so a mid-warm 429 NEVER wipes
    // previously fetched strata during intermediate atomic saves!
    let prev_surface = load_live_surface(&surf_path);

    // Resumable warming: skip active spec tags that already succeeded (`fetched_count > 0`)
    // within the 6h freshness window unless `--force` is passed.
    let skip_tags = select_resumable_tags(
        prev_surface.as_ref(),
        &active_tags,
        now_s,
        LIVE_SURFACE_STALE_WARN_SECS,
        force,
    );
    if !force
        && skip_tags.len() == specs.len()
        && let Some(mut existing) = prev_surface
    {
        let (pruned_l, pruned_q) = prune_obsolete_surface_tags(
            &mut existing.listings,
            &mut existing.queries,
            &active_tags,
        );
        existing.refresh_completeness();
        if pruned_l > 0 || pruned_q > 0 {
            let _ = save_live_surface_atomic(&surf_path, &existing);
        }
        return Ok(existing);
    }

    let eff_league = if league.trim().is_empty() {
        "Conquerors of Wraeclast"
    } else {
        league.trim()
    };
    let league_enc = url_encode_segment(eff_league);
    let search_url = format!("https://www.pathofexile.com/api/trade2/search/poe2/{league_enc}");

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .build()
        .new_agent();

    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut listings: Vec<SurfaceListing> = Vec::new();
    let mut queries_meta: Vec<SurfaceQueryMeta> = Vec::new();
    let mut completed_tags: HashSet<String> = HashSet::new();
    let mut hit_rate_limit = false;
    let mut first_rate_limit_err: Option<anyhow::Error> = None;

    for spec in &specs {
        if skip_tags.contains(spec.tag) {
            continue;
        }
        if let Err(e) = wait_for_rate_limit_with_max(
            &rl_path,
            WARM_SEARCH_MIN_PACE_MS,
            WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS,
        ) {
            if !listings.is_empty() {
                break;
            }
            if prev_surface.is_some() {
                first_rate_limit_err = Some(e);
                break;
            }
            return Err(e);
        }

        let mut search_resp = None;
        for attempt in 0..2u8 {
            let resp = match agent
                .post(&search_url)
                .header("User-Agent", SURFACE_USER_AGENT)
                .header("Accept", "application/json")
                .send_json(&spec.body)
            {
                Ok(r) => r,
                Err(err) => {
                    if !listings.is_empty() {
                        hit_rate_limit = true;
                        break;
                    }
                    if let Some(stale) = prev_surface {
                        return Ok(stale);
                    }
                    return Err(err).context("Trade2 surface search POST failed");
                }
            };
            let status = resp.status().as_u16();
            let (ra_opt, pace_ms) = record_response_headers(&rl_path, resp.headers(), status == 429);
            if status == 429 {
                let ra_secs = ra_opt.unwrap_or(60).max(1);
                let rl_rules = resp
                    .headers()
                    .get("x-rate-limit-rules")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("-");
                let rl_st = resp
                    .headers()
                    .get("x-rate-limit-ip-state")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("-");
                eprintln!(
                    "[live_surface] 429 on search '{}' (Retry-After={}s, rules={}, ip-state={})",
                    spec.tag, ra_secs, rl_rules, rl_st
                );
                // NEVER blindly retry a 429 if Retry-After > 60s!
                if ra_secs <= MAX_RETRYABLE_429_SECS && attempt == 0 {
                    std::thread::sleep(Duration::from_secs(
                        ra_secs.saturating_add(RETRY_AFTER_SAFETY_MARGIN_SECS),
                    ));
                    continue;
                }
                hit_rate_limit = true;
                break;
            }
            record_pace(&rl_path, pace_ms.max(WARM_SEARCH_MIN_PACE_MS), None);
            search_resp = Some(resp);
            break;
        }
        if hit_rate_limit {
            break;
        }
        let Some(mut search_resp) = search_resp else {
            continue;
        };
        let search_status = search_resp.status().as_u16();
        if search_status >= 400 {
            let body_snip = search_resp
                .body_mut()
                .read_to_string()
                .unwrap_or_default();
            let snip: String = body_snip.chars().take(180).collect();
            eprintln!(
                "[live_surface] HTTP {search_status} on search '{}': {snip}",
                spec.tag
            );
            continue;
        }
        let Ok(search_json) = search_resp.body_mut().read_json::<serde_json::Value>() else {
            continue;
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
        let ids: Vec<String> = search_json
            .get("result")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .take(spec.max_fetch)
                    .collect()
            })
            .unwrap_or_default();

        let mut fetched_here = 0usize;
        let mut query_interrupted = false;
        if !search_id.is_empty() && !ids.is_empty() {
            for chunk in ids.chunks(10) {
                if wait_for_fetch_rate_limit_with_max(
                    &rl_path,
                    WARM_FETCH_MIN_PACE_MS,
                    WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS,
                )
                .is_err()
                {
                    hit_rate_limit = true;
                    query_interrupted = true;
                    break;
                }
                let fetch_url = format!(
                    "https://www.pathofexile.com/api/trade2/fetch/{}?query={search_id}&realm=poe2",
                    chunk.join(",")
                );
                let mut fetch_resp = None;
                for attempt in 0..2u8 {
                    let Ok(resp) = agent
                        .get(&fetch_url)
                        .header("User-Agent", SURFACE_USER_AGENT)
                        .header("Accept", "application/json")
                        .call()
                    else {
                        break;
                    };
                    let f_status = resp.status().as_u16();
                    let (ra_opt, pace_ms) =
                        record_response_headers(&rl_path, resp.headers(), f_status == 429);
                    if f_status == 429 {
                        let ra_secs = ra_opt.unwrap_or(60).max(1);
                        let rl_rules = resp
                            .headers()
                            .get("x-rate-limit-rules")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("-");
                        let rl_st = resp
                            .headers()
                            .get("x-rate-limit-ip-state")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("-");
                        eprintln!(
                            "[live_surface] 429 on fetch '{}' (Retry-After={}s, rules={}, ip-state={})",
                            spec.tag, ra_secs, rl_rules, rl_st
                        );
                        // NEVER blindly retry a 429 if Retry-After > 60s!
                        if ra_secs <= MAX_RETRYABLE_429_SECS && attempt == 0 {
                            std::thread::sleep(Duration::from_secs(
                                ra_secs.saturating_add(RETRY_AFTER_SAFETY_MARGIN_SECS),
                            ));
                            continue;
                        }
                        hit_rate_limit = true;
                        query_interrupted = true;
                        break;
                    }
                    record_pace(&rl_path, pace_ms.max(WARM_FETCH_MIN_PACE_MS), None);
                    fetch_resp = Some(resp);
                    break;
                }
                if hit_rate_limit {
                    break;
                }
                let Some(mut fetch_resp) = fetch_resp else {
                    break;
                };
                let f_status = fetch_resp.status().as_u16();
                if f_status >= 400 {
                    let body_snip = fetch_resp.body_mut().read_to_string().unwrap_or_default();
                    let snip: String = body_snip.chars().take(180).collect();
                    eprintln!(
                        "[live_surface] HTTP {f_status} on fetch '{}': {snip}",
                        spec.tag
                    );
                    continue;
                }
                let Ok(fetch_json) = fetch_resp.body_mut().read_json::<serde_json::Value>() else {
                    continue;
                };
                if let Some(arr) = fetch_json.get("result").and_then(|v| v.as_array()) {
                    for entry in arr {
                        if let Some(sl) = parse_trade2_surface_entry(
                            entry,
                            chaos_per_div,
                            ex_per_div,
                            spec.tag,
                        ) {
                            fetched_here += 1;
                            if seen_ids.insert(sl.id.clone()) {
                                listings.push(sl);
                            }
                        }
                    }
                }
            }
        }

        if !query_interrupted {
            completed_tags.insert(spec.tag.to_string());
        }
        let q_now = now_epoch_secs();
        let prev_had_populated_meta = prev_surface.as_ref().is_some_and(|p| {
            p.queries
                .iter()
                .any(|q| q.tag == spec.tag && q.fetched_count > 0)
        });
        if !(query_interrupted && fetched_here == 0 && prev_had_populated_meta) {
            queries_meta.push(SurfaceQueryMeta {
                tag: spec.tag.to_string(),
                total_matches,
                fetched_count: fetched_here,
                search_id,
                fetched_at_epoch_s: q_now,
            });
        }

        // Partial-save merged with un-fetched/skipped strata from `prev_surface` and pruned of
        // obsolete tags so a mid-warm 429 or crash NEVER destroys previously cached strata!
        if fetched_here > 0 && !listings.is_empty() {
            let (merged_listings, merged_queries) = merge_and_prune_surface(
                &listings,
                &queries_meta,
                prev_surface.as_ref(),
                &completed_tags,
                &active_tags,
            );
            let by_base = compute_clean_base_floors_by_base(slot_id, canon_key, &merged_listings);
            let mut partial = LiveSlotSurface {
                schema_version: LIVE_SURFACE_SCHEMA_VERSION,
                league: eff_league.to_string(),
                slot_key: canon_key.to_string(),
                slot_id,
                fetched_at_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                fetched_at_epoch_s: q_now,
                chaos_per_div,
                ex_per_div,
                queries: merged_queries,
                listings: merged_listings,
                clean_base_floor_by_base: by_base,
                complete: false,
                missing_tags_count: 0,
            };
            partial.refresh_completeness();
            let _ = save_live_surface_atomic(&surf_path, &partial);
        }

        if hit_rate_limit {
            break;
        }
    }

    // If zero new queries succeeded because Trade2 rate-limit cooldown rejected the very first
    // search, NEVER overwrite `fetched_at_utc = NOW` with a fake brand-new timestamp — surface the
    // cooldown error directly so callers know nothing was refreshed!
    if completed_tags.is_empty()
        && listings.is_empty()
        && queries_meta.is_empty()
        && let Some(err) = first_rate_limit_err
    {
        return Err(err);
    }

    // Always merge with un-fetched / skipped strata from `prev_surface` and prune obsolete tags!
    let (final_listings, final_queries) = merge_and_prune_surface(
        &listings,
        &queries_meta,
        prev_surface.as_ref(),
        &completed_tags,
        &active_tags,
    );

    if final_listings.is_empty() {
        if let Some(stale) = prev_surface {
            return Ok(stale);
        }
        bail!("Live Trade2 surface warming returned 0 listings for {canon_key}");
    }

    let by_base = compute_clean_base_floors_by_base(slot_id, canon_key, &final_listings);
    let mut surface = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: eff_league.to_string(),
        slot_key: canon_key.to_string(),
        slot_id,
        fetched_at_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        fetched_at_epoch_s: now_epoch_secs(),
        chaos_per_div,
        ex_per_div,
        queries: final_queries,
        listings: final_listings,
        clean_base_floor_by_base: by_base,
        complete: false,
        missing_tags_count: 0,
    };
    surface.refresh_completeness();
    save_live_surface_atomic(&surf_path, &surface)?;
    Ok(surface)
}
