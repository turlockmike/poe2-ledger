//! V3 Unified Live Pricer (`poe2-merchant`): combines Stage A `poe2price -m` (normalized
//! `Ctrl+Alt+C` + unfinished `Q0`/empty-socket defence projection) with Stage B gated 2-step
//! auto-relaxing live Trade2 comps (`live_comps::fetch_live_comps_auto`) and Unique roll-filtered
//! comps (`unique_rolls` + `fetch_unique_high_roll_comps`).
//!
//! Zero personal paths, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::brief::live_comp_input_from_parsed;
use crate::history::hash_item_text;
use crate::live_comps::{
    LIVE_COMPS_CACHE_TTL_SECS, LiveCompsResult, PriceReliability, build_live_comp_search_query,
    build_relaxed_live_comp_search_query, fetch_live_comps_auto, fetch_unique_high_roll_comps,
    is_chase_implicit_base, lookup_cached_live_comps, lookup_cached_unique_high_roll_comps,
};
use crate::local_model::{
    ModelObservationRecord, append_model_observation, extract_model_features,
    load_local_factor_model_cached, load_model_overrides_cached, update_local_factor_model_locked,
};
use crate::paths::live_comps_cache_path;
use crate::poe2price::{
    Poe2PriceEstimate, fetch_poe2price_batch, fetch_poe2price_estimate,
    normalize_ctrl_alt_c_for_poe2price, project_unfinished_defences_for_poe2price,
};
use crate::unique_rolls::analyze_unique_rolls;
use anyhow::Result;
use chrono::Utc;
use poe2_craft_solver::{
    ItemMeta, ParsedItem, Poe2Db, is_attack_weapon_slot, parse_poe2_item, projected_defences,
    state_from_parsed,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Primary valuation source selected by the V3 Unified Live Pricer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3PriceSource {
    /// Reconciled live Trade2 comps + `poe2price -m` model.
    LiveCompsAndMl,
    /// Roll-filtered live Trade2 comps for a `Rarity: Unique` item.
    LiveUnique,
    /// High-confidence `< 2ms` self-learning local factor model (`local_factor_model.json`).
    LocalModel,
    /// Normalized/projected `poe2price -m` prior (offline, gated skip, or live comps unavailable).
    #[default]
    MlPrior,
    /// Low-value vendor trash (fast-path skip, zero Trade2 calls).
    Vendor,
    /// Pricer unavailable, rate-limited (HTTP 429), or offline with no cached estimate/live comps.
    Unavailable,
}

impl V3PriceSource {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::LiveCompsAndMl => "LiveCompsAndMl",
            Self::LiveUnique => "LiveUnique",
            Self::LocalModel => "LocalModel",
            Self::MlPrior => "MlPrior",
            Self::Vendor => "Vendor",
            Self::Unavailable => "Unavailable",
        }
    }
}

impl std::fmt::Display for V3PriceSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Input parameters for [`price_item_v3`].
#[derive(Clone, Debug)]
pub struct V3PriceRequest {
    pub item_text: String,
    pub league: String,
    pub league_dir: PathBuf,
    pub chaos_per_div: f64,
    pub ex_per_div: f64,
    /// Permit Stage B live Trade2 comp lookups when [`should_auto_fetch_live_comps`] triggers.
    pub allow_live_comps: bool,
    /// Offline mode: use `<1ms` disk caches only, zero subprocess/network calls on cache miss.
    pub offline: bool,
    /// Bypass ephemeral disk caches (`poe2price_cache.json` and `live_comps_cache.json`).
    pub no_cache: bool,
    /// Optional `POESESSID` cookie for authenticated Trade2 `/fetch` budget (`45/305s`).
    pub poesessid: Option<String>,
    /// Optional explicit `poe2price` binary path override (primarily for CLI/tests).
    pub poe2price_bin: Option<PathBuf>,
    /// Optional pre-parsed [`ParsedItem`] so callers that already parsed do not re-parse.
    pub parsed: Option<ParsedItem>,
    /// Optional pre-computed finishing cost in Divines (Q20 + Greater Iron Runes + Artificer's Orbs).
    /// When `None`, estimated conservatively from `chaos_per_div` + missing quality/sockets/runes.
    pub finishing_cost_div: Option<f64>,
}

impl V3PriceRequest {
    /// Construct a standard online V3 pricing request with sensible defaults.
    pub fn new(
        item_text: impl Into<String>,
        league: impl Into<String>,
        league_dir: PathBuf,
        chaos_per_div: f64,
        ex_per_div: f64,
    ) -> Self {
        Self {
            item_text: item_text.into(),
            league: league.into(),
            league_dir,
            chaos_per_div,
            ex_per_div,
            allow_live_comps: true,
            offline: false,
            no_cache: false,
            poesessid: None,
            poe2price_bin: None,
            parsed: None,
            finishing_cost_div: None,
        }
    }
}

/// Unified V3 pricing verdict combining Stage A (`poe2price -m` normalized/projected) and Stage B
/// (gated live Trade2 comps).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct V3PriceVerdict {
    pub fair_div: f64,
    pub fast_div: f64,
    pub as_is_ml_div: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projected_ml_div: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ml_estimate: Option<Poe2PriceEstimate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_comps: Option<LiveCompsResult>,
    pub source: V3PriceSource,
    pub reliability: PriceReliability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projected_es: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_es: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unfinished_finish_note: Option<String>,
    pub elapsed_ms: u64,
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

fn first_number_in_str(s: &str) -> Option<f64> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Ok(v) = s[start..i].parse::<f64>() {
                return Some(v);
            }
        }
        i += 1;
    }
    None
}

fn has_high_plus_skill_mod(parsed: &ParsedItem) -> bool {
    for m in &parsed.mods {
        let low = m.text.to_ascii_lowercase();
        if !low.contains("level of all ") || !low.contains(" skills") {
            continue;
        }
        if let Some(raw_val) = first_number_in_str(&low) {
            let eff = if m.quality_inc_pct > 0 {
                (raw_val * (1.0 + (m.quality_inc_pct as f64) * 0.01)).floor()
            } else {
                raw_val
            };
            if eff >= 3.0 {
                return true;
            }
        }
    }
    false
}

/// Decide whether an item warrants an automatic Stage B Live Trade2 comp lookup.
///
/// Returns `true` when ANY of the following holds:
/// - `ml_div >= 0.50` (meaningful value)
/// - `ml_conf < 60` (low ML confidence or unavailable ML estimate)
/// - `parsed.sockets >= 2` (exceptional 2S/3S craft/endgame base)
/// - `parsed.quality >= 34` (catalyzed Q34+ Amulet / Q40-60 Breach Ring)
/// - `parsed.fractured_item` (fractured / Forgemark / Bloodmark item)
/// - [`is_chase_implicit_base`] (`Unset Ring`, `Breach Ring`, `Solar Amulet`, `Gold Amulet`,
///   `Gold Ring`, `Amethyst Ring`, `Mnemonic Ring`)
/// - Any `+3` / `+4` (or higher) skill level modifier
///
/// Clear vendor trash (`ml_div < 0.50 && ml_conf >= 60` on a plain base) returns `false` so it
/// prices in `~50ms` with `0` Trade2 calls.
pub fn should_auto_fetch_live_comps(parsed: &ParsedItem, ml_div: f64, ml_conf: u32) -> bool {
    if !ml_div.is_finite() || ml_div >= 0.50 || ml_conf < 60 {
        return true;
    }
    if parsed.sockets >= 2 || parsed.quality >= 34 || parsed.fractured_item {
        return true;
    }
    if is_chase_implicit_base(&parsed.base_type) {
        return true;
    }
    if has_high_plus_skill_mod(parsed) {
        return true;
    }
    false
}

