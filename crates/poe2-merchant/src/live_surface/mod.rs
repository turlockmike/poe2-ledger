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
    AUTH_FETCH_MAX_PER_WINDOW, AUTH_FETCH_SOFT_PACE_MS, AUTH_FETCH_SOFT_THRESHOLD,
    FETCH_MIN_PACE_MS, GLOBAL_PENALTY_CAP_SECS, GLOBAL_PENALTY_TRIGGER_SECS,
    INTERACTIVE_RATE_LIMIT_MAX_WAIT_MS, LONG_COOLDOWN_THRESHOLD_SECS, MAX_RETRYABLE_429_SECS,
    ObservedRateLimitTier, RATE_LIMIT_LOCK_STALE_SECS, RETRY_AFTER_SAFETY_MARGIN_SECS,
    SEARCH_LONG_MAX_HITS, SEARCH_LONG_WINDOW_MS, SEARCH_MID_MAX_HITS, SEARCH_MID_WINDOW_MS,
    SEARCH_MIN_PACE_MS, SEARCH_SHORT_MAX_HITS, SEARCH_SHORT_WINDOW_MS, Trade2RateLimitLock,
    UNAUTH_FETCH_MAX_PER_WINDOW, UNAUTH_FETCH_SOFT_PACE_MS, UNAUTH_FETCH_SOFT_THRESHOLD,
    UNAUTH_FETCH_WINDOW_MS, WARM_FETCH_MIN_PACE_MS, WARM_SEARCH_MIN_PACE_MS,
    WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS, fetch_budget_wait_ms, format_cooldown_duration,
    global_penalty_path, parse_observed_rate_limit_tiers, parse_rate_limit_header_pairs,
    parse_rate_limit_headers, plan_search_slot_at, preflight_fetch_budget_with_auth,
    preflight_fetch_budget_with_max,
    rate_limit_lock_path, record_fetch_pace, record_fetch_response_headers, record_pace,
    record_response_headers, record_search_pace, record_search_response_headers,
    remaining_cooldown_secs, wait_for_fetch_rate_limit_with_max,
    wait_for_fetch_rate_limit_with_options, wait_for_rate_limit, wait_for_rate_limit_with_max,
    wait_for_rate_limit_with_options, wait_for_search_rate_limit_with_max,
    wait_for_search_rate_limit_with_options,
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
    SLOT_BODY, SLOT_BOOTS, SLOT_CROSSBOW, SLOT_GLOVES, SLOT_HELMET, SLOT_SCEPTRE, SLOT_SHIELD,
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
/// Automatically prunes retired/obsolete query tags (e.g. price-floored `*_endgame_15d`) from
/// real warmed surfaces so stale retired tags never poison valuation before the next warm.
pub fn load_live_surface(path: &Path) -> Option<LiveSlotSurface> {
    let raw = fs::read_to_string(path).ok()?;
    let mut surf: LiveSlotSurface = serde_json::from_str(&raw).ok()?;
    if surf.listings.is_empty() {
        return None;
    }
    if !surf.queries.is_empty()
        && let Some(active) = active_spec_tags(&surf.slot_key)
        && !active.is_empty()
        && surf
            .listings
            .iter()
            .any(|l| active.contains(&l.source_query.as_str()))
    {
        prune_obsolete_surface_tags(&mut surf.listings, &mut surf.queries, &active);
    }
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
        // Treat legacy/missing per-query timestamp (`fetched_at_epoch_s == 0`) as STALE;
        // never inherit `old.fetched_at_epoch_s` (which rejuvenated 0-timestamp queries forever).
        if q.fetched_at_epoch_s > 0
            && now_epoch_s.saturating_sub(q.fetched_at_epoch_s) <= resume_window_secs
        {
            skip.insert(q.tag.clone());
        }
    }
    skip
}