/// Reconcile Stage A (`poe2price -m`) and Stage B (live Trade2 comps) into `(fair_div, fast_div,
/// source, reliability)`.
///
/// - **High/Moderate live comps (`comp_count >= 4 && reliability != Low`)**: anchor directly to
///   live Trade2 (`fair = 0.60 * q25 + 0.40 * median`, `fast = q25.min(floor * 1.15)`), never
///   allowing a wild ML outlier to override live Trade2.
/// - **Sparse live comps (`1..=3` listings or `Low` reliability)**: log-blend live anchor with ML
///   (`0.55 * ln(live) + 0.45 * ln(ml)`), clamped within sane bounds of live floor/high.
/// - **Offline / no live comps**: fall back cleanly to ML prior (`fair = ml`, `fast = (ml * 0.78).max(low)`),
///   `Vendor` ONLY when an ML estimate was actually received (`0 < ml < 0.08d && conf >= 60`), or
///   `Unavailable` when `ml <= 0` and no live comps exist (rate-limited, offline, or missing binary).
pub fn reconcile_v3_price(
    ml_div: f64,
    ml_low_div: f64,
    _ml_high_div: f64,
    ml_conf: u32,
    live_comps: Option<&LiveCompsResult>,
    is_unique: bool,
) -> (f64, f64, V3PriceSource, PriceReliability) {
    let eff_ml = if ml_div.is_finite() && ml_div > 0.0 {
        ml_div
    } else {
        0.0
    };
    let eff_ml_low = if ml_low_div.is_finite() && ml_low_div > 0.0 {
        ml_low_div
    } else {
        0.0
    };

    if let Some(lc) = live_comps
        && lc.comp_count > 0
    {
        let floor = lc.floor_div.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0);
        let q25 = lc.q25_div.filter(|v| v.is_finite() && *v > 0.0).unwrap_or(floor);
        let median = lc
            .median_div
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(q25);
        let q75 = lc
            .q75_div
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(median);
        let src = if is_unique {
            V3PriceSource::LiveUnique
        } else {
            V3PriceSource::LiveCompsAndMl
        };

        let eff_rel = if lc.stale {
            PriceReliability::Low
        } else {
            lc.reliability
        };
        if !lc.stale && lc.comp_count >= 4 && eff_rel != PriceReliability::Low && median > 0.0 {
            let fair_raw = if q25 > 0.0 && median >= q25 {
                0.60 * q25 + 0.40 * median
            } else {
                median
            };
            let fast_cap = if floor > 0.0 {
                q25.min(floor * 1.15)
            } else {
                q25
            };
            let fast_raw = if fast_cap > 0.0 {
                fast_cap.min(fair_raw)
            } else {
                fair_raw * 0.85
            };
            return (round_4dp(fair_raw), round_4dp(fast_raw), src, eff_rel);
        }

        // Sparse (1..=3 comps), stale 429 fallback, or Low reliability: log-blend live anchor with ML (clamped to sane bounds)
        let live_anchor = if median > 0.0 {
            median
        } else if q25 > 0.0 {
            q25
        } else {
            floor
        };
        if live_anchor > 0.0 {
            let fair_raw = if !is_unique && eff_ml > 0.0 {
                let blended = (0.55 * live_anchor.ln() + 0.45 * eff_ml.ln()).exp();
                let lo_bound = if floor > 0.0 {
                    (floor * 0.55).min(live_anchor * 0.60)
                } else {
                    live_anchor * 0.55
                };
                let hi_bound = (q75.max(live_anchor) * 1.80).max(live_anchor * 1.60);
                blended.clamp(lo_bound, hi_bound)
            } else {
                live_anchor
            };
            let fast_raw = if floor > 0.0 {
                (fair_raw * 0.82).min(floor * 1.05).min(fair_raw)
            } else {
                fair_raw * 0.80
            };
            return (round_4dp(fair_raw), round_4dp(fast_raw), src, eff_rel);
        }
    }

    // Offline or live comps unavailable -> normalized/projected ML prior
    if eff_ml > 0.0 {
        let fair_raw = eff_ml;
        let fast_raw = (eff_ml * 0.78).max(eff_ml_low).min(fair_raw);
        if !is_unique && eff_ml < 0.08 && ml_conf >= 60 {
            return (
                round_4dp(fair_raw),
                round_4dp(fast_raw),
                V3PriceSource::Vendor,
                PriceReliability::Low,
            );
        }
        let rel = if ml_conf >= 75 {
            PriceReliability::Moderate
        } else {
            PriceReliability::Low
        };
        return (
            round_4dp(fair_raw),
            round_4dp(fast_raw),
            V3PriceSource::MlPrior,
            rel,
        );
    }

    (0.0, 0.0, V3PriceSource::Unavailable, PriceReliability::Low)
}

fn estimate_simple_finish_cost_div(parsed: &ParsedItem, meta: &ItemMeta, chaos_per_div: f64) -> f64 {
    if parsed.corrupted {
        return 0.0;
    }
    let cpd = if chaos_per_div.is_finite() && chaos_per_div > 0.0 {
        chaos_per_div
    } else {
        25.0
    };
    let missing_q = 20u8.saturating_sub(parsed.quality) as f64;
    let missing_socks = meta.sockets.saturating_sub(parsed.sockets) as f64;
    let eff_iron_socks = meta
        .sockets
        .saturating_sub(meta.astrids_rune_sockets);
    let filled_iron = if parsed.filled_iron_rune_sockets > 0 {
        parsed.filled_iron_rune_sockets
    } else if parsed.rune_es_inc > 0 || parsed.rune_phys_inc > 0 {
        parsed
            .filled_rune_sockets
            .saturating_sub(meta.astrids_rune_sockets)
    } else {
        0
    }
    .min(eff_iron_socks);
    let missing_runes = eff_iron_socks.saturating_sub(filled_iron) as f64;
    // Conservative chaos equivalents (~0.08c/Scrap, ~0.5c/Greater Iron Rune, ~0.5c/Artificer's Orb)
    let cost_c = missing_q * 0.08 + missing_runes * 0.5 + missing_socks * 0.5;
    round_4dp(cost_c / cpd)
}

/// Intermediate output from Stage A ([`stage_a_price_item_v3`]), containing the parsed item
/// state and preliminary ML-only [`V3PriceVerdict`] ready for immediate progressive display
/// while [`finish_stage_b_live_comps`] runs in parallel with Stage C craft evaluation.
#[derive(Clone, Debug)]
pub struct StageAPriceResult {
    pub parsed: ParsedItem,
    pub is_unique: bool,
    pub preliminary_verdict: V3PriceVerdict,
    started_at: Instant,
}

/// Run ONLY Stage A of the V3 Unified Live Pricer: parse item + normalized `poe2price -m`
/// (plus parallel projected `Q20 + Greater Iron Rune` `poe2price -m` when unfinished).
///
/// Makes **zero** Trade2 network calls (`~150ms` uncached, `0ms` cached) and produces a
/// preliminary [`V3PriceVerdict`] suitable for instant progressive HUD rendering before
/// [`finish_stage_b_live_comps`] reconciles live Trade2 comparables.
pub fn stage_a_price_item_v3(req: &V3PriceRequest) -> Result<StageAPriceResult> {
    let t0 = Instant::now();
    let parsed = match req.parsed.clone() {
        Some(p) => p,
        None => {
            let pdb = Poe2Db::default();
            parse_poe2_item(&req.item_text, &pdb)
                .map_err(|e| anyhow::anyhow!("Failed to parse PoE2 item: {e}"))?
        }
    };

    // Unique item Stage A path (ML estimate + roll check, zero Trade2 calls)
    if parsed.rarity.eq_ignore_ascii_case("Unique") {
        let _roll_report = analyze_unique_rolls(&req.item_text);
        let ml_est = fetch_poe2price_estimate(
            &req.item_text,
            &req.league,
            &req.league_dir,
            req.ex_per_div,
            req.offline,
            req.no_cache,
            req.poe2price_bin.as_deref(),
        )
        .ok()
        .flatten();
        let as_is_ml_div = ml_est.as_ref().map_or(0.0, |e| e.price_div);
        let ml_low = ml_est.as_ref().map_or(0.0, |e| e.low_div);
        let ml_high = ml_est.as_ref().map_or(0.0, |e| e.high_div);
        let ml_conf = ml_est.as_ref().map_or(0, |e| e.confidence);
        let (fair_div, fast_div, source, reliability) =
            reconcile_v3_price(as_is_ml_div, ml_low, ml_high, ml_conf, None, true);

        let preliminary_verdict = V3PriceVerdict {
            fair_div,
            fast_div,
            as_is_ml_div,
            projected_ml_div: None,
            ml_estimate: ml_est,
            live_comps: None,
            source,
            reliability,
            projected_es: None,
            observed_es: (parsed.energy_shield > 0).then_some(parsed.energy_shield),
            unfinished_finish_note: None,
            elapsed_ms: t0.elapsed().as_millis() as u64,
        };
        return Ok(StageAPriceResult {
            parsed,
            is_unique: true,
            preliminary_verdict,
            started_at: t0,
        });
    }

    // Rare / Magic / Normal Stage A path
    let (root, meta) = state_from_parsed(&parsed);
    let is_atk_weapon = is_attack_weapon_slot(meta.slot_id);
    let (proj_a, proj_b, proj_c) = projected_defences(&root, &meta, false);
    let observed_es = (!is_atk_weapon && parsed.energy_shield > 0).then_some(parsed.energy_shield);
    let projected_es = (!is_atk_weapon && proj_a > 0).then_some(proj_a);

    // Stage A: Local Factor Model (<0.2ms fast path for confident <5d items) with poe2price -m backup
    let proj_text_opt = project_unfinished_defences_for_poe2price(&req.item_text, &parsed);
    let local_model = load_local_factor_model_cached(&req.league_dir, &req.league);
    let overrides = load_model_overrides_cached(&req.league_dir);

    let local_as_is = local_model.predict_item_local(
        &overrides,
        &parsed.slot_key,
        &parsed.base_type,
        &req.item_text,
        &parsed,
        req.ex_per_div,
    );
    let proj_parsed_opt: Option<ParsedItem> = proj_text_opt.as_ref().map(|_| {
        let mut pp = parsed.clone();
        pp.quality = pp.quality.max(20);
        pp.sockets = pp.sockets.max(meta.sockets);
        if !is_atk_weapon {
            if pp.energy_shield > 0 || meta.base_es > 0 {
                pp.energy_shield = proj_a.max(pp.energy_shield);
            }
            if pp.evasion > 0 || meta.base_ev > 0 {
                pp.evasion = proj_b.max(pp.evasion);
            }
            if pp.armour > 0 || meta.base_ar > 0 {
                pp.armour = proj_c.max(pp.armour);
            }
        }
        pp
    });
    let local_proj_opt = proj_text_opt.as_deref().zip(proj_parsed_opt.as_ref()).map(
        |(pt, pp)| {
            local_model.predict_item_local(
                &overrides,
                &pp.slot_key,
                &pp.base_type,
                pt,
                pp,
                req.ex_per_div,
            )
        },
    );

    // Native Local-First Stage A:
    // Use our own calibrated `LocalFactorModel` (trained from real Trade2 listings, live comps,
    // and completed Ange sales) as the PRIMARY pricer whenever it has learned coverage for this
    // slot (`confidence >= 30 && price_div > 0.0`). External `poe2price` is strictly an optional
    // fallback for completely untrained slots when its circuit-breaker is closed.
    const NATIVE_LOCAL_MIN_CONF: u32 = 30;
    let as_is_local_ok = !req.no_cache
        && local_as_is.price_div.is_finite()
        && local_as_is.price_div > 0.0
        && (local_as_is.confidence >= NATIVE_LOCAL_MIN_CONF
            || crate::poe2price::is_poe2price_circuit_open()
            || req.offline);
    let proj_local_ok = local_proj_opt.as_ref().is_none_or(|lp| {
        lp.price_div.is_finite()
            && lp.price_div > 0.0
            && (lp.confidence >= NATIVE_LOCAL_MIN_CONF
                || crate::poe2price::is_poe2price_circuit_open()
                || req.offline)
    });

    let item_title = if parsed.name.trim().is_empty() {
        parsed.base_type.clone()
    } else {
        format!("{}, {}", parsed.name.trim(), parsed.base_type.trim())
    };
    let norm_hash = hash_item_text(&normalize_ctrl_alt_c_for_poe2price(&req.item_text));

    let (as_is_est, proj_est, used_local_model) = if as_is_local_ok && proj_local_ok {
        let as_is_e = local_as_is.to_poe2price_estimate(
            &req.league,
            &norm_hash,
            &item_title,
            req.ex_per_div,
        );
        let proj_e = local_proj_opt.as_ref().zip(proj_text_opt.as_deref()).map(
            |(lp, pt)| {
                lp.to_poe2price_estimate(
                    &req.league,
                    &hash_item_text(pt),
                    &item_title,
                    req.ex_per_div,
                )
            },
        );
        (Some(as_is_e), proj_e, true)
    } else {
        let (as_is, proj) = if let Some(pt) = proj_text_opt.as_deref() {
            let mut batch = fetch_poe2price_batch(
                &[req.item_text.as_str(), pt],
                &req.league,
                &req.league_dir,
                req.ex_per_div,
                req.offline,
                req.no_cache,
                req.poe2price_bin.as_deref(),
            );
            let proj = batch.pop().flatten();
            let as_is = batch.pop().flatten();
            (as_is, proj)
        } else {
            let as_is = fetch_poe2price_estimate(
                &req.item_text,
                &req.league,
                &req.league_dir,
                req.ex_per_div,
                req.offline,
                req.no_cache,
                req.poe2price_bin.as_deref(),
            )
            .ok()
            .flatten();
            (as_is, None)
        };

        // Online teacher update: learn immediately from fresh (non-cached) poe2price -m estimates
        // using cross-process locked read-modify-write so concurrent Stage B/C updates never clobber.
        let now_s = now_epoch_secs();
        let fresh_as_is = as_is.as_ref().filter(|est| !est.from_cache);
        let fresh_proj = match (&proj, proj_text_opt.as_deref(), proj_parsed_opt.as_ref()) {
            (Some(pest), Some(pt), Some(pp)) if !pest.from_cache => Some((pest, pt, pp)),
            _ => None,
        };
        if fresh_as_is.is_some() || fresh_proj.is_some() {
            if let Err(err) =
                update_local_factor_model_locked(&req.league_dir, &req.league, |model| {
                    let mut changed = false;
                    if let Some(est) = fresh_as_is {
                        model.observe_poe2price(&parsed.slot_key, &parsed.base_type, est, now_s);
                        model.observe_neutral_item_features(
                            &parsed.slot_key,
                            &req.item_text,
                            &parsed,
                            est,
                            now_s,
                        );
                        changed = true;
                    }
                    if let Some((pest, pt, pp)) = fresh_proj {
                        model.observe_poe2price(&pp.slot_key, &pp.base_type, pest, now_s);
                        model.observe_neutral_item_features(&pp.slot_key, pt, pp, pest, now_s);
                        changed = true;
                    }
                    changed
                })
            {
                eprintln!("[poe2-merchant] warning: failed to save Stage A local model update: {err}");
            }
            if let Some(est) = fresh_as_is {
                let mod_keys: Vec<String> = extract_model_features(&req.item_text, &parsed)
                    .into_iter()
                    .map(|(k, _)| k)
                    .collect();
                if let Err(err) = append_model_observation(
                    &req.league_dir,
                    &ModelObservationRecord {
                        timestamp_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                        item_hash: norm_hash.clone(),
                        slot_key: parsed.slot_key.clone(),
                        base_type: parsed.base_type.clone(),
                        item_name: item_title.clone(),
                        local_pred_ex: (local_as_is.price_ex > 0.0).then_some(local_as_is.price_ex),
                        local_conf: local_as_is.confidence,
                        poe2price_ex: Some(est.price_ex),
                        live_comps_fair_ex: None,
                        live_comps_count: 0,
                        mod_keys,
                    },
                ) {
                    eprintln!("[poe2-merchant] warning: failed to append Stage A model observation: {err}");
                }
            }
        }

        // Graceful fallback: if external `poe2price` failed / returned 403 Blocked / 429,
        // ALWAYS fall back to our own native `LocalFactorModel` prediction instead of returning
        // `Unavailable` (preserving its honest confidence score!).
        let mut fell_back_to_local = false;
        let final_as_is = match as_is {
            Some(est) => Some(est),
            None if local_as_is.price_div.is_finite() && local_as_is.price_div > 0.0 => {
                fell_back_to_local = true;
                Some(local_as_is.to_poe2price_estimate(
                    &req.league,
                    &norm_hash,
                    &item_title,
                    req.ex_per_div,
                ))
            }
            None => None,
        };
        let final_proj = match proj {
            Some(est) => Some(est),
            None => local_proj_opt
                .as_ref()
                .zip(proj_text_opt.as_deref())
                .filter(|(lp, _)| lp.price_div.is_finite() && lp.price_div > 0.0)
                .map(|(lp, pt)| {
                    fell_back_to_local = true;
                    lp.to_poe2price_estimate(
                        &req.league,
                        &hash_item_text(pt),
                        &item_title,
                        req.ex_per_div,
                    )
                }),
        };

        (final_as_is, final_proj, fell_back_to_local)
    };
    let as_is_ml_div = as_is_est.as_ref().map_or(0.0, |e| e.price_div);
    let projected_ml_div = proj_est.as_ref().map(|e| e.price_div);

    let finish_cost_div = req
        .finishing_cost_div
        .unwrap_or_else(|| estimate_simple_finish_cost_div(&parsed, &meta, req.chaos_per_div));
    let eff_epd = if req.ex_per_div.is_finite() && req.ex_per_div > 0.0 {
        req.ex_per_div
    } else {
        250.0
    };

    let mut unfinished_finish_note: Option<String> = None;
    let chosen_ml: Option<Poe2PriceEstimate> = match (as_is_est, proj_est) {
        (Some(as_is), Some(mut proj)) => {
            let net_proj = round_4dp((proj.price_div - finish_cost_div).max(0.0));
            if let (Some(obs), Some(pes)) = (observed_es, projected_es)
                && pes > obs
            {
                let gain = round_4dp((net_proj - as_is.price_div).max(0.0));
                unfinished_finish_note = Some(format!(
                    "Unfinished Q{} {}S ({obs} -> {pes} ES after Q20 + Iron): proj {:.2}d (net +{:.2}d after {:.2}d finish)",
                    parsed.quality, parsed.sockets, proj.price_div, gain, finish_cost_div
                ));
            }
            if net_proj > as_is.price_div {
                proj.price_div = net_proj;
                proj.low_div = round_4dp((proj.low_div - finish_cost_div).max(0.0));
                proj.high_div = round_4dp((proj.high_div - finish_cost_div).max(0.0));
                proj.price_ex = round_4dp(proj.price_div * eff_epd);
                proj.low_ex = round_4dp(proj.low_div * eff_epd);
                proj.high_ex = round_4dp(proj.high_div * eff_epd);
                Some(proj)
            } else {
                Some(as_is)
            }
        }
        (None, Some(mut proj)) => {
            let net_proj = round_4dp((proj.price_div - finish_cost_div).max(0.0));
            if let (Some(obs), Some(pes)) = (observed_es, projected_es)
                && pes > obs
            {
                unfinished_finish_note = Some(format!(
                    "Unfinished Q{} {}S ({obs} -> {pes} ES after Q20 + Iron): proj {:.2}d (net {:.2}d)",
                    parsed.quality, parsed.sockets, proj.price_div, net_proj
                ));
            }
            proj.price_div = net_proj;
            proj.low_div = round_4dp((proj.low_div - finish_cost_div).max(0.0));
            proj.high_div = round_4dp((proj.high_div - finish_cost_div).max(0.0));
            proj.price_ex = round_4dp(proj.price_div * eff_epd);
            proj.low_ex = round_4dp(proj.low_div * eff_epd);
            proj.high_ex = round_4dp(proj.high_div * eff_epd);
            Some(proj)
        }
        (as_is, None) => {
            if proj_text_opt.is_some()
                && let (Some(obs), Some(pes)) = (observed_es, projected_es)
                && pes > obs
            {
                unfinished_finish_note = Some(format!(
                    "Unfinished Q{} {}S ({obs} -> {pes} ES after Q20 + Iron)",
                    parsed.quality, parsed.sockets
                ));
            }
            as_is
        }
    };

    let eff_ml_div = chosen_ml.as_ref().map_or(0.0, |e| e.price_div);
    let eff_ml_low = chosen_ml.as_ref().map_or(0.0, |e| e.low_div);
    let eff_ml_high = chosen_ml.as_ref().map_or(0.0, |e| e.high_div);
    let eff_ml_conf = chosen_ml.as_ref().map_or(0, |e| e.confidence);

    let (fair_div, fast_div, mut source, reliability) =
        reconcile_v3_price(eff_ml_div, eff_ml_low, eff_ml_high, eff_ml_conf, None, false);
    if used_local_model && source == V3PriceSource::MlPrior {
        source = V3PriceSource::LocalModel;
    }

    let preliminary_verdict = V3PriceVerdict {
        fair_div,
        fast_div,
        as_is_ml_div,
        projected_ml_div,
        ml_estimate: chosen_ml,
        live_comps: None,
        source,
        reliability,
        projected_es,
        observed_es,
        unfinished_finish_note,
        elapsed_ms: t0.elapsed().as_millis() as u64,
    };

    Ok(StageAPriceResult {
        parsed,
        is_unique: false,
        preliminary_verdict,
        started_at: t0,
    })
}