/// Merge newly fetched surface listings/queries with a pre-warm snapshot (`prev`) so that a
/// mid-warm HTTP 429 NEVER overwrites or wipes previously cached un-fetched strata, while any
/// query tag that received fresh listings (even from a partial chunk-1 fetch before a 429)
/// cleanly REPLACES `prev`'s stale listings for that same tag instead of mixing two days' cohorts!
pub fn merge_surface_with_previous(
    listings: &[SurfaceListing],
    queries_meta: &[SurfaceQueryMeta],
    prev: Option<&LiveSlotSurface>,
    completed_tags: &HashSet<String>,
) -> (Vec<SurfaceListing>, Vec<SurfaceQueryMeta>) {
    let mut out_listings: Vec<SurfaceListing> =
        Vec::with_capacity(listings.len() + prev.map_or(0, |p| p.listings.len()));
    let mut seen_ids: HashSet<String> = HashSet::with_capacity(listings.len() * 2 + 16);
    let mut replaced_tags: HashSet<&str> = completed_tags.iter().map(String::as_str).collect();
    for l in listings {
        if !l.source_query.is_empty() {
            replaced_tags.insert(l.source_query.as_str());
        }
        if seen_ids.insert(l.id.clone()) {
            out_listings.push(l.clone());
        }
    }
    let mut out_queries: Vec<SurfaceQueryMeta> = queries_meta.to_vec();
    let mut seen_q: HashSet<String> = out_queries.iter().map(|q| q.tag.clone()).collect();

    if let Some(old_surf) = prev {
        for old in &old_surf.listings {
            if !replaced_tags.contains(old.source_query.as_str()) && seen_ids.insert(old.id.clone())
            {
                out_listings.push(old.clone());
            }
        }
        for oq in &old_surf.queries {
            if !replaced_tags.contains(oq.tag.as_str()) && seen_q.insert(oq.tag.clone()) {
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
                SLOT_SHIELD => l.ilvl >= 80 && l.sockets >= 2 && l.proj_es < 600.0,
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

/// Warm (or resumingly top-up) a Live Trade2 Slot Surface for `slot_key` (unauthenticated).
pub fn warm_slot_surface(
    slot_key: &str,
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
) -> Result<LiveSlotSurface> {
    warm_slot_surface_with_cookie(
        slot_key,
        league,
        league_dir,
        chaos_per_div,
        ex_per_div,
        force,
        None,
    )
}

/// Warm (or resumingly top-up) a Live Trade2 Slot Surface for `slot_key`, optionally attaching a
/// `POESESSID` cookie to unlock GGG's authenticated `/fetch` budget (`<= 45/305s` vs `<= 14/305s`
/// unauthenticated).
///
/// - Uses unified lockfile pacing (`trade2_rate_limit.lock` + `trade2_rate_limit.json`) with up
///   to `65s` window waits so GGG's 60s sliding window never aborts a warm at 2/7 tags.
/// - Resumable warming: skips any active spec tag that already succeeded with `fetched_count > 0`
///   within `LIVE_SURFACE_STALE_WARN_SECS` (6h) unless `force == true`.
/// - Prunes obsolete query tags on every merge & save and persists `complete` / `missing_tags_count`.
pub fn warm_slot_surface_with_cookie(
    slot_key: &str,
    league: &str,
    league_dir: &Path,
    chaos_per_div: f64,
    ex_per_div: f64,
    force: bool,
    poesessid: Option<&str>,
) -> Result<LiveSlotSurface> {
    let cookie_header: Option<String> = poesessid
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let sid = s.strip_prefix("POESESSID=").unwrap_or(s).trim();
            format!("POESESSID={sid}")
        });
    let authenticated = cookie_header.is_some();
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
    let mut fetched_tags: usize = 0;
    let mut hit_rate_limit = false;
    let mut first_abort_err: Option<anyhow::Error> = None;

    for spec in &specs {
        if skip_tags.contains(spec.tag) {
            continue;
        }
        // Pre-flight check `/fetch` budget BEFORE burning a `/search` POST so an exhausted
        // rolling 305s fetch budget never wastes search quota!
        if let Err(e) = preflight_fetch_budget_with_auth(
            &rl_path,
            WARM_FETCH_MIN_PACE_MS,
            WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS,
            authenticated,
        ) {
            if first_abort_err.is_none() {
                first_abort_err = Some(e);
            }
            break;
        }
        if let Err(e) = wait_for_rate_limit_with_max(
            &rl_path,
            WARM_SEARCH_MIN_PACE_MS,
            WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS,
        ) {
            if first_abort_err.is_none() {
                first_abort_err = Some(e);
            }
            break;
        }

        let mut search_resp = None;
        for attempt in 0..2u8 {
            let mut req = agent
                .post(&search_url)
                .header("User-Agent", SURFACE_USER_AGENT)
                .header("Accept", "application/json");
            if let Some(ref c) = cookie_header {
                req = req.header("Cookie", c);
            }
            let resp = match req.send_json(&spec.body) {
                Ok(r) => r,
                Err(err) => {
                    if first_abort_err.is_none() {
                        first_abort_err = Some(anyhow::anyhow!(
                            "Trade2 surface search '{}' failed: {err}",
                            spec.tag
                        ));
                    }
                    hit_rate_limit = true;
                    break;
                }
            };
            let status = resp.status().as_u16();
            let (ra_opt, pace_ms) =
                record_search_response_headers(&rl_path, resp.headers(), status == 429);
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
                if first_abort_err.is_none() {
                    first_abort_err = Some(anyhow::anyhow!(
                        "HTTP 429 on search '{}' (Retry-After={}s)",
                        spec.tag,
                        ra_secs
                    ));
                }
                hit_rate_limit = true;
                break;
            }
            record_search_pace(&rl_path, pace_ms.max(WARM_SEARCH_MIN_PACE_MS), None);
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
            if first_abort_err.is_none() {
                first_abort_err = Some(anyhow::anyhow!(
                    "HTTP {search_status} on search '{}': {snip}",
                    spec.tag
                ));
            }
            continue;
        }
        let Ok(search_json) = search_resp.body_mut().read_json::<serde_json::Value>() else {
            if first_abort_err.is_none() {
                first_abort_err = Some(anyhow::anyhow!(
                    "Invalid JSON body on search '{}'",
                    spec.tag
                ));
            }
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
                if let Err(e) = wait_for_fetch_rate_limit_with_options(
                    &rl_path,
                    WARM_FETCH_MIN_PACE_MS,
                    WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS,
                    authenticated,
                    WARM_SURFACE_RATE_LIMIT_MAX_WAIT_MS,
                ) {
                    if first_abort_err.is_none() {
                        first_abort_err = Some(e);
                    }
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
                    let mut req = agent
                        .get(&fetch_url)
                        .header("User-Agent", SURFACE_USER_AGENT)
                        .header("Accept", "application/json");
                    if let Some(ref c) = cookie_header {
                        req = req.header("Cookie", c);
                    }
                    let resp = match req.call() {
                        Ok(r) => r,
                        Err(err) => {
                            if first_abort_err.is_none() {
                                first_abort_err = Some(anyhow::anyhow!(
                                    "Trade2 surface fetch '{}' failed: {err}",
                                    spec.tag
                                ));
                            }
                            query_interrupted = true;
                            break;
                        }
                    };
                    let f_status = resp.status().as_u16();
                    let (ra_opt, pace_ms) =
                        record_fetch_response_headers(&rl_path, resp.headers(), f_status == 429);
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
                        if first_abort_err.is_none() {
                            first_abort_err = Some(anyhow::anyhow!(
                                "HTTP 429 on fetch '{}' (Retry-After={}s)",
                                spec.tag,
                                ra_secs
                            ));
                        }
                        hit_rate_limit = true;
                        query_interrupted = true;
                        break;
                    }
                    record_fetch_pace(&rl_path, pace_ms.max(WARM_FETCH_MIN_PACE_MS), None);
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
                    if first_abort_err.is_none() {
                        first_abort_err = Some(anyhow::anyhow!(
                            "HTTP {f_status} on fetch '{}': {snip}",
                            spec.tag
                        ));
                    }
                    query_interrupted = true;
                    continue;
                }
                let Ok(fetch_json) = fetch_resp.body_mut().read_json::<serde_json::Value>() else {
                    if first_abort_err.is_none() {
                        first_abort_err = Some(anyhow::anyhow!(
                            "Invalid JSON body on fetch '{}'",
                            spec.tag
                        ));
                    }
                    query_interrupted = true;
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
            fetched_tags += 1;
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
                // Mark interrupted partial queries with `fetched_at_epoch_s = 0` so resumable
                // warming retries them to full `max_fetch` on the next warm instead of skipping
                // them for 6h as if all chunks had completed.
                fetched_at_epoch_s: if query_interrupted { 0 } else { q_now },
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

    // If zero new tags succeeded and ANY query aborted/failed (search RL, fetch preflight/RL,
    // HTTP 429, HTTP >= 400, network/JSON error), NEVER overwrite `fetched_at_utc` /
    // `fetched_at_epoch_s = NOW` on disk — surface the abort error directly!
    if fetched_tags == 0
        && let Some(err) = first_abort_err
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

    let (final_utc, final_epoch_s) = if fetched_tags == 0
        && let Some(ref prev) = prev_surface
    {
        (prev.fetched_at_utc.clone(), prev.fetched_at_epoch_s)
    } else {
        (
            Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            now_epoch_secs(),
        )
    };

    let by_base = compute_clean_base_floors_by_base(slot_id, canon_key, &final_listings);
    let mut surface = LiveSlotSurface {
        schema_version: LIVE_SURFACE_SCHEMA_VERSION,
        league: eff_league.to_string(),
        slot_key: canon_key.to_string(),
        slot_id,
        fetched_at_utc: final_utc,
        fetched_at_epoch_s: final_epoch_s,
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

#[cfg(test)]
mod warm_unit_tests {
    use super::*;
    use crate::live_comps::{Trade2RateLimitState, save_trade2_rate_limit};
    use crate::live_surface::types::now_epoch_millis;

    #[test]
    fn select_resumable_tags_treats_zero_query_timestamp_as_stale() {
        let now_s = 1_800_000_000u64;
        let active = active_spec_tags("Boots (INT)").unwrap();
        let prev = LiveSlotSurface {
            slot_key: "Boots (INT)".into(),
            slot_id: SLOT_BOOTS,
            fetched_at_epoch_s: now_s - 60, // surface-level timestamp is very fresh
            queries: vec![
                SurfaceQueryMeta {
                    tag: active[0].into(),
                    total_matches: 40,
                    fetched_count: 20,
                    search_id: "s0".into(),
                    fetched_at_epoch_s: 0, // legacy 0-timestamp MUST be treated as STALE!
                },
                SurfaceQueryMeta {
                    tag: active[1].into(),
                    total_matches: 40,
                    fetched_count: 20,
                    search_id: "s1".into(),
                    fetched_at_epoch_s: now_s - 60,
                },
            ],
            ..Default::default()
        };
        let skip = select_resumable_tags(
            Some(&prev),
            &active,
            now_s,
            LIVE_SURFACE_STALE_WARN_SECS,
            false,
        );
        assert!(
            !skip.contains(active[0]),
            "legacy fetched_at_epoch_s == 0 must NOT inherit surface timestamp"
        );
        assert!(skip.contains(active[1]));
    }

    #[test]
    fn warm_slot_surface_preflights_fetch_budget_and_never_clobbers_timestamp_on_zero_fetched() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_warm_preflight_{}_{}",
            std::process::id(),
            now_epoch_millis()
        ));
        let _ = fs::create_dir_all(&dir);
        let surf_path = live_surface_path(&dir, "Boots (INT)");
        let rl_path = trade2_rate_limit_path(&dir);

        // Seed an old partial surface with an old timestamp
        let old_ts = 1_700_000_000u64;
        let old_utc = "2023-11-14T22:13:20Z".to_string();
        let prev = LiveSlotSurface {
            schema_version: LIVE_SURFACE_SCHEMA_VERSION,
            league: "Conquerors of Wraeclast".into(),
            slot_key: "Boots (INT)".into(),
            slot_id: SLOT_BOOTS,
            fetched_at_utc: old_utc.clone(),
            fetched_at_epoch_s: old_ts,
            chaos_per_div: 25.0,
            ex_per_div: 250.0,
            listings: vec![SurfaceListing {
                id: "old1".into(),
                source_query: "s2_ms35_horror_es175".into(),
                price_div: 5.0,
                ..Default::default()
            }],
            ..Default::default()
        };
        save_live_surface_atomic(&surf_path, &prev).unwrap();

        // Exhaust the 305s /fetch budget so preflight MUST fail BEFORE any /search POST!
        let now_ms = now_epoch_millis();
        save_trade2_rate_limit(
            &rl_path,
            &Trade2RateLimitState {
                recent_fetch_epochs_ms: (0..UNAUTH_FETCH_MAX_PER_WINDOW)
                    .map(|i| now_ms - 30_000 + (i as u64) * 1_500)
                    .collect(),
                ..Default::default()
            },
        );

        let err = warm_slot_surface("Boots (INT)", "Conquerors of Wraeclast", &dir, 25.0, 250.0, true)
            .expect_err("exhausted /fetch budget must abort warm_slot_surface with Err");
        assert!(
            err.to_string().contains("fetch budget"),
            "unexpected preflight error: {err}"
        );

        // Verify zero /search slots were burned and on-disk timestamp was NOT clobbered!
        let rl_after = crate::live_comps::load_trade2_rate_limit(&rl_path);
        assert!(
            rl_after.recent_search_epochs_ms.is_empty(),
            "preflight must abort BEFORE burning a /search POST"
        );
        let surf_after = load_live_surface(&surf_path).unwrap();
        assert_eq!(surf_after.fetched_at_epoch_s, old_ts);
        assert_eq!(surf_after.fetched_at_utc, old_utc);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preflight_fetch_budget_with_auth_unlocks_45_per_window() {
        let dir = std::env::temp_dir().join(format!(
            "poe2_auth_preflight_{}_{}",
            std::process::id(),
            now_epoch_millis()
        ));
        let _ = fs::create_dir_all(&dir);
        let rl_path = trade2_rate_limit_path(&dir);
        let now_ms = now_epoch_millis();
        save_trade2_rate_limit(
            &rl_path,
            &Trade2RateLimitState {
                recent_fetch_epochs_ms: (0..UNAUTH_FETCH_MAX_PER_WINDOW)
                    .map(|i| now_ms - 30_000 + (i as u64) * 1_500)
                    .collect(),
                ..Default::default()
            },
        );
        assert!(
            preflight_fetch_budget_with_auth(&rl_path, 2_500, 65_000, false).is_err(),
            "14 recent fetches must block unauthenticated warm preflight"
        );
        assert!(
            preflight_fetch_budget_with_auth(&rl_path, 2_500, 65_000, true).is_ok(),
            "14 recent fetches must pass authenticated warm preflight (45/305s budget)"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn q40_non_breach_ring_never_masquerades_as_q60_and_q60_breach_ring_prices_accurately() {
        use poe2_craft_solver::LeafValuator;
        use poe2_craft_solver::state::SLOT_RING;

        let mut listings: Vec<SurfaceListing> = (0..15)
            .map(|i| SurfaceListing {
                id: format!("q40_{i}"),
                base_type: "Lazuli Ring".into(),
                ilvl: 82,
                quality: 40,
                has_max_quality_20: true,
                quality_is_minion: true,
                minion_skills: 1,
                minion_score: 239.0,
                minion_crit_chance: 58.0,
                minion_crit_damage: 40.0,
                minion_dmg: 0.0,
                proj_es: 215.0,
                eff_res_score: 239.0,
                price_div: 12.0 + (i % 4) as f64,
                source_query: "rg_minion_dualcrit_q40".into(),
                ..Default::default()
            })
            .collect();

        let ring_db_json = r#"{
          "_meta": {"version": "q60-breach-regression-1.0"},
          "Ring": {
            "prefix": [
              {"family": "IncreasedMana", "tiers": [
                {"ilvl": 44, "weight": 1000, "weight_known": true, "tags": ["mana"], "str": "+(55—64) to maximum Mana", "name": "Cerulean"}
              ]}
            ],
            "suffix": [
              {"family": "MinionCriticalStrikeChance", "tiers": [
                {"ilvl": 64, "weight": 500, "weight_known": true, "tags": ["minion","critical"], "str": "Minions have (29—36)% increased Critical Hit Chance", "name": "of Puncturing"}
              ]},
              {"family": "MinionCriticalStrikeMultiplier", "tiers": [
                {"ilvl": 64, "weight": 500, "weight_known": true, "tags": ["minion","critical"], "str": "Minions have (21—25)% increased Critical Damage Bonus", "name": "of Devastation"}
              ]},
              {"family": "LightningResistance", "tiers": [
                {"ilvl": 40, "weight": 1000, "weight_known": true, "tags": ["elemental","lightning","resistance"], "str": "+(26—30)% to Lightning Resistance", "name": "of the Tempest"}
              ]}
            ],
            "essence": [],
            "perfect_essence": [
              {"name": "Essence of the Breach", "gen": "prefix", "family": "MaximumQuality", "ilvl": 1, "str": "+20% to Maximum Quality"}
            ],
            "desecrated_prefix": [
              {"family": "AmanamuMinionDamage", "lord": "Amanamu", "ilvl": 65, "weight": 500, "weight_known": false, "str": "Minions deal (15—25)% increased Damage if you've Hit Recently"}
            ],
            "desecrated_suffix": [],
            "bloodmark": []
          }
        }"#;
        let pdb = poe2_craft_solver::Poe2Db::load_from_str(ring_db_json).unwrap();
        let emp_post_q60 = concat!(
            "Item Class: Rings\nRarity: Rare\nEmpyrean Grip\nBreach Ring\n--------\n",
            "Quality (Minion Modifiers): +60% (augmented)\n--------\n",
            "Item Level: 82\n--------\n",
            "{ Implicit Modifier }\n+20% to Maximum Quality\n--------\n",
            "{ Fractured Crafted Prefix Modifier \"Breachlord's\" (Tier: 1) }\n+20% to Maximum Quality — Unscalable Value\n",
            "{ Prefix Modifier \"Cerulean\" (Tier: 8) — Mana }\n+61(55-64) to maximum Mana\n",
            "{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Damage, Minion — 60% Increased }\nMinions deal 20(15-25)% increased Damage if you've Hit Recently\n",
            "{ Suffix Modifier \"of Devastation\" (Tier: 1) — Damage, Minion, Critical — 60% Increased }\nMinions have 25(21-25)% increased Critical Damage Bonus\n",
            "{ Suffix Modifier \"of Puncturing\" (Tier: 1) — Minion, Critical — 60% Increased }\nMinions have 34(29-36)% increased Critical Hit Chance\n",
            "{ Suffix Modifier \"of the Tempest\" (Tier: 4) — Elemental, Lightning, Resistance }\n+28(26-30)% to Lightning Resistance\n--------\nFractured Item\n",
        );
        let (st, meta) = poe2_craft_solver::state_from_parsed(
            &poe2_craft_solver::parse_poe2_item(emp_post_q60, &pdb).unwrap(),
        );

        // 1. With ONLY Q40 non-Breach rings on the surface, Q60 Breach Ring MUST return None
        //    (Q40 Lazuli Rings with 58%/40% must NEVER inflate ring_q60_comps_minion!).
        let surf_q40_only = LiveSlotSurface {
            slot_key: "Ring".into(),
            slot_id: SLOT_RING,
            listings: listings.clone(),
            ..Default::default()
        };
        let val_q40_only = LiveSurfaceValuator::from_surface(surf_q40_only);
        assert!(
            val_q40_only.eval_state_checked(&st, &meta).is_none(),
            "Q40 non-Breach rings must NOT masquerade as Q60 comps for a Q60 Breach Ring"
        );

        // 2. Once real Q60 Breach Ring comps (30d-50d, matching Amanamu conditional damage
        //    so `minion_dmg == 0.0` while `minion_score` reflects Amanamu) are present,
        //    Q60 Breach Ring prices against them (>= 26d) instead of collapsing to 12-15d Q40 rings!
        for i in 0..6 {
            let mcc = 54.0 + (i % 3) as f64 * 2.0;
            let mcd = 40.0 + (i % 2) as f64 * 2.0;
            let amanamu_scaled = 32.0;
            let ms = mcc * 2.2 + mcd * 2.8 + amanamu_scaled * 1.2;
            listings.push(SurfaceListing {
                id: format!("q60_{i}"),
                base_type: "Breach Ring".into(),
                ilvl: 82,
                quality: 60,
                crafted: true,
                fractured: true,
                has_max_quality_20: true,
                quality_is_minion: true,
                minion_skills: 1,
                minion_score: ms,
                minion_crit_chance: mcc,
                minion_crit_damage: mcd,
                minion_dmg: 0.0,
                ele_res: 28.0,
                proj_es: ms * 0.9,
                eff_res_score: ms + 28.0,
                price_div: 30.0 + (i as f64) * 4.0,
                source_query: "rg_minion_dualcrit_q60".into(),
                ..Default::default()
            });
        }
        let surf_with_q60 = LiveSlotSurface {
            slot_key: "Ring".into(),
            slot_id: SLOT_RING,
            listings,
            ..Default::default()
        };
        let val_with_q60 = LiveSurfaceValuator::from_surface(surf_with_q60);
        let (q_fast, q_fair) = val_with_q60
            .eval_state_checked(&st, &meta)
            .expect("Q60 Breach Ring must evaluate when real Q60 comps are present");
        assert!(
            q_fair >= 26.0 && q_fast >= 24.0,
            "Q60 Breach Ring with 3 Minion mods should price near 30-45d, got fast={q_fast:.2}d fair={q_fair:.2}d"
        );
    }

    #[test]
    fn gloves_int_2s_horror_es_monotonicity_prevents_326es_dip_below_290es() {
        use poe2_craft_solver::LeafValuator;
        use poe2_craft_solver::state::{
            CraftState, FAM_FLAT_ES, FAM_GOOD_INT, FAM_HORROR, FAM_HYB_LIFE, FAM_PCT_ES,
            FLG_CRAFTED, FLG_FRAC, ItemMeta, SLOT_GLOVES, pack_mod,
        };

        let mut listings = Vec::new();
        // 270..305 ES comps priced at 24..35d (real market median ~28d)
        for (i, (es, price)) in [
            (275.0, 24.0),
            (282.0, 26.0),
            (288.0, 28.0),
            (294.0, 30.0),
            (300.0, 32.0),
            (305.0, 35.0),
        ]
        .into_iter()
        .enumerate()
        {
            listings.push(SurfaceListing {
                id: format!("mid_{i}"),
                base_type: "Vaal Gloves".into(),
                ilvl: 80,
                sockets: 2,
                has_horror: true,
                crafted: true,
                listed_es: es,
                proj_es: es,
                int_attr: 30.0,
                eff_res_score: 24.0,
                price_div: price,
                source_query: "g2_horror_es240".into(),
                ..Default::default()
            });
        }
        // Two cheap dead-suffix 15d snipes clustered right at 325-331 ES + higher real 30-40d comps
        for (i, (es, price)) in [
            (325.0, 15.0),
            (331.0, 15.0),
            (328.0, 35.0),
            (338.0, 38.0),
        ]
        .into_iter()
        .enumerate()
        {
            listings.push(SurfaceListing {
                id: format!("hi_{i}"),
                base_type: "Adorned Gloves".into(),
                ilvl: 80,
                sockets: 2,
                has_horror: true,
                crafted: true,
                listed_es: es,
                proj_es: es,
                int_attr: 25.0,
                eff_res_score: 20.0,
                price_div: price,
                source_query: "g2_horror_es300".into(),
                ..Default::default()
            });
        }

        let surf = LiveSlotSurface {
            slot_key: "Gloves (INT)".into(),
            slot_id: SLOT_GLOVES,
            listings,
            ..Default::default()
        };
        let val = LiveSurfaceValuator::from_surface(surf);
        let meta = ItemMeta {
            slot_id: SLOT_GLOVES,
            ilvl: 80,
            sockets: 2,
            actual_sockets: 2,
            quality: 20,
            actual_quality: 20,
            base_es: 55,
            ..Default::default()
        };
        // 326 ES (3 prefixes: T1 Flat + T2 %ES + T1 Hybrid %ES) vs ~290 ES (2 prefixes: T1 Flat + T2 %ES)
        let st_326 = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 75, 52, 0),
            pack_mod(0, FAM_PCT_ES, 2, 65, 91, 0),
            pack_mod(0, FAM_HYB_LIFE, 1, 75, 39, 0),
            pack_mod(1, FAM_GOOD_INT, 1, 75, 32, FLG_FRAC),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        ]);
        let st_290 = CraftState::from_slice(&[
            pack_mod(0, FAM_FLAT_ES, 1, 75, 52, 0),
            pack_mod(0, FAM_PCT_ES, 2, 65, 91, 0),
            pack_mod(1, FAM_GOOD_INT, 1, 75, 32, FLG_FRAC),
            pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED),
        ]);
        let (_, v_326) = val.eval_state_checked(&st_326, &meta).expect("326 ES eval");
        let (_, v_290) = val.eval_state_checked(&st_290, &meta).expect("290 ES eval");
        assert!(
            v_326 >= v_290,
            "326 ES 2S Horror Gloves ({v_326:.2}d) must NEVER price below 290 ES ({v_290:.2}d)!"
        );
    }

    #[test]
    fn amulet_increase_socketed_gem_level_never_spoofs_all_skills_and_promotes_breach_plus4() {
        use poe2_craft_solver::state::{
            CraftState, FAM_CRAFTED_CHASE, FAM_GOOD_RARITY, FAM_GOOD_SPIRIT, FAM_MINION,
            FLG_CRAFTED, FLG_FRAC, ItemMeta, LeafValuator, SLOT_AMULET, fnv1a_lower_hash,
            pack_mod,
        };

        let mut listings = Vec::new();
        for i in 0..8 {
            listings.push(SurfaceListing {
                id: format!("m0_{i}"),
                base_type: "Amber Amulet".into(),
                ilvl: 80,
                spirit: 45.0 + (i as f64),
                proj_es: 45.0 + (i as f64),
                eff_res_score: 40.0,
                price_div: 0.05,
                source_query: "a_spirit45".into(),
                ..Default::default()
            });
            listings.push(SurfaceListing {
                id: format!("m2_{i}"),
                base_type: "Gold Amulet".into(),
                ilvl: 74,
                minion_skills: 2,
                spirit: 44.0 + (i as f64),
                proj_es: 44.0 + (i as f64),
                eff_res_score: 45.0,
                price_div: 1.0 + (i as f64) * 0.15,
                source_query: "a_minion2_spirit".into(),
                ..Default::default()
            });
            listings.push(SurfaceListing {
                id: format!("m3_{i}"),
                base_type: "Bloodstone Amulet".into(),
                ilvl: 80,
                minion_skills: 3,
                spirit: 38.0 + (i as f64),
                proj_es: 38.0 + (i as f64),
                eff_res_score: 45.0,
                price_div: 6.0 + (i as f64) * 0.5,
                source_query: "a_minion3_spirit".into(),
                ..Default::default()
            });
            listings.push(SurfaceListing {
                id: format!("m4_{i}"),
                base_type: "Bloodstone Amulet".into(),
                ilvl: 80,
                minion_skills: 4,
                spirit: 38.0 + (i as f64),
                proj_es: 38.0 + (i as f64),
                eff_res_score: 45.0,
                price_div: 18.0 + (i as f64) * 0.75,
                source_query: "a_minion4_spirit".into(),
                ..Default::default()
            });
        }
        let val = LiveSurfaceValuator::from_surface(LiveSlotSurface {
            slot_key: "Amulet".into(),
            slot_id: SLOT_AMULET,
            listings,
            ..Default::default()
        });

        let tok_m3 = pack_mod(1, FAM_MINION, 1, 75, 3, 0);
        let tok_m2 = pack_mod(1, FAM_MINION, 2, 41, 2, 0);
        let tok_sp = pack_mod(0, FAM_GOOD_SPIRIT, 2, 46, 44, 0);
        let tok_rar = pack_mod(0, FAM_GOOD_RARITY, 1, 47, 16, 0);
        let tok_breach = pack_mod(0, FAM_CRAFTED_CHASE, 1, 72, 20, FLG_CRAFTED | FLG_FRAC);
        let gem_lvl_hash = fnv1a_lower_hash("IncreaseSocketedGemLevel");

        // Regression for Grim Collar / Horror Heart / Brimstone Torc:
        // `poe2db_1_0.json` assigns `family = "IncreaseSocketedGemLevel"` to ALL Amulet
        // `+X to Level of all Minion/Spell/Melee/Proj Skills` mods. That MUST NOT set `all_skills`!
        let mut meta = ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 79,
            ..Default::default()
        };
        meta.root_mod_fam_hashes[0] = (tok_m3, gem_lvl_hash);

        let st_plus3 = CraftState::from_slice(&[tok_sp, tok_rar, tok_m3]);
        let st_plus3_breach = CraftState::from_slice(&[tok_breach, tok_sp, tok_rar, tok_m3]);

        let s3 = LiveSurfaceValuator::extract_state_stats(&st_plus3, &meta);
        assert_eq!(s3.minion_skills, 3);
        assert_eq!(s3.all_skills, 0, "+3 Minion must NEVER spoof all_skills=3!");

        let s4 = LiveSurfaceValuator::extract_state_stats(&st_plus3_breach, &meta);
        assert_eq!(s4.minion_skills, 4, "Breach +3 Minion must promote to +4 Minion!");
        assert_eq!(s4.all_skills, 0, "Breach +3 Minion must NEVER spoof all_skills!");

        let (_, v3) = val.eval_state_checked(&st_plus3, &meta).expect("+3 Minion eval");
        let (_, v4) = val
            .eval_state_checked(&st_plus3_breach, &meta)
            .expect("+4 Minion Breach eval");
        assert!(
            v3 < 12.0,
            "+3 Minion + 44 Spirit on 6d..9.5d comps must stay near market (got {v3:.2}d)"
        );
        assert!(
            v4 >= 16.0 && v4 > v3 + 5.0,
            "+4 Breach Minion ({v4:.2}d) must price in the +4 stratum strictly above +3 ({v3:.2}d)!"
        );

        let comps4 = val.matching_comps(&st_plus3_breach, &meta, 5);
        assert!(!comps4.is_empty());
        assert!(
            comps4.iter().all(|c| c.minion_skills == 4),
            "Breach +3->+4 Amulet matching_comps must show +4 comps, got: {comps4:?}"
        );

        // Regression for Armageddon Collar (+2 Minion + 49 Spirit when no +2 stratum exists):
        // Must stay grounded on LiveSurface (Some(..), ~1-2d) instead of returning None -> GBDT!
        let mut meta2 = ItemMeta {
            slot_id: SLOT_AMULET,
            ilvl: 74,
            ..Default::default()
        };
        meta2.root_mod_fam_hashes[0] = (tok_m2, gem_lvl_hash);
        let st_plus2 = CraftState::from_slice(&[pack_mod(0, FAM_GOOD_SPIRIT, 1, 56, 49, 0), tok_m2]);
        let (_, v2) = val
            .eval_state_checked(&st_plus2, &meta2)
            .expect("+2 Minion Amulet must NEVER escape LiveSurface to GBDT!");
        assert!(
            (0.8..=4.0).contains(&v2) && v2 < v3,
            "+2 Minion + 49 Spirit ({v2:.2}d) must interpolate cleanly below +3 ({v3:.2}d)"
        );
    }

    #[test]
    fn ring_q0_breach_t1_projection_and_q60_mid_roll_anchoring() {
        use poe2_craft_solver::state::{
            CraftState, FAM_CRAFTED_CHASE, FAM_CRIT_CHANCE, FAM_CRIT_MULTI, FLG_CRAFTED, FLG_FRAC,
            ItemMeta, LeafValuator, MINION_KIND_CRIT_CHANCE, MINION_KIND_CRIT_DAMAGE, SLOT_RING,
            pack_mod,
        };

        let mut listings = Vec::new();
        // Realistic Q0 Breach +20% MaxQ Dual-Crit comps (3d..10d) from `rg_minion_breach_q60_dualcrit`
        for (i, (cc, cd, price)) in [
            (32.0, 22.0, 3.0),
            (34.0, 25.0, 3.5),
            (33.0, 20.0, 8.0),
            (36.0, 20.0, 10.0),
            (41.0, 30.0, 17.0),
        ]
        .into_iter()
        .enumerate()
        {
            listings.push(SurfaceListing {
                id: format!("q0b_{i}"),
                base_type: "Breach Ring".into(),
                ilvl: 80,
                quality: 0,
                has_max_quality_20: true,
                crafted: true,
                fractured: true,
                minion_crit_chance: cc,
                minion_crit_damage: cd,
                minion_score: cc * 2.2 + cd * 2.8,
                proj_es: (cc * 2.2 + cd * 2.8) * 0.9,
                eff_res_score: cc * 2.2 + cd * 2.8,
                price_div: price,
                source_query: "rg_minion_breach_q60_dualcrit".into(),
                ..Default::default()
            });
        }
        // High-end Q60 T1/T1 comps (50d..100d)
        for (i, (cc, cd, price)) in [
            (57.0, 48.0, 50.0),
            (57.0, 52.0, 60.0),
            (57.0, 54.0, 80.0),
            (60.0, 54.0, 100.0),
        ]
        .into_iter()
        .enumerate()
        {
            listings.push(SurfaceListing {
                id: format!("q60hi_{i}"),
                base_type: "Breach Ring".into(),
                ilvl: 80,
                quality: 60,
                has_max_quality_20: true,
                crafted: true,
                fractured: true,
                minion_crit_chance: cc,
                minion_crit_damage: cd,
                minion_score: cc * 2.2 + cd * 2.8,
                proj_es: (cc * 2.2 + cd * 2.8) * 0.9,
                eff_res_score: cc * 2.2 + cd * 2.8,
                price_div: price,
                source_query: "rg_minion_dualcrit_q60".into(),
                ..Default::default()
            });
        }

        let val = LiveSurfaceValuator::from_surface(LiveSlotSurface {
            slot_key: "Ring".into(),
            slot_id: SLOT_RING,
            listings,
            ..Default::default()
        });

        // Verify T1 Q0 Breach Ring (`41% CC, 30% CD`) projected to Q60 (`65% CC, 48% CD`) instead
        // of being skipped by old `> 36.0 / > 25.0` caps!
        let t1_l = val
            .surface()
            .listings
            .iter()
            .find(|l| l.id == "q0b_4")
            .unwrap();
        assert!(
            t1_l.minion_crit_chance >= 64.0 && t1_l.minion_crit_damage >= 47.0,
            "T1 Q0 Breach Ring (41/30) must project to Q60 (65/48), got {}/{}",
            t1_l.minion_crit_chance,
            t1_l.minion_crit_damage
        );

        // Mid-roll Q60 Breach Ring (Storm Whorl / Fate Coil: 56% CC, 32% CD) must anchor near
        // the 3d..17d mid-roll Q60 comps instead of exploding to 50d..80d!
        let tok_breach = pack_mod(0, FAM_CRAFTED_CHASE, 1, 72, 20, FLG_CRAFTED | FLG_FRAC);
        let tok_cc = pack_mod(1, FAM_CRIT_CHANCE, 1, 58, 11, 0);
        let tok_cd = pack_mod(1, FAM_CRIT_MULTI, 1, 45, 6, 0);
        let mut meta = ItemMeta {
            slot_id: SLOT_RING,
            ilvl: 81,
            is_breach_ring: true,
            quality: 60,
            actual_quality: 60,
            ..Default::default()
        };
        meta.root_mod_minion_scores[0] = (tok_cc, 56.0 * 2.2);
        meta.root_mod_minion_stats[0] = (MINION_KIND_CRIT_CHANCE, 56.0);
        meta.root_mod_minion_scores[1] = (tok_cd, 32.0 * 2.8);
        meta.root_mod_minion_stats[1] = (MINION_KIND_CRIT_DAMAGE, 32.0);
        let st = CraftState::from_slice(&[tok_breach, tok_cc, tok_cd]);
        let (_, v_mid) = val
            .eval_state_checked(&st, &meta)
            .expect("mid-roll Q60 Breach Ring eval");
        assert!(
            (3.0..=22.0).contains(&v_mid),
            "Mid-roll Q60 Breach Ring (56/32) must anchor near real 3d..17d floor (got {v_mid:.2}d)!"
        );
    }
}