/// Complete Stage B of the V3 Unified Live Pricer: run gated live Trade2 comp lookup
/// (`fetch_live_comps_auto` for Rares/Magics/Normals or `fetch_unique_high_roll_comps` for
/// Uniques) and reconcile with the Stage A ML estimate into the final [`V3PriceVerdict`].
pub fn finish_stage_b_live_comps(
    req: &V3PriceRequest,
    stage_a: StageAPriceResult,
) -> Result<V3PriceVerdict> {
    let StageAPriceResult {
        parsed,
        is_unique,
        mut preliminary_verdict,
        started_at,
    } = stage_a;

    if is_unique {
        let live_comps = if req.allow_live_comps {
            if req.offline {
                lookup_cached_unique_high_roll_comps(&req.item_text, &req.league, &req.league_dir)
            } else {
                fetch_unique_high_roll_comps(
                    &req.item_text,
                    &req.league,
                    &req.league_dir,
                    req.chaos_per_div,
                    req.ex_per_div,
                    req.no_cache,
                    req.poesessid.as_deref(),
                )
                .ok()
            }
        } else if !req.no_cache && live_comps_cache_path(&req.league_dir).is_file() {
            // Instant (<1ms) disk-cache reuse with ZERO Trade2 network calls when live fetch is deferred
            lookup_cached_unique_high_roll_comps(&req.item_text, &req.league, &req.league_dir)
        } else {
            None
        };
        let ml_est = preliminary_verdict.ml_estimate.as_ref();
        let as_is_ml_div = ml_est.map_or(0.0, |e| e.price_div);
        let ml_low = ml_est.map_or(0.0, |e| e.low_div);
        let ml_high = ml_est.map_or(0.0, |e| e.high_div);
        let ml_conf = ml_est.map_or(0, |e| e.confidence);
        let (fair_div, fast_div, source, reliability) = reconcile_v3_price(
            as_is_ml_div,
            ml_low,
            ml_high,
            ml_conf,
            live_comps.as_ref(),
            true,
        );

        preliminary_verdict.fair_div = fair_div;
        preliminary_verdict.fast_div = fast_div;
        preliminary_verdict.live_comps = live_comps;
        preliminary_verdict.source = source;
        preliminary_verdict.reliability = reliability;
        preliminary_verdict.elapsed_ms = started_at.elapsed().as_millis() as u64;
        return Ok(preliminary_verdict);
    }

    let eff_ml_div = preliminary_verdict
        .ml_estimate
        .as_ref()
        .map_or(0.0, |e| e.price_div);
    let eff_ml_low = preliminary_verdict
        .ml_estimate
        .as_ref()
        .map_or(0.0, |e| e.low_div);
    let eff_ml_high = preliminary_verdict
        .ml_estimate
        .as_ref()
        .map_or(0.0, |e| e.high_div);
    let eff_ml_conf = preliminary_verdict
        .ml_estimate
        .as_ref()
        .map_or(0, |e| e.confidence);

    // Stage B: Gated Live Trade2 Comps (with 2-step auto-relaxation).
    // When `allow_live_comps == false` (instant Ctrl+C mode), still reuse any fresh on-disk
    // `live_comps_cache.json` entry in <1ms with ZERO Trade2 network calls!
    let live_comps = if should_auto_fetch_live_comps(&parsed, eff_ml_div, eff_ml_conf) {
        let cache_path = live_comps_cache_path(&req.league_dir);
        if req.allow_live_comps {
            let mut lc_input = live_comp_input_from_parsed(&parsed, &req.league);
            if let Some(ref est) = preliminary_verdict.ml_estimate {
                lc_input.mod_factors = est.as_factor_pairs();
            }
            if req.offline {
                let now_s = now_epoch_secs();
                let tight = build_live_comp_search_query(&lc_input);
                lookup_cached_live_comps(
                    &cache_path,
                    &tight.query_hash,
                    now_s,
                    LIVE_COMPS_CACHE_TTL_SECS,
                )
                .or_else(|| {
                    let relaxed = build_relaxed_live_comp_search_query(&lc_input);
                    lookup_cached_live_comps(
                        &cache_path,
                        &relaxed.query_hash,
                        now_s,
                        LIVE_COMPS_CACHE_TTL_SECS,
                    )
                })
            } else {
                fetch_live_comps_auto(
                    &lc_input,
                    &req.league_dir,
                    req.chaos_per_div,
                    req.ex_per_div,
                    req.no_cache,
                    req.poesessid.as_deref(),
                )
                .ok()
            }
        } else if !req.no_cache && cache_path.is_file() {
            let mut lc_input = live_comp_input_from_parsed(&parsed, &req.league);
            if let Some(ref est) = preliminary_verdict.ml_estimate {
                lc_input.mod_factors = est.as_factor_pairs();
            }
            let now_s = now_epoch_secs();
            let tight = build_live_comp_search_query(&lc_input);
            lookup_cached_live_comps(
                &cache_path,
                &tight.query_hash,
                now_s,
                LIVE_COMPS_CACHE_TTL_SECS,
            )
            .or_else(|| {
                let relaxed = build_relaxed_live_comp_search_query(&lc_input);
                lookup_cached_live_comps(
                    &cache_path,
                    &relaxed.query_hash,
                    now_s,
                    LIVE_COMPS_CACHE_TTL_SECS,
                )
            })
        } else {
            None
        }
    } else {
        None
    };

    let was_local_model = preliminary_verdict.source == V3PriceSource::LocalModel;
    let (fair_div, fast_div, mut source, reliability) = reconcile_v3_price(
        eff_ml_div,
        eff_ml_low,
        eff_ml_high,
        eff_ml_conf,
        live_comps.as_ref(),
        false,
    );
    if was_local_model && source == V3PriceSource::MlPrior {
        source = V3PriceSource::LocalModel;
    }

    // Online teacher update from fresh high/moderate-reliability live Trade2 comps
    if let Some(ref lc) = live_comps
        && !lc.from_cache
        && !lc.stale
        && lc.comp_count >= 4
        && lc.reliability != PriceReliability::Low
        && fair_div.is_finite()
        && fair_div > 0.0
    {
        let epd = if req.ex_per_div.is_finite() && req.ex_per_div > 0.0 {
            req.ex_per_div
        } else {
            250.0
        };
        let live_fair_ex = fair_div * epd;
        let now_s = now_epoch_secs();
        let overrides = load_model_overrides_cached(&req.league_dir);
        let mut prior_pred_ex = 0.0f64;
        let mut prior_conf = 0u32;
        let mut observed_live = false;
        if let Err(err) =
            update_local_factor_model_locked(&req.league_dir, &req.league, |model| {
                let prior = model.predict_item_local(
                    &overrides,
                    &parsed.slot_key,
                    &parsed.base_type,
                    &req.item_text,
                    &parsed,
                    epd,
                );
                prior_pred_ex = prior.price_ex;
                prior_conf = prior.confidence;
                observed_live = model.observe_live_comps(
                    &overrides,
                    &parsed.slot_key,
                    &parsed.base_type,
                    &req.item_text,
                    &parsed,
                    live_fair_ex,
                    lc.reliability,
                    lc.comp_count,
                    now_s,
                );
                observed_live
            })
        {
            eprintln!("[poe2-merchant] warning: failed to save Stage B live comps model update: {err}");
        }
        if observed_live {
            let norm_hash = hash_item_text(&normalize_ctrl_alt_c_for_poe2price(&req.item_text));
            let item_title = if parsed.name.trim().is_empty() {
                parsed.base_type.clone()
            } else {
                format!("{}, {}", parsed.name.trim(), parsed.base_type.trim())
            };
            let mod_keys: Vec<String> = extract_model_features(&req.item_text, &parsed)
                .into_iter()
                .map(|(k, _)| k)
                .collect();
            if let Err(err) = append_model_observation(
                &req.league_dir,
                &ModelObservationRecord {
                    timestamp_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                    item_hash: norm_hash,
                    slot_key: parsed.slot_key.clone(),
                    base_type: parsed.base_type.clone(),
                    item_name: item_title,
                    local_pred_ex: (prior_pred_ex > 0.0).then_some(prior_pred_ex),
                    local_conf: prior_conf,
                    poe2price_ex: (!was_local_model)
                        .then(|| preliminary_verdict.ml_estimate.as_ref().map(|e| e.price_ex))
                        .flatten(),
                    live_comps_fair_ex: Some(live_fair_ex),
                    live_comps_count: lc.comp_count,
                    mod_keys,
                },
            ) {
                eprintln!("[poe2-merchant] warning: failed to append Stage B model observation: {err}");
            }
        }
    }

    preliminary_verdict.fair_div = fair_div;
    preliminary_verdict.fast_div = fast_div;
    preliminary_verdict.live_comps = live_comps;
    preliminary_verdict.source = source;
    preliminary_verdict.reliability = reliability;
    preliminary_verdict.elapsed_ms = started_at.elapsed().as_millis() as u64;
    Ok(preliminary_verdict)
}

/// Run the V3 Unified Live Pricer end-to-end on a raw PoE2 clipboard item.
///
/// - **Uniques**: analyzes explicit roll percentiles via [`analyze_unique_rolls`] and fetches
///   roll-filtered live Trade2 comps via [`fetch_unique_high_roll_comps`] (or `<1ms` disk cache when
///   offline).
/// - **Rares / Magics / Normals**:
///   1. Stage A runs normalized `poe2price -m` (and projected `Q20 + Greater Iron Rune` `poe2price -m`
///      when unfinished, picking `max(as_is, projected - finish_cost)`).
///   2. Stage B runs gated 2-step auto-relaxing [`fetch_live_comps_auto`] using Stage A's mod
///      multipliers whenever `req.allow_live_comps && should_auto_fetch_live_comps(...)`.
///   3. Reconciles via [`reconcile_v3_price`] into a crisp [`V3PriceVerdict`].
pub fn price_item_v3(req: &V3PriceRequest) -> Result<V3PriceVerdict> {
    let stage_a = stage_a_price_item_v3(req)?;
    finish_stage_b_live_comps(req, stage_a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::hash_item_text;
    use crate::local_model::save_local_factor_model_atomic;
    use crate::live_comps::{
        LIVE_COMPS_SCHEMA_VERSION, save_cached_live_comps_atomic, unique_high_roll_query_hash,
    };
    use crate::paths::poe2price_cache_path;
    use crate::poe2price::{
        POE2PRICE_SCHEMA_VERSION, Poe2PriceModFactor, save_cached_poe2price_atomic,
    };
    use poe2_craft_solver::ParsedMod;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(label: &str) -> Self {
            let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "poe2-v3-pricer-{label}-{}-{n}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn auto_fetch_gating_skips_vendor_trash_and_enables_chase_or_uncertain_items() {
        // Clear vendor trash: plain base, 1S, Q0, not fractured, no +3 skill, ML 0.04d conf 82 -> false
        let plain_trash = ParsedItem {
            slot_key: "Ring".into(),
            base_type: "Iron Ring".into(),
            sockets: 0,
            quality: 0,
            fractured_item: false,
            ..Default::default()
        };
        assert!(!should_auto_fetch_live_comps(&plain_trash, 0.04, 82));
        assert!(!should_auto_fetch_live_comps(&plain_trash, 0.49, 60));

        // ML >= 0.50d -> true
        assert!(should_auto_fetch_live_comps(&plain_trash, 0.50, 85));
        // ML conf < 60 -> true
        assert!(should_auto_fetch_live_comps(&plain_trash, 0.05, 59));

        // 2S base -> true even with low ML & high conf
        let mut two_sock = plain_trash.clone();
        two_sock.sockets = 2;
        assert!(should_auto_fetch_live_comps(&two_sock, 0.10, 90));

        // Q34+ catalyzed item -> true
        let mut q34 = plain_trash.clone();
        q34.quality = 34;
        assert!(should_auto_fetch_live_comps(&q34, 0.10, 90));

        // Fractured item -> true
        let mut frac = plain_trash.clone();
        frac.fractured_item = true;
        assert!(should_auto_fetch_live_comps(&frac, 0.10, 90));

        // Chase implicit bases -> true
        for base in [
            "Unset Ring",
            "Breach Ring",
            "Solar Amulet",
            "Gold Amulet",
            "Gold Ring",
            "Amethyst Ring",
            "Mnemonic Ring",
        ] {
            let mut chase = plain_trash.clone();
            chase.base_type = base.into();
            assert!(
                should_auto_fetch_live_comps(&chase, 0.05, 92),
                "chase base '{base}' must trigger live comps"
            );
        }

        // +3/+4 skill mod -> true
        let mut plus_skill = plain_trash.clone();
        plus_skill.mods.push(ParsedMod {
            side: "suffix".into(),
            text: "+3 to Level of all Minion Skills".into(),
            ..Default::default()
        });
        assert!(should_auto_fetch_live_comps(&plus_skill, 0.05, 92));
    }

    #[test]
    fn reconcile_v3_price_anchors_high_reliability_blends_sparse_and_falls_back_offline() {
        // 1. High-reliability live comps (>= 4 listings, High): wild 120d ML outlier must NOT override ~10d Trade2!
        let high_lc = LiveCompsResult {
            comp_count: 9,
            floor_div: Some(8.5),
            q25_div: Some(9.5),
            median_div: Some(11.0),
            q75_div: Some(13.0),
            reliability: PriceReliability::High,
            ..Default::default()
        };
        let (fair, fast, src, rel) =
            reconcile_v3_price(120.0, 50.0, 200.0, 80, Some(&high_lc), false);
        assert_eq!(src, V3PriceSource::LiveCompsAndMl);
        assert_eq!(rel, PriceReliability::High);
        // 0.60 * 9.5 + 0.40 * 11.0 = 10.1d
        assert!((fair - 10.1).abs() < 1e-4, "expected 10.1d, got {fair}");
        // q25.min(floor * 1.15) = 9.5.min(9.775) = 9.5d
        assert!((fast - 9.5).abs() < 1e-4, "expected 9.5d, got {fast}");

        // 2. Sparse 2-comp Low reliability: log-blend 0.55 * live + 0.45 * ml, clamped cleanly
        let sparse_lc = LiveCompsResult {
            comp_count: 2,
            floor_div: Some(10.0),
            q25_div: Some(10.5),
            median_div: Some(12.0),
            q75_div: Some(13.5),
            reliability: PriceReliability::Low,
            ..Default::default()
        };
        let (fair_sp, fast_sp, src_sp, rel_sp) =
            reconcile_v3_price(20.0, 8.0, 35.0, 40, Some(&sparse_lc), false);
        assert_eq!(src_sp, V3PriceSource::LiveCompsAndMl);
        assert_eq!(rel_sp, PriceReliability::Low);
        let expected_blend = (0.55 * 12.0f64.ln() + 0.45 * 20.0f64.ln()).exp();
        assert!(
            (fair_sp - expected_blend).abs() < 0.01,
            "expected log-blend ~{expected_blend:.3}d, got {fair_sp}"
        );
        assert!(fast_sp > 0.0 && fast_sp <= fair_sp);

        // Extreme ML outlier (500d) on sparse 2-comp (10..13.5d) gets clamped to sane live ceiling (<= 1.8 * 13.5 = 24.3d)
        let (fair_clamped, _, _, _) =
            reconcile_v3_price(500.0, 200.0, 900.0, 20, Some(&sparse_lc), false);
        assert!(
            fair_clamped <= 24.31,
            "sparse blend must clamp wild ML outliers, got {fair_clamped}"
        );

        // 3. Offline ML fallback (no live comps)
        let (fair_off, fast_off, src_off, rel_off) =
            reconcile_v3_price(6.0, 4.0, 9.0, 78, None, false);
        assert_eq!(src_off, V3PriceSource::MlPrior);
        assert_eq!(rel_off, PriceReliability::Moderate);
        assert!((fair_off - 6.0).abs() < 1e-4);
        assert!((fast_off - 4.68).abs() < 1e-4);

        // 4. Clear vendor trash offline (< 0.08d, conf >= 60) -> Vendor
        let (fair_v, _, src_v, _) = reconcile_v3_price(0.03, 0.02, 0.05, 80, None, false);
        assert_eq!(src_v, V3PriceSource::Vendor);
        assert!((fair_v - 0.03).abs() < 1e-4);

        // 5. Unique with live comps -> LiveUnique
        let (fair_u, _, src_u, _) =
            reconcile_v3_price(2.0, 1.0, 4.0, 70, Some(&high_lc), true);
        assert_eq!(src_u, V3PriceSource::LiveUnique);
        assert!((fair_u - 10.1).abs() < 1e-4);

        // 6. Missing/rate-limited ML (`0.0`) with no live comps -> Unavailable (NEVER Vendor!)
        let (fair_unavail, fast_unavail, src_unavail, rel_unavail) =
            reconcile_v3_price(0.0, 0.0, 0.0, 0, None, false);
        assert_eq!(src_unavail, V3PriceSource::Unavailable);
        assert_eq!(rel_unavail, PriceReliability::Low);
        assert!((fair_unavail - 0.0).abs() < 1e-6);
        assert!((fast_unavail - 0.0).abs() < 1e-6);
    }

    #[test]
    fn price_item_v3_projects_unfinished_armour_and_uses_cached_live_comps_offline() {
        let dir = TestDir::new("e2e-offline");
        let league = "Conquerors of Wraeclast";
        let phoenix = "\
Item Class: Gloves
Rarity: Rare
Phoenix Clutches
Sirenscale Gloves
--------
Energy Shield: 170 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
+81 to maximum Energy Shield
25% increased Energy Shield
+38% to Fire Resistance";

        let pdb = Poe2Db::default();
        let parsed = parse_poe2_item(phoenix, &pdb).expect("parse Phoenix Clutches");
        let proj_text = project_unfinished_defences_for_poe2price(phoenix, &parsed)
            .expect("unfinished Q0 2S must project");

        // Seed both as-is (1.2d) and projected (8.5d) ML cache entries
        let p2p_cache = poe2price_cache_path(&dir.0);
        let now_s = now_epoch_secs();
        let seed_ml = |txt: &str, div: f64| Poe2PriceEstimate {
            schema_version: POE2PRICE_SCHEMA_VERSION,
            league: league.into(),
            item_hash: hash_item_text(txt),
            item_name: "Phoenix Clutches".into(),
            price_ex: div * 250.0,
            low_ex: div * 0.7 * 250.0,
            high_ex: div * 1.4 * 250.0,
            price_div: div,
            low_div: div * 0.7,
            high_div: div * 1.4,
            confidence: 72,
            mod_factors: vec![Poe2PriceModFactor {
                factor: 2.4,
                text: "+38% to Fire Resistance".into(),
            }],
            fetched_at_utc: "2026-12-26T00:00:00Z".into(),
            fetched_at_epoch_s: now_s,
            from_cache: false,
        };
        save_cached_poe2price_atomic(&p2p_cache, &seed_ml(phoenix, 1.2)).unwrap();
        save_cached_poe2price_atomic(&p2p_cache, &seed_ml(&proj_text, 8.5)).unwrap();

        // Seed cached live comps matching the projected input + ML mod factors
        let mut lc_inp = live_comp_input_from_parsed(&parsed, league);
        lc_inp.mod_factors = vec![("+38% to Fire Resistance".into(), 2.4)];
        let built = build_live_comp_search_query(&lc_inp);
        let lc_cache = live_comps_cache_path(&dir.0);
        save_cached_live_comps_atomic(
            &lc_cache,
            &LiveCompsResult {
                schema_version: LIVE_COMPS_SCHEMA_VERSION,
                league: league.into(),
                slot_key: parsed.slot_key.clone(),
                query_hash: built.query_hash.clone(),
                fetched_at_epoch_s: now_s,
                comp_count: 8,
                floor_div: Some(7.5),
                q25_div: Some(8.0),
                median_div: Some(9.0),
                q75_div: Some(10.5),
                reliability: PriceReliability::High,
                ..Default::default()
            },
        )
        .unwrap();

        let mut req = V3PriceRequest::new(phoenix, league, dir.0.clone(), 25.0, 250.0);
        req.offline = true;
        req.finishing_cost_div = Some(0.10);
        let verdict = price_item_v3(&req).expect("v3 price verdict");

        assert_eq!(verdict.source, V3PriceSource::LiveCompsAndMl);
        assert_eq!(verdict.reliability, PriceReliability::High);
        assert_eq!(verdict.observed_es, Some(170));
        assert!(verdict.projected_es.unwrap_or(0) > 250);
        assert!((verdict.as_is_ml_div - 1.2).abs() < 1e-4);
        assert_eq!(verdict.projected_ml_div, Some(8.5));
        assert!(verdict.unfinished_finish_note.is_some());
        // Live comps High anchor: 0.60 * 8.0 + 0.40 * 9.0 = 8.4d
        assert!((verdict.fair_div - 8.4).abs() < 1e-4, "got {}", verdict.fair_div);
        assert!((verdict.fast_div - 8.0).abs() < 1e-4, "got {}", verdict.fast_div);

        // Unique offline cached path
        let ingenuity = "\
Item Class: Belts
Rarity: Unique
Ingenuity
Utility Belt
--------
Item Level: 82
--------
78(40-80)% increased bonuses gained from Equipped Rings";
        let (uhash, _, _) = unique_high_roll_query_hash(ingenuity, league).unwrap();
        save_cached_live_comps_atomic(
            &lc_cache,
            &LiveCompsResult {
                schema_version: LIVE_COMPS_SCHEMA_VERSION,
                league: league.into(),
                slot_key: "Unique".into(),
                query_hash: uhash,
                fetched_at_epoch_s: now_s,
                comp_count: 9,
                floor_div: Some(14.0),
                q25_div: Some(15.0),
                median_div: Some(16.0),
                q75_div: Some(18.0),
                reliability: PriceReliability::High,
                ..Default::default()
            },
        )
        .unwrap();
        let mut ureq = V3PriceRequest::new(ingenuity, league, dir.0.clone(), 25.0, 250.0);
        ureq.offline = true;
        let uverdict = price_item_v3(&ureq).expect("unique v3 verdict");
        assert_eq!(uverdict.source, V3PriceSource::LiveUnique);
        assert!((uverdict.fair_div - 15.4).abs() < 1e-4);
    }

    #[test]
    fn confidence_gate_routes_confident_sub_5d_to_local_model_and_chase_or_unseen_to_backup() {
        use crate::local_model::LocalFactorModel;

        let dir = TestDir::new("local-model-gate");
        let league = "Conquerors of Wraeclast";
        let ring_text = "\
Item Class: Rings
Rarity: Rare
Storm Loop
Sapphire Ring
--------
Item Level: 82
--------
+25% to Cold Resistance (implicit)
--------
+80 to maximum Life
+35% to Fire Resistance
+30% to Lightning Resistance";

        let pdb = Poe2Db::default();
        let parsed = parse_poe2_item(ring_text, &pdb).expect("parse Sapphire Ring");

        // Train local model on 6 consistent observations (~1.5d = 375 ex)
        let mut model = LocalFactorModel::new(league);
        let t0 = now_epoch_secs().saturating_sub(300);
        let train_est = |price_ex: f64| Poe2PriceEstimate {
            price_ex,
            price_div: price_ex / 250.0,
            confidence: 82,
            mod_factors: vec![
                Poe2PriceModFactor {
                    factor: 1.5,
                    text: "+25% to Cold Resistance".into(),
                },
                Poe2PriceModFactor {
                    factor: 2.0,
                    text: "+80 to maximum Life".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.8,
                    text: "+35% to Fire Resistance".into(),
                },
                Poe2PriceModFactor {
                    factor: 1.6,
                    text: "+30% to Lightning Resistance".into(),
                },
            ],
            ..Default::default()
        };
        for i in 0..6u64 {
            model.observe_poe2price(&parsed.slot_key, &parsed.base_type, &train_est(375.0), t0 + i * 10);
        }
        save_local_factor_model_atomic(&dir.0, &model).unwrap();

        // Point poe2price_bin to a non-existent binary -> ANY subprocess attempt would fail!
        let missing_bin = dir.0.join("missing-poe2price.exe");
        let mut req = V3PriceRequest::new(ring_text, league, dir.0.clone(), 25.0, 250.0);
        req.allow_live_comps = false;
        req.poe2price_bin = Some(missing_bin.clone());

        // 1. Confident (<5d) item hits LocalModel in <2ms with 0 subprocess calls
        let v_fast = price_item_v3(&req).expect("fast local verdict");
        assert_eq!(v_fast.source, V3PriceSource::LocalModel);
        assert!(v_fast.fair_div > 1.0 && v_fast.fair_div < 2.2, "got {}", v_fast.fair_div);
        assert!(v_fast.ml_estimate.is_some());
        assert!(!v_fast.ml_estimate.as_ref().unwrap().mod_factors.is_empty());

        // 2. Unseen chase mod lowers confidence, and when poe2price backup is unavailable
        //    we gracefully keep the LocalModel estimate (so HUD/advisor never shows Unavailable)
        //    while flagging lower confidence for Stage B live-comp escalation.
        let unseen_ring = "\
Item Class: Rings
Rarity: Rare
Chaos Loop
Sapphire Ring
--------
Item Level: 82
--------
+25% to Cold Resistance (implicit)
--------
+80 to maximum Life
+25% to Chaos Resistance
Minions have 20% increased Critical Hit Chance";
        let mut req_unseen = V3PriceRequest::new(unseen_ring, league, dir.0.clone(), 25.0, 250.0);
        req_unseen.allow_live_comps = false;
        req_unseen.poe2price_bin = Some(missing_bin.clone());
        let v_unseen = price_item_v3(&req_unseen).expect("unseen fallback verdict");
        assert_eq!(v_unseen.source, V3PriceSource::LocalModel);
        assert!(
            v_unseen.ml_estimate.as_ref().unwrap().confidence
                < v_fast.ml_estimate.as_ref().unwrap().confidence,
            "unseen chase mod must lower confidence"
        );

        // 3. High-value (>= 5d) item is served directly by our native LocalModel (no 5d cap!)
        let mut model_high = LocalFactorModel::new(league);
        for i in 0..6u64 {
            model_high.observe_poe2price(
                &parsed.slot_key,
                &parsed.base_type,
                &train_est(2000.0), // 8.0d
                t0 + 100 + i * 10,
            );
        }
        save_local_factor_model_atomic(&dir.0, &model_high).unwrap();
        let v_chase = price_item_v3(&req).expect("high-value native local verdict");
        assert_eq!(v_chase.source, V3PriceSource::LocalModel);
        assert!(v_chase.fair_div >= 5.0, "expected >= 5d native estimate, got {}", v_chase.fair_div);

        // 4. Completely untrained slot still returns Unavailable when poe2price & live comps are disabled
        let empty_model = LocalFactorModel::new(league);
        save_local_factor_model_atomic(&dir.0, &empty_model).unwrap();
        let v_untrained = price_item_v3(&req).expect("untrained verdict");
        assert_eq!(v_untrained.source, V3PriceSource::Unavailable);
    }
}
