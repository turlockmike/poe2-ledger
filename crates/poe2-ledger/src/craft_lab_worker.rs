//! Dedicated background worker thread for the native GPUI Craft Lab tab.
//!
//! Owns a `poe2_craft_solver::CraftSolverEngine`, hot-reloads per-league `eval_trees_1_0.bin`
//! and `poe2db_1_0.json` from `league_state_dir(&state_dir, &league)` via mtime checks before
//! every solve, tracks live Divine currency rates, and maintains a deduplicated 25-item
//! `Ctrl+C` solve history pushed back to the companion snapshot via `mpsc`.

use chrono::Utc;
use poe2_core::market::PriceBook;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::state::{
    FAM_HORROR, FLG_CRAFTED, FLG_DESEC, FLG_FRAC, FLG_VEILED, SLOT_BOOTS, SLOT_GLOVES,
    is_attack_weapon_slot, mod_side, pack_mod,
};
use poe2_craft_solver::{
    CraftSolverEngine, DEFAULT_SOLVE_DEPTH, ParsedItem, SolveReport, SolverPrices, projected_es,
    state_from_parsed,
};
use poe2_merchant::brief::live_comp_input_from_parsed;
use poe2_merchant::history::{
    CRAFT_HISTORY_SCHEMA_VERSION, CraftHistoryAlt, CraftHistoryRecord, append_history_record,
    hash_item_text, is_craftable_clipboard_item, read_history_tail,
};
use poe2_merchant::live_comps::{LiveCompsResult, fetch_live_comps};
use poe2_merchant::live_surface::{LiveSurfaceValuator, SurfaceCompMatch, load_live_surface};
use poe2_merchant::paths::{craft_history_path, live_surface_path};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_CRAFT_HISTORY: usize = 25;

/// Build live dynamic [`SolverPrices`] from a `poe.ninja` [`PriceBook`].
/// Falls back to `fallback_cpd` / `fallback_epd` when the book has missing/zero exchange rates,
/// and leaves unpriced currencies absent (gracefully skipped by the solver).
pub fn solver_prices_from_book_with_fallback(
    book: &PriceBook,
    fallback_cpd: f64,
    fallback_epd: f64,
) -> SolverPrices {
    poe2_core::craft_stash::solver_prices_from_book_with_fallback(
        book,
        fallback_cpd,
        fallback_epd,
    )
}

/// Build live dynamic [`SolverPrices`] from a `poe.ninja` [`PriceBook`].
pub fn solver_prices_from_book(book: &PriceBook) -> SolverPrices {
    poe2_core::craft_stash::solver_prices_from_book(book)
}

#[derive(Debug, Clone)]
pub enum CraftLabReq {
    SetLeague(String),
    SetPriceBook(Box<PriceBook>),
    SetMinCraftNet(f64),
    SetUnveilCard(Option<poe2_core::models::HudUnveilCard>),
    ReloadSurface(String),
    SolveText {
        req_id: u64,
        item_text: String,
        depth: u8,
        include_mdp: bool,
        auto_triggered: bool,
    },
    FetchLiveComps {
        no_cache: bool,
    },
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum CraftLabEvt {
    Snapshot(Box<CraftLabSnapshot>),
    SolveSkipped { req_id: u64 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CraftHistoryEntry {
    pub id: u64,
    pub at_utc: String,
    pub item_title: String,
    pub slot_key: String,
    pub current_value_d: f64,
    pub best_action: String,
    pub best_ev_d: f64,
    pub vendor_for_gold: bool,
    pub auto_triggered: bool,
    pub raw_text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CraftLabSnapshot {
    pub seq: u64,
    #[serde(default)]
    pub last_req_id: u64,
    pub league: String,
    pub gbdt_loaded: bool,
    pub gbdt_slots: usize,
    pub poe2db_loaded: bool,
    pub chaos_per_div: f64,
    pub ex_per_div: f64,
    #[serde(default)]
    pub live_prices_resolved: u16,
    #[serde(default)]
    pub fallback_prices_used: u16,
    pub solving: bool,
    pub last_error: Option<String>,
    pub last_raw_text: Option<String>,
    pub report: Option<SolveReport>,
    #[serde(default)]
    pub valuation_source: String,
    #[serde(default)]
    pub surface_used: bool,
    #[serde(default)]
    pub surface_age_secs: Option<u64>,
    #[serde(default)]
    pub surface_listings: usize,
    #[serde(default)]
    pub surface_total_queries: usize,
    #[serde(default)]
    pub surface_populated_queries: usize,
    #[serde(default)]
    pub surface_complete: bool,
    #[serde(default)]
    pub live_comps_count: usize,
    #[serde(default)]
    pub live_comps_min_d: Option<f64>,
    #[serde(default)]
    pub live_comps_max_d: Option<f64>,
    #[serde(default)]
    pub live_comps_loading: bool,
    #[serde(default)]
    pub live_comps_error: Option<String>,
    #[serde(default)]
    pub live_comps: Option<LiveCompsResult>,
    #[serde(default)]
    pub min_craft_net_div: f64,
    #[serde(default)]
    pub last_unveil_card: Option<poe2_core::models::HudUnveilCard>,
    pub history: Vec<CraftHistoryEntry>,
}

pub fn spawn_craft_lab_worker(
    state_dir: PathBuf,
    data_dir: PathBuf,
    initial_league: String,
    initial_price_book: PriceBook,
    evt_tx: mpsc::Sender<CraftLabEvt>,
) -> std::io::Result<mpsc::Sender<CraftLabReq>> {
    let (req_tx, req_rx) = mpsc::channel::<CraftLabReq>();
    std::thread::Builder::new()
        .name("poe2-craft-lab".into())
        .spawn(move || {
            run_craft_lab_worker(
                state_dir,
                data_dir,
                initial_league,
                initial_price_book,
                req_rx,
                evt_tx,
            );
        })?;
    Ok(req_tx)
}

fn resolve_artifact_path(
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    filename: &str,
) -> PathBuf {
    let league_path = league_state_dir(state_dir, league).join(filename);
    if league_path.is_file() {
        return league_path;
    }
    let state_path = state_dir.join(filename);
    if state_path.is_file() {
        return state_path;
    }
    let data_path = data_dir.join(filename);
    if data_path.is_file() {
        return data_path;
    }
    league_path
}

fn load_engine_for_league(
    state_dir: &Path,
    data_dir: &Path,
    league: &str,
    prices: SolverPrices,
) -> CraftSolverEngine {
    let gbdt_path = resolve_artifact_path(state_dir, data_dir, league, "eval_trees_1_0.bin");
    let poe2db_path = resolve_artifact_path(state_dir, data_dir, league, "poe2db_1_0.json");
    let mut engine = CraftSolverEngine::load_optional(Some(&gbdt_path), Some(&poe2db_path));
    engine.set_prices(prices);
    engine
}

fn preload_league_surfaces(
    league_dir: &Path,
    cache: &mut HashMap<PathBuf, (SystemTime, LiveSurfaceValuator)>,
) -> usize {
    let mut loaded = 0usize;
    for &slot_key in poe2_merchant::live_surface::SUPPORTED_SURFACE_SLOTS {
        let path = live_surface_path(league_dir, slot_key);
        if path.is_file() && load_live_surface_valuator_cached(&path, cache).is_some() {
            loaded += 1;
        }
    }
    loaded
}

fn sync_engine_meta(snap: &mut CraftLabSnapshot, engine: &CraftSolverEngine) {
    snap.gbdt_loaded = engine.has_gbdt();
    snap.gbdt_slots = engine
        .gbdt_bank()
        .map(|b| b.loaded_slot_count())
        .unwrap_or(0);
    snap.poe2db_loaded = engine.has_poe2db();
    let pr = engine.prices();
    snap.chaos_per_div = pr.cpd;
    snap.ex_per_div = pr.ex_per_div;
    snap.live_prices_resolved = pr.live_count().min(u16::MAX as usize) as u16;
    snap.fallback_prices_used = 0;
}

fn push_snapshot(snap: &mut CraftLabSnapshot, evt_tx: &mpsc::Sender<CraftLabEvt>) {
    snap.seq = snap.seq.saturating_add(1);
    let _ = evt_tx.send(CraftLabEvt::Snapshot(Box::new(snap.clone())));
}

/// Insert a solved item into the bounded history list, deduplicating consecutive identical
/// clipboard texts (updating the top entry in place when the same item is re-solved).
pub fn record_history_entry(
    history: &mut Vec<CraftHistoryEntry>,
    next_id: &mut u64,
    report: &SolveReport,
    raw_text: &str,
    auto_triggered: bool,
) {
    let (best_action, best_ev_d) = report
        .ranked_lines
        .first()
        .map(|m| (m.short_name.clone(), m.ev_d))
        .unwrap_or_else(|| ("Sell As-Is".to_string(), report.current_value_d));

    if let Some(top) = history.first_mut()
        && top.raw_text == raw_text
    {
        top.at_utc = Utc::now().to_rfc3339();
        top.item_title = report.item.clone();
        top.slot_key = report.slot_key.clone();
        top.current_value_d = report.current_value_d;
        top.best_action = best_action;
        top.best_ev_d = best_ev_d;
        top.vendor_for_gold = report.vendor_for_gold;
        return;
    }

    *next_id = next_id.saturating_add(1);
    history.insert(
        0,
        CraftHistoryEntry {
            id: *next_id,
            at_utc: Utc::now().to_rfc3339(),
            item_title: report.item.clone(),
            slot_key: report.slot_key.clone(),
            current_value_d: report.current_value_d,
            best_action,
            best_ev_d,
            vendor_for_gold: report.vendor_for_gold,
            auto_triggered,
            raw_text: raw_text.to_string(),
        },
    );
    if history.len() > MAX_CRAFT_HISTORY {
        history.truncate(MAX_CRAFT_HISTORY);
    }
}

fn extract_rarity_from_raw(raw_text: &str) -> String {
    for line in raw_text.lines().take(8) {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Rarity:") {
            let val = rest.trim();
            if !val.is_empty() {
                return val.to_string();
            }
        }
    }
    "Rare".to_string()
}

/// Extra Schema v2 telemetry collected during a Craft Lab solve.
#[derive(Debug, Clone, Default)]
pub struct HistoryTelemetry {
    pub source: String,
    pub surface_used: bool,
    pub surface_age_secs: Option<u64>,
    pub surface_listings: usize,
    pub surface_total_queries: usize,
    pub surface_populated_queries: usize,
    pub surface_complete: bool,
    pub observed_es: Option<f64>,
    pub projected_es: Option<f64>,
    pub projected_es_with_horror: Option<f64>,
    pub n_prefixes: u8,
    pub n_suffixes: u8,
    pub is_fractured: bool,
    pub is_desecrated: bool,
    pub has_horror: bool,
    pub live_comps_count: usize,
    pub live_comps_median_div: Option<f64>,
    pub live_comps_min_div: Option<f64>,
    pub live_comps_max_div: Option<f64>,
}

fn min_max_comp_div(comps: &[SurfaceCompMatch]) -> (Option<f64>, Option<f64>) {
    let mut mn = f64::INFINITY;
    let mut mx = f64::NEG_INFINITY;
    for c in comps {
        if c.price_div.is_finite() && c.price_div > 0.0 {
            mn = mn.min(c.price_div);
            mx = mx.max(c.price_div);
        }
    }
    if mn.is_finite() && mx.is_finite() {
        (
            Some((mn * 100.0).round() * 0.01),
            Some((mx * 100.0).round() * 0.01),
        )
    } else {
        (None, None)
    }
}

fn median_comp_div(comps: &[SurfaceCompMatch]) -> Option<f64> {
    if comps.is_empty() {
        return None;
    }
    let mut vals: Vec<f64> = comps
        .iter()
        .map(|c| c.price_div)
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();
    if vals.is_empty() {
        return None;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let mid = vals.len() / 2;
    let med = if vals.len() % 2 == 1 {
        vals[mid]
    } else {
        0.5 * (vals[mid - 1] + vals[mid])
    };
    Some((med * 100.0).round() * 0.01)
}

fn build_telemetry_from_parsed(
    parsed: &ParsedItem,
    surface_used: bool,
    surface_age_secs: Option<u64>,
    surface_listings: usize,
    live_comps: &[SurfaceCompMatch],
) -> HistoryTelemetry {
    let (root, meta) = state_from_parsed(parsed);
    let (p_cnt, s_cnt) = root.count_ps();
    let flg = root.flags_union();
    let is_fractured = meta.fractured_item || (flg & FLG_FRAC) != 0;
    let is_desecrated = (flg & (FLG_DESEC | FLG_VEILED)) != 0;
    let has_horror = root.has_horror();
    let proj_es_i = if is_attack_weapon_slot(meta.slot_id) || meta.base_es <= 0 {
        0
    } else {
        projected_es(&root, &meta, false)
    };
    let (_, open_s) = root.open_ps_for(&meta);
    let unfrac_s = (0..(root.len as usize))
        .filter(|&i| {
            mod_side(root.mods[i]) == 1
                && (poe2_craft_solver::state::mod_flags(root.mods[i]) & FLG_FRAC) == 0
        })
        .count();
    let can_apply_horror = open_s > 0 || unfrac_s > 0;
    let proj_es_with_horror = if !has_horror
        && (flg & FLG_CRAFTED) == 0
        && !meta.corrupted
        && can_apply_horror
        && meta.sockets >= 2
        && matches!(meta.slot_id, SLOT_BOOTS | SLOT_GLOVES)
    {
        let h_tok = pack_mod(1, FAM_HORROR, 1, 1, 60, FLG_CRAFTED);
        let st_h = if root.len >= 6 {
            if let Some(s_idx) = (0..(root.len as usize)).find(|&i| {
                mod_side(root.mods[i]) == 1
                    && (poe2_craft_solver::state::mod_flags(root.mods[i]) & FLG_FRAC) == 0
            }) {
                root.with_replaced(s_idx, h_tok)
            } else {
                root.with_replaced(0, h_tok)
            }
        } else {
            root.with_added(h_tok)
        };
        Some(projected_es(&st_h, &meta, false) as f64)
    } else {
        None
    };

    let (live_comps_min_div, live_comps_max_div) = min_max_comp_div(live_comps);
    HistoryTelemetry {
        source: "desktop_ui".to_string(),
        surface_used,
        surface_age_secs,
        surface_listings,
        observed_es: (parsed.energy_shield > 0).then_some(parsed.energy_shield as f64),
        projected_es: (proj_es_i > 0).then_some(proj_es_i as f64),
        projected_es_with_horror: proj_es_with_horror,
        n_prefixes: p_cnt,
        n_suffixes: s_cnt,
        is_fractured,
        is_desecrated,
        has_horror,
        live_comps_count: live_comps.len(),
        live_comps_median_div: median_comp_div(live_comps),
        live_comps_min_div,
        live_comps_max_div,
        ..Default::default()
    }
}

/// Build a full Schema v2 [`CraftHistoryRecord`] with rich engine/surface/ES/alternative telemetry.
pub fn build_history_record_v2(
    league: &str,
    report: &SolveReport,
    raw_text: &str,
    telem: &HistoryTelemetry,
) -> CraftHistoryRecord {
    let top = report.ranked_lines.first();
    let top_action = top
        .map(|m| m.action.clone())
        .unwrap_or_else(|| "Sell As-Is".to_string());
    let top_short_action = top
        .map(|m| m.short_name.clone())
        .unwrap_or_else(|| "Sell As-Is".to_string());
    let top_badge = top
        .map(|m| m.badge.clone())
        .unwrap_or_else(|| {
            if report.vendor_for_gold {
                "VENDOR".to_string()
            } else {
                "STOP".to_string()
            }
        });
    let top_ev_div = top.map(|m| m.ev_d).unwrap_or(report.current_value_d);
    let top_net_div = top.map(|m| m.gain_d).unwrap_or(0.0);
    let top_cost_div = top.map(|m| m.cost_d).unwrap_or(0.0);
    let click_target = top
        .map(|m| {
            let slot_1b = poe2_craft_solver::format_target_slot_1based(&m.target_slot_id);
            if !slot_1b.is_empty() && !m.target_mod_text.is_empty() {
                format!("{slot_1b}: {}", m.target_mod_text)
            } else if !m.target_mod_text.is_empty() {
                m.target_mod_text.clone()
            } else {
                slot_1b
            }
        })
        .unwrap_or_default();

    let mut plan_steps: Vec<String> = Vec::new();
    if let Some(mv) = top {
        plan_steps.push(if mv.target_mod_text.is_empty() {
            format!("{} [{}]", mv.short_name, mv.badge)
        } else {
            format!("{} -> {}", mv.short_name, mv.target_mod_text)
        });
        if mv.kind != "STOP" {
            if let Some(best_o) = mv
                .outcomes
                .iter()
                .max_by(|a, b| a.ev_from_here_d.total_cmp(&b.ev_from_here_d))
            {
                if !best_o.next_steps.is_empty() {
                    for s in &best_o.next_steps {
                        if !s.is_empty()
                            && !s.eq_ignore_ascii_case("STOP")
                            && !s.eq_ignore_ascii_case("Sell As-Is")
                        {
                            plan_steps.push(s.clone());
                        }
                    }
                } else if !best_o.next_best.is_empty() && best_o.next_best != "STOP" {
                    plan_steps.push(best_o.next_best.clone());
                }
            } else if !mv.next_step_short.is_empty() {
                plan_steps.push(mv.next_step_short.clone());
            }
        }
    }

    let alternatives: Vec<CraftHistoryAlt> = report
        .ranked_lines
        .iter()
        .take(4)
        .map(|mv| {
            let threshold = mv.ev_d.max(report.current_value_d);
            let p_hit = if mv.kind == "STOP" || mv.outcomes.is_empty() {
                1.0
            } else {
                let sum_hit: f64 = mv
                    .outcomes
                    .iter()
                    .filter(|o| o.ev_from_here_d >= threshold - 0.05)
                    .map(|o| o.prob)
                    .sum();
                (sum_hit.clamp(0.0, 1.0) * 1000.0).round() * 0.001
            };
            CraftHistoryAlt {
                action: mv.action.clone(),
                short_action: mv.short_name.clone(),
                ev_div: mv.ev_d,
                net_div: mv.gain_d,
                cost_div: mv.cost_d,
                p_hit,
                badge: mv.badge.clone(),
            }
        })
        .collect();

    let engine_label = if telem.surface_used || report.engine.contains("Live Trade2 Surface") {
        "LiveSurface".to_string()
    } else {
        "GBDT".to_string()
    };
    let source = if telem.source.is_empty() {
        "desktop_ui".to_string()
    } else {
        telem.source.clone()
    };
    let n_prefixes = if telem.n_prefixes > 0 || telem.n_suffixes > 0 {
        telem.n_prefixes
    } else {
        report
            .visual_slots
            .prefixes
            .iter()
            .filter(|s| !s.empty)
            .count() as u8
    };
    let n_suffixes = if telem.n_prefixes > 0 || telem.n_suffixes > 0 {
        telem.n_suffixes
    } else {
        report
            .visual_slots
            .suffixes
            .iter()
            .filter(|s| !s.empty)
            .count() as u8
    };

    CraftHistoryRecord {
        schema_version: CRAFT_HISTORY_SCHEMA_VERSION,
        timestamp_utc: Utc::now().to_rfc3339(),
        league: league.to_string(),
        hash: hash_item_text(raw_text),
        item_name: report.item_name.clone(),
        base_type: report.base_type.clone(),
        slot_key: report.slot_key.clone(),
        ilvl: report.ilvl,
        rarity: extract_rarity_from_raw(raw_text),
        sell_div: report.current_value_d,
        top_action,
        top_short_action,
        top_badge,
        top_ev_div,
        top_net_div,
        top_cost_div,
        click_target,
        vendor_for_gold: report.vendor_for_gold,
        source,
        engine: engine_label,
        depth: report.depth,
        elapsed_ms: report.elapsed_ms,
        surface_age_secs: telem.surface_age_secs,
        surface_listings: telem.surface_listings,
        observed_es: telem.observed_es,
        projected_es: telem.projected_es.or_else(|| {
            (report.projected_es_greater > 0).then_some(report.projected_es_greater as f64)
        }),
        projected_es_with_horror: telem.projected_es_with_horror,
        sockets: report.sockets,
        n_prefixes,
        n_suffixes,
        is_fractured: telem.is_fractured
            || report
                .visual_slots
                .prefixes
                .iter()
                .chain(report.visual_slots.suffixes.iter())
                .any(|s| s.fractured),
        is_desecrated: telem.is_desecrated
            || report
                .visual_slots
                .prefixes
                .iter()
                .chain(report.visual_slots.suffixes.iter())
                .any(|s| s.desecrated),
        has_horror: telem.has_horror,
        is_corrupted: report.corrupted,
        plan_steps,
        alternatives,
        live_comps_count: telem.live_comps_count,
        live_comps_median_div: telem.live_comps_median_div,
        warnings: report.warnings.clone(),
        listed_ask_div: report.listed_ask_div,
        listed_ask_label: report.listed_ask_label.clone(),
        raw_text: raw_text.to_string(),
    }
}

/// Seed up to [`MAX_CRAFT_HISTORY`] recent UI history entries from `craft_history.jsonl`
/// inside `league_dir` (newest-first, with monotonic IDs).
pub fn seed_history_from_disk(league_dir: &Path, next_id: &mut u64) -> Vec<CraftHistoryEntry> {
    let path = craft_history_path(league_dir);
    let records = read_history_tail(&path, MAX_CRAFT_HISTORY);
    let count = records.len() as u64;
    let base_id = *next_id;
    *next_id = next_id.saturating_add(count);

    records
        .into_iter()
        .enumerate()
        .map(|(idx, rec)| {
            let id = base_id.saturating_add(count.saturating_sub(idx as u64));
            let title = {
                let base = rec.display_title();
                if base.is_empty() {
                    rec.slot_key.clone()
                } else if rec.ilvl > 0 {
                    format!("{base} (i{})", rec.ilvl)
                } else {
                    base
                }
            };
            let best_action = if !rec.top_short_action.trim().is_empty() {
                rec.top_short_action
            } else if !rec.top_action.trim().is_empty() {
                rec.top_action
            } else {
                "Sell As-Is".to_string()
            };
            CraftHistoryEntry {
                id,
                at_utc: rec.timestamp_utc,
                item_title: title,
                slot_key: rec.slot_key,
                current_value_d: rec.sell_div,
                best_action,
                best_ev_d: rec.top_ev_div,
                vendor_for_gold: rec.vendor_for_gold,
                auto_triggered: false,
                raw_text: rec.raw_text,
            }
        })
        .collect()
}

/// Load a [`LiveSurfaceValuator`] from disk ONLY when the file's `mtime` has changed since
/// the last solve (`0.0ms` JSON parse overhead on repeated `Ctrl+C` presses).
pub(crate) fn load_live_surface_valuator_cached<'a>(
    surf_path: &Path,
    cache: &'a mut HashMap<PathBuf, (SystemTime, LiveSurfaceValuator)>,
) -> Option<&'a LiveSurfaceValuator> {
    let mtime = std::fs::metadata(surf_path).ok()?.modified().ok()?;
    let needs_reload = match cache.get(surf_path) {
        Some((cached_mtime, _)) => *cached_mtime != mtime,
        None => true,
    };
    if needs_reload {
        let surf = load_live_surface(surf_path)?;
        let valuator = LiveSurfaceValuator::from_surface(surf);
        cache.insert(surf_path.to_path_buf(), (mtime, valuator));
    }
    cache.get(surf_path).map(|(_, v)| v)
}

fn run_craft_lab_worker(
    state_dir: PathBuf,
    data_dir: PathBuf,
    initial_league: String,
    initial_price_book: PriceBook,
    req_rx: mpsc::Receiver<CraftLabReq>,
    evt_tx: mpsc::Sender<CraftLabEvt>,
) {
    let mut league = initial_league;
    let initial_prices = solver_prices_from_book(&initial_price_book);
    let mut engine = load_engine_for_league(&state_dir, &data_dir, &league, initial_prices);
    let mut surface_cache: HashMap<PathBuf, (SystemTime, LiveSurfaceValuator)> = HashMap::new();
    let mut next_history_id: u64 = 0;
    let mut min_craft_net_div: f64 = 0.0;
    let mut last_raw_report: Option<SolveReport> = None;

    let mut snap = CraftLabSnapshot {
        league: league.clone(),
        ..Default::default()
    };
    let initial_league_dir = league_state_dir(&state_dir, &league);
    let preloaded_surfaces = preload_league_surfaces(&initial_league_dir, &mut surface_cache);
    snap.history = seed_history_from_disk(&initial_league_dir, &mut next_history_id);
    sync_engine_meta(&mut snap, &engine);
    tracing::info!(
        league = %league,
        gbdt_loaded = snap.gbdt_loaded,
        gbdt_slots = snap.gbdt_slots,
        poe2db_loaded = snap.poe2db_loaded,
        preloaded_surfaces,
        cpd = snap.chaos_per_div,
        live_prices = snap.live_prices_resolved,
        fallback_prices = snap.fallback_prices_used,
        "craft lab worker ready"
    );
    push_snapshot(&mut snap, &evt_tx);

    while let Ok(req) = req_rx.recv() {
        match req {
            CraftLabReq::Shutdown => return,
            CraftLabReq::SetLeague(new_league) => {
                if new_league == league {
                    continue;
                }
                let prev_pr = engine.prices().clone();
                league = new_league;
                engine = load_engine_for_league(&state_dir, &data_dir, &league, prev_pr);
                surface_cache.clear();
                last_raw_report = None;
                snap.league = league.clone();
                snap.report = None;
                snap.last_raw_text = None;
                snap.last_error = None;
                snap.last_unveil_card = None;
                snap.valuation_source.clear();
                snap.surface_used = false;
                snap.surface_age_secs = None;
                snap.surface_listings = 0;
                snap.surface_total_queries = 0;
                snap.surface_populated_queries = 0;
                snap.surface_complete = false;
                snap.live_comps_count = 0;
                snap.live_comps_min_d = None;
                snap.live_comps_max_d = None;
                snap.live_comps = None;
                snap.live_comps_error = None;
                snap.live_comps_loading = false;
                let new_league_dir = league_state_dir(&state_dir, &league);
                let preloaded = preload_league_surfaces(&new_league_dir, &mut surface_cache);
                snap.history = seed_history_from_disk(&new_league_dir, &mut next_history_id);
                sync_engine_meta(&mut snap, &engine);
                tracing::info!(
                    league = %league,
                    gbdt_loaded = snap.gbdt_loaded,
                    gbdt_slots = snap.gbdt_slots,
                    poe2db_loaded = snap.poe2db_loaded,
                    preloaded_surfaces = preloaded,
                    "craft lab worker switched league"
                );
                push_snapshot(&mut snap, &evt_tx);
            }
            CraftLabReq::SetUnveilCard(card) => {
                snap.last_unveil_card = card;
                push_snapshot(&mut snap, &evt_tx);
            }
            CraftLabReq::ReloadSurface(slot_key) => {
                let league_dir = league_state_dir(&state_dir, &league);
                let path = live_surface_path(&league_dir, &slot_key);
                if let Some(valuator) =
                    load_live_surface_valuator_cached(&path, &mut surface_cache)
                {
                    tracing::info!(slot = %slot_key, "reloaded warmed live surface into craft worker cache");
                    if snap
                        .report
                        .as_ref()
                        .is_some_and(|r| r.slot_key.eq_ignore_ascii_case(&slot_key))
                    {
                        let surf_meta = valuator.surface();
                        let now_s = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        let active_tags =
                            poe2_merchant::live_surface::active_spec_tags(&surf_meta.slot_key)
                                .unwrap_or_default();
                        snap.surface_age_secs =
                            Some(now_s.saturating_sub(surf_meta.fetched_at_epoch_s));
                        snap.surface_listings = surf_meta.listings.len();
                        snap.surface_total_queries = active_tags.len();
                        snap.surface_populated_queries = active_tags
                            .iter()
                            .filter(|tag| {
                                surf_meta
                                    .queries
                                    .iter()
                                    .any(|q| q.tag == **tag && q.fetched_count > 0)
                            })
                            .count();
                        snap.surface_complete = surf_meta.is_complete();
                        snap.last_error = None;
                    }
                }
                push_snapshot(&mut snap, &evt_tx);
            }
            CraftLabReq::SetMinCraftNet(min_div) => {
                let clamped = if min_div.is_finite() && min_div > 0.0 {
                    min_div
                } else {
                    0.0
                };
                min_craft_net_div = clamped;
                snap.min_craft_net_div = clamped;
                if let Some(ref raw_rep) = last_raw_report {
                    let mut filtered = raw_rep.clone();
                    filtered.apply_min_craft_net_threshold(min_craft_net_div);
                    if let Some(raw_txt) = snap.last_raw_text.as_deref()
                        && let Some(top_h) = snap.history.first_mut()
                        && top_h.raw_text == raw_txt
                    {
                        let (best_action, best_ev_d) = filtered
                            .ranked_lines
                            .first()
                            .map(|m| (m.short_name.clone(), m.ev_d))
                            .unwrap_or_else(|| {
                                ("Sell As-Is".to_string(), filtered.current_value_d)
                            });
                        top_h.best_action = best_action;
                        top_h.best_ev_d = best_ev_d;
                    }
                    snap.report = Some(filtered);
                }
                tracing::info!(
                    min_craft_net_div,
                    re_evaluated = snap.report.is_some(),
                    "craft lab worker updated min craft net profit threshold"
                );
                push_snapshot(&mut snap, &evt_tx);
            }
            CraftLabReq::SetPriceBook(book) => {
                let cur = engine.prices();
                let next = solver_prices_from_book_with_fallback(&book, cur.cpd, cur.ex_per_div);
                let live_cnt = next.live_count();
                let next_cpd = next.cpd;
                let next_epd = next.ex_per_div;
                engine.set_prices(next);
                sync_engine_meta(&mut snap, &engine);
                tracing::info!(
                    league = %book.league,
                    cpd = next_cpd,
                    epd = next_epd,
                    live_prices = live_cnt,
                    "craft lab worker applied live price book"
                );
                push_snapshot(&mut snap, &evt_tx);
            }
            CraftLabReq::SolveText {
                req_id,
                item_text,
                depth,
                include_mdp,
                auto_triggered,
            } => {
                let trimmed = item_text.trim();
                if trimmed.is_empty() {
                    if !auto_triggered {
                        snap.last_req_id = req_id;
                        snap.last_error = Some(
                            "Clipboard is empty — hover a PoE2 item and press Ctrl+C (or Ctrl+Alt+C) first."
                                .to_string(),
                        );
                        push_snapshot(&mut snap, &evt_tx);
                    } else {
                        let _ = evt_tx.send(CraftLabEvt::SolveSkipped { req_id });
                    }
                    continue;
                }
                if !is_craftable_clipboard_item(trimmed) {
                    if !auto_triggered {
                        snap.last_req_id = req_id;
                        snap.last_error = Some(
                            "Clipboard item is non-craftable (currency / gem / map / tablet / omen) — skipped."
                                .to_string(),
                        );
                        push_snapshot(&mut snap, &evt_tx);
                    } else {
                        tracing::debug!(req_id, "skipped non-craftable auto-clipboard item (not logged)");
                        let _ = evt_tx.send(CraftLabEvt::SolveSkipped { req_id });
                    }
                    continue;
                }

                if engine.reload_if_changed() {
                    tracing::info!(league = %league, "hot-reloaded craft solver artifacts");
                }
                sync_engine_meta(&mut snap, &engine);

                if snap.last_raw_text.as_deref() != Some(trimmed) {
                    snap.last_unveil_card = None;
                }
                if !auto_triggered {
                    snap.solving = true;
                    snap.last_error = None;
                    push_snapshot(&mut snap, &evt_tx);
                }

                let clamped_depth = if depth == 0 {
                    DEFAULT_SOLVE_DEPTH
                } else {
                    depth.clamp(1, 4)
                };
                let league_dir = league_state_dir(&state_dir, &league);
                let now_s = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let mut telem = HistoryTelemetry {
                    source: "desktop_ui".to_string(),
                    ..Default::default()
                };
                let solve_res = if let Ok(parsed) = engine.parse_item(trimmed) {
                    let (root, meta) = state_from_parsed(&parsed);
                    let surf_path = live_surface_path(&league_dir, &parsed.slot_key);
                    if let Some(valuator) =
                        load_live_surface_valuator_cached(&surf_path, &mut surface_cache)
                    {
                        let surf_meta = valuator.surface();
                        let age_s = now_s.saturating_sub(surf_meta.fetched_at_epoch_s);
                        let n_listings = surf_meta.listings.len();
                        let active_tags =
                            poe2_merchant::live_surface::active_spec_tags(&surf_meta.slot_key)
                                .unwrap_or_default();
                        let total_q = active_tags.len();
                        let pop_q = active_tags
                            .iter()
                            .filter(|tag| {
                                surf_meta
                                    .queries
                                    .iter()
                                    .any(|q| q.tag == **tag && q.fetched_count > 0)
                            })
                            .count();
                        let is_complete = surf_meta.is_complete();
                        if valuator.covers_item(&meta) {
                            let comps = valuator.matching_comps(&root, &meta, 5);
                            telem = build_telemetry_from_parsed(
                                &parsed,
                                true,
                                Some(age_s),
                                n_listings,
                                &comps,
                            );
                            telem.surface_total_queries = total_q;
                            telem.surface_populated_queries = pop_q;
                            telem.surface_complete = is_complete;
                            engine.solve_parsed_with_valuator(
                                parsed,
                                clamped_depth,
                                include_mdp,
                                Some(valuator),
                            )
                        } else {
                            telem = build_telemetry_from_parsed(&parsed, false, None, 0, &[]);
                            telem.surface_total_queries = total_q;
                            telem.surface_populated_queries = pop_q;
                            telem.surface_complete = is_complete;
                            engine.solve_parsed_with_valuator(
                                parsed,
                                clamped_depth,
                                include_mdp,
                                None,
                            )
                        }
                    } else {
                        telem = build_telemetry_from_parsed(&parsed, false, None, 0, &[]);
                        engine.solve_parsed_with_valuator(parsed, clamped_depth, include_mdp, None)
                    }
                } else {
                    engine.solve_item(trimmed, clamped_depth, include_mdp)
                };
                let mut pending_hist_rec = None;
                let mut skipped_auto_err = false;
                match solve_res {
                    Ok(raw_report) => {
                        last_raw_report = Some(raw_report.clone());
                        let mut report = raw_report;
                        report.apply_min_craft_net_threshold(min_craft_net_div);
                        record_history_entry(
                            &mut snap.history,
                            &mut next_history_id,
                            &report,
                            trimmed,
                            auto_triggered,
                        );
                        pending_hist_rec = Some(build_history_record_v2(
                            &league, &report, trimmed, &telem,
                        ));
                        snap.last_req_id = req_id;
                        if snap.last_raw_text.as_deref() != Some(trimmed) {
                            snap.last_unveil_card = None;
                        }
                        snap.last_raw_text = Some(trimmed.to_string());
                        snap.last_error = None;
                        snap.valuation_source = if telem.surface_used {
                            "LiveSurface".to_string()
                        } else {
                            "GbdtFallback".to_string()
                        };
                        snap.surface_used = telem.surface_used;
                        snap.surface_age_secs = telem.surface_age_secs;
                        snap.surface_listings = telem.surface_listings;
                        snap.surface_total_queries = telem.surface_total_queries;
                        snap.surface_populated_queries = telem.surface_populated_queries;
                        snap.surface_complete = telem.surface_complete;
                        snap.live_comps_count = telem.live_comps_count;
                        snap.live_comps_min_d = telem.live_comps_min_div;
                        snap.live_comps_max_d = telem.live_comps_max_div;
                        snap.live_comps = None;
                        snap.live_comps_error = None;
                        snap.live_comps_loading = false;
                        snap.report = Some(report);
                    }
                    Err(err) => {
                        if !auto_triggered {
                            snap.last_req_id = req_id;
                            snap.last_error = Some(format!("Could not parse PoE2 item: {err}"));
                        } else {
                            tracing::debug!(req_id, error = %err, "ignored non-craftable auto-clipboard text");
                            skipped_auto_err = true;
                        }
                    }
                }
                snap.solving = false;
                if skipped_auto_err {
                    let _ = evt_tx.send(CraftLabEvt::SolveSkipped { req_id });
                    continue;
                }
                let write_history = |rec: CraftHistoryRecord| {
                    let hist_path = craft_history_path(&league_dir);
                    if let Err(err) = append_history_record(&hist_path, &rec) {
                        tracing::warn!(
                            error = %err,
                            path = %hist_path.display(),
                            "best-effort craft_history.jsonl append failed"
                        );
                    }
                };
                if auto_triggered {
                    // Push live HUD snapshot BEFORE disk history append so JSONL I/O never delays overlay!
                    push_snapshot(&mut snap, &evt_tx);
                    if let Some(rec) = pending_hist_rec {
                        write_history(rec);
                    }
                } else {
                    if let Some(rec) = pending_hist_rec {
                        write_history(rec);
                    }
                    push_snapshot(&mut snap, &evt_tx);
                }
            }
            CraftLabReq::FetchLiveComps { no_cache } => {
                let Some(raw) = snap.last_raw_text.clone() else {
                    snap.live_comps_error = Some("Solve an item first before checking live Trade2 comps.".into());
                    push_snapshot(&mut snap, &evt_tx);
                    continue;
                };
                snap.live_comps_loading = true;
                snap.live_comps_error = None;
                push_snapshot(&mut snap, &evt_tx);

                match engine.parse_item(&raw) {
                    Ok(parsed) => {
                        let input = live_comp_input_from_parsed(&parsed, &league);
                        let pr = engine.prices();
                        let league_dir = league_state_dir(&state_dir, &league);
                        match fetch_live_comps(&input, &league_dir, pr.cpd, pr.ex_per_div, no_cache) {
                            Ok(res) => {
                                snap.live_comps = Some(res);
                                snap.live_comps_error = None;
                            }
                            Err(err) => {
                                snap.live_comps_error = Some(format!("Live Trade2 Comps failed: {err}"));
                            }
                        }
                    }
                    Err(err) => {
                        snap.live_comps_error = Some(format!("Could not parse item for Trade2 comps: {err}"));
                    }
                }
                snap.live_comps_loading = false;
                push_snapshot(&mut snap, &evt_tx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_BOOTS: &str = "\
Item Class: Boots
Rarity: Rare
Grim Tread
Sekhema Sandals
--------
Quality: +20% (augmented)
Energy Shield: 242 (augmented)
--------
Sockets: S S
--------
Item Level: 82
--------
35% increased Movement Speed
+48 to maximum Energy Shield
88% increased Energy Shield
+38% to Fire Resistance
+14 to Stun Threshold";

    #[test]
    fn history_dedupes_consecutive_identical_items_and_caps_at_25() {
        let mut engine = CraftSolverEngine::load_optional(None, None);
        let report = engine.solve_item(SAMPLE_BOOTS, 2, false).expect("solve boots");
        let mut hist = Vec::new();
        let mut next_id = 0u64;

        record_history_entry(&mut hist, &mut next_id, &report, SAMPLE_BOOTS, true);
        record_history_entry(&mut hist, &mut next_id, &report, SAMPLE_BOOTS, false);
        assert_eq!(hist.len(), 1, "consecutive identical text should dedupe");
        assert_eq!(next_id, 1);

        for i in 0..30 {
            let unique_txt = format!("{SAMPLE_BOOTS}\n# item {i}");
            record_history_entry(&mut hist, &mut next_id, &report, &unique_txt, false);
        }
        assert_eq!(hist.len(), MAX_CRAFT_HISTORY);
        assert!(hist[0].raw_text.ends_with("# item 29"));
    }

    #[test]
    fn worker_solves_item_and_pushes_snapshots_without_model_files() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2-craft-lab-worker-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let (evt_tx, evt_rx) = mpsc::channel();
        let mut init_book = PriceBook::new("Standard");
        init_book.chaos_per_div = 22.0;
        init_book.ex_per_div = 250.0;
        let req_tx = spawn_craft_lab_worker(
            tmp.clone(),
            tmp.clone(),
            "Standard".into(),
            init_book,
            evt_tx,
        )
        .unwrap();

        // Initial startup snapshot
        let CraftLabEvt::Snapshot(init) = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("initial snapshot")
        else {
            panic!("expected initial snapshot");
        };
        assert_eq!(init.league, "Standard");
        assert!(!init.gbdt_loaded);
        assert!((init.chaos_per_div - 22.0).abs() < 0.01);
        assert_eq!(init.live_prices_resolved, 0);
        assert_eq!(init.fallback_prices_used, 0);

        // Push a live PriceBook update and verify live currency resolution
        let mut live_book = PriceBook::new("Standard");
        live_book.chaos_per_div = 30.0;
        live_book.ex_per_div = 300.0;
        live_book.by_name.insert(
            "Omen of Whittling".to_string(),
            poe2_core::market::Price {
                divine: 3.0,
                exalted: 900.0,
                chaos: 90.0,
                listings: None,
                category: "Ritual".to_string(),
                ..Default::default()
            },
        );
        live_book.by_name.insert(
            "Omen of Light".to_string(),
            poe2_core::market::Price {
                divine: 10.0,
                exalted: 3000.0,
                chaos: 300.0,
                listings: None,
                category: "Ritual".to_string(),
                ..Default::default()
            },
        );
        req_tx
            .send(CraftLabReq::SetPriceBook(Box::new(live_book)))
            .unwrap();
        let CraftLabEvt::Snapshot(updated) = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("updated price book snapshot")
        else {
            panic!("expected price book snapshot");
        };
        assert!((updated.chaos_per_div - 30.0).abs() < 0.01);
        assert_eq!(updated.live_prices_resolved, 2);

        // Solve sample boots
        req_tx
            .send(CraftLabReq::SolveText {
                req_id: 7,
                item_text: SAMPLE_BOOTS.to_string(),
                depth: DEFAULT_SOLVE_DEPTH,
                include_mdp: false,
                auto_triggered: false,
            })
            .unwrap();

        let mut solved_snap = None;
        for _ in 0..4 {
            if let CraftLabEvt::Snapshot(s) = evt_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("solve snapshot")
                && !s.solving
                && s.report.is_some()
            {
                solved_snap = Some(s);
                break;
            }
        }
        let s = solved_snap.expect("solved snapshot");
        assert_eq!(s.last_req_id, 7);
        assert_eq!(s.valuation_source, "GbdtFallback");
        let rep = s.report.as_ref().expect("report");
        assert_eq!(rep.slot_key, "Boots (INT)");
        assert!(!rep.ranked_lines.is_empty());
        assert_eq!(s.history.len(), 1);

        let _ = req_tx.send(CraftLabReq::Shutdown);

        // Verify craft_history.jsonl persisted on disk and seeds a restarted worker
        let hist_file = craft_history_path(&league_state_dir(&tmp, "Standard"));
        assert!(hist_file.is_file(), "craft_history.jsonl should be written");
        let saved = read_history_tail(&hist_file, 10);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].slot_key, "Boots (INT)");
        assert_eq!(saved[0].rarity, "Rare");
        assert_eq!(saved[0].ilvl, 82);

        let (evt_tx2, evt_rx2) = mpsc::channel();
        let req_tx2 = spawn_craft_lab_worker(
            tmp.clone(),
            tmp.clone(),
            "Standard".into(),
            PriceBook::new("Standard"),
            evt_tx2,
        )
        .unwrap();
        let CraftLabEvt::Snapshot(restarted) = evt_rx2
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("restarted initial snapshot")
        else {
            panic!("expected restarted snapshot");
        };
        assert_eq!(
            restarted.history.len(),
            1,
            "restarted worker should seed snap.history from craft_history.jsonl"
        );
        assert_eq!(restarted.history[0].slot_key, "Boots (INT)");
        let _ = req_tx2.send(CraftLabReq::Shutdown);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn solver_prices_from_book_resolves_live_currencies_and_skips_missing() {
        let empty = PriceBook::new("Standard");
        let empty_pr = solver_prices_from_book(&empty);
        assert!((empty_pr.cpd - 22.5).abs() < 1e-9);
        assert_eq!(empty_pr.price_chaos("Omen of Whittling"), None);
        assert_eq!(empty_pr.live_count(), 0);

        let mut book = PriceBook::new("Conquerors of Wraeclast");
        book.chaos_per_div = 40.0;
        book.ex_per_div = 400.0;
        let mk = |chaos: f64, divine: f64| poe2_core::market::Price {
            divine,
            exalted: divine * 400.0,
            chaos,
            listings: None,
            category: "Currency".to_string(),
            ..Default::default()
        };
        book.by_name
            .insert("Omen of Whittling".into(), mk(123.5, 123.5 / 40.0));
        book.by_name
            .insert("Omen of Light".into(), mk(0.0, 5.5)); // divine-only fallback conversion
        book.by_name
            .insert("Sanguar Thread".into(), mk(4.2, 4.2 / 40.0));
        book.by_name
            .insert("Perfect Exalted Orb".into(), mk(55.0, 55.0 / 40.0));
        book.by_name
            .insert("Greater Essence of Haste".into(), mk(1.25, 1.25 / 40.0));

        let pr = solver_prices_from_book(&book);
        assert!((pr.cpd - 40.0).abs() < 1e-9);
        assert!((pr.ex_per_div - 400.0).abs() < 1e-9);
        assert!((pr.price_chaos("Omen of Whittling").unwrap() - 123.5).abs() < 1e-9);
        assert!((pr.price_chaos("Omen of Light").unwrap() - 220.0).abs() < 1e-9);
        assert!((pr.price_chaos("Sanguar Thread").unwrap() - 4.2).abs() < 1e-9);
        assert!((pr.price_chaos("Perfect Exalted Orb").unwrap() - 55.0).abs() < 1e-9);
        assert!((pr.price_chaos("Greater Essence of Haste").unwrap() - 1.25).abs() < 1e-9);
        assert_eq!(pr.price_chaos("Essence of Horror"), None);
        assert_eq!(pr.live_count(), 5);
    }

    #[test]
    fn worker_uses_cached_live_surface_for_gloves_and_focus() {
        use poe2_merchant::live_surface::{
            LIVE_SURFACE_SCHEMA_VERSION, LiveSlotSurface, SurfaceListing, save_live_surface_atomic,
        };

        let tmp = std::env::temp_dir().join(format!(
            "poe2-craft-lab-surface-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let league_dir = league_state_dir(&tmp, "Standard");
        std::fs::create_dir_all(&league_dir).unwrap();

        let mk_focus = |id: &str, es: f64, res: f64, price: f64| SurfaceListing {
            id: id.into(),
            name: format!("Focus {id}"),
            base_type: "Sacred Focus".into(),
            ilvl: 82,
            sockets: 1,
            ms: 0,
            has_horror: false,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: es,
            proj_es: es,
            ele_res: res,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 1,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 25.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
            eff_res_score: res + 31.25,
            fractured: false,
            crafted: false,
            desecrated: true,
            corrupted: false,
            price_amount: price,
            price_currency: "divine".into(),
            price_div: price,
            price_label: format!("{price:.0}d"),
            indexed_utc: String::new(),
            key_stats: String::new(),
            source_query: "test".into(),
            ..Default::default()
        };
        let focus_surf = LiveSlotSurface {
            schema_version: LIVE_SURFACE_SCHEMA_VERSION,
            league: "Standard".into(),
            slot_key: "Focus".into(),
            slot_id: poe2_craft_solver::state::SLOT_FOCUS,
            fetched_at_utc: String::new(),
            fetched_at_epoch_s: 0,
            chaos_per_div: 22.5,
            ex_per_div: 250.0,
            queries: Vec::new(),
            listings: vec![
                mk_focus("f1", 415.0, 80.0, 44.0),
                mk_focus("f2", 420.0, 82.0, 48.0),
                mk_focus("f3", 425.0, 84.0, 50.0),
                mk_focus("f4", 435.0, 85.0, 54.0),
            ],
            clean_base_floor_by_base: Default::default(),
            ..Default::default()
        };
        save_live_surface_atomic(&live_surface_path(&league_dir, "Focus"), &focus_surf).unwrap();

        let (evt_tx, evt_rx) = mpsc::channel();
        let req_tx = spawn_craft_lab_worker(
            tmp.clone(),
            tmp.clone(),
            "Standard".into(),
            PriceBook::new("Standard"),
            evt_tx,
        )
        .unwrap();
        let _ = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("init");

        let focus_txt = "\
Item Class: Foci
Rarity: Rare
Eagle Weaver
Sacred Focus
--------
Quality: +20% (augmented)
Energy Shield: 420 (augmented)
--------
Sockets: S
--------
Item Level: 82
--------
18% increased Armour, Evasion and Energy Shield (rune)
--------
{ Prefix Modifier \"Unassailable\" (Tier: 1) — Energy Shield }
93(92-100)% increased Energy Shield
{ Prefix Modifier \"Incandescent\" (Tier: 1) — Energy Shield }
+85(81-90) to maximum Energy Shield
{ Desecrated Prefix Modifier \"Amanamu's\" (Tier: 1) — Minion, Gem }
+1 to Level of all Minion Skills
{ Suffix Modifier \"of Ephij\" (Tier: 1) — Elemental, Lightning, Resistance }
+45(41-45)% to Lightning Resistance
{ Suffix Modifier \"of the Ice\" (Tier: 2) — Elemental, Cold, Resistance }
+37(36-40)% to Cold Resistance
{ Suffix Modifier \"of Suffusion\" (Tier: 1) — Energy Shield }
26(24-27)% increased Energy Shield Recharge Rate";

        req_tx
            .send(CraftLabReq::SolveText {
                req_id: 11,
                item_text: focus_txt.into(),
                depth: DEFAULT_SOLVE_DEPTH,
                include_mdp: false,
                auto_triggered: false,
            })
            .unwrap();

        let mut solved_snap = None;
        for _ in 0..4 {
            if let CraftLabEvt::Snapshot(s) = evt_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("solve")
                && !s.solving
                && s.report.is_some()
            {
                solved_snap = Some(s);
                break;
            }
        }
        let snap = solved_snap.expect("focus snap");
        assert_eq!(snap.last_req_id, 11);
        assert_eq!(snap.valuation_source, "LiveSurface");
        assert!(snap.live_comps_count > 0);
        assert!(snap.live_comps_min_d.is_some());
        assert!(snap.live_comps_max_d.is_some());
        let rep = snap.report.expect("focus report");
        assert_eq!(rep.slot_key, "Focus");
        assert!(
            rep.engine.contains("Live Trade2 Surface"),
            "worker should use cached LiveSurfaceValuator for Focus, got engine={}",
            rep.engine
        );
        assert!(
            (42.0..=56.0).contains(&rep.current_median_q50_d),
            "expected Eagle Weaver in 42-56d, got {}",
            rep.current_median_q50_d
        );
        assert_eq!(
            rep.ranked_lines.first().map(|m| m.kind.as_str()),
            Some("STOP"),
            "finished Eagle Weaver must recommend STOP"
        );

        let _ = req_tx.send(CraftLabReq::Shutdown);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_wave2_worker_skips_non_craftable_currency_and_logs_schema_v2() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2_worker_wave2_v2_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let (evt_tx, evt_rx) = mpsc::channel();
        let req_tx = spawn_craft_lab_worker(
            tmp.clone(),
            tmp.clone(),
            "Standard".into(),
            PriceBook::new("Standard"),
            evt_tx,
        )
        .unwrap();
        let _ = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("init");

        // 1. Send a non-craftable Stackable Currency (Exalted Orb) -> MUST NOT log to craft_history.jsonl
        let exalted = "Item Class: Stackable Currency\nRarity: Currency\nExalted Orb\n--------\nStack Size: 10/20";
        req_tx
            .send(CraftLabReq::SolveText {
                req_id: 1,
                item_text: exalted.into(),
                depth: DEFAULT_SOLVE_DEPTH,
                include_mdp: false,
                auto_triggered: false,
            })
            .unwrap();
        let mut saw_skip = false;
        for _ in 0..3 {
            if let Ok(CraftLabEvt::Snapshot(s)) =
                evt_rx.recv_timeout(std::time::Duration::from_secs(5))
                && !s.solving
                && s.last_error
                    .as_deref()
                    .is_some_and(|e| e.contains("non-craftable"))
            {
                assert!(
                    s.report.is_none(),
                    "non-craftable Exalted Orb must NOT produce a craft report / Vendor for Gold"
                );
                saw_skip = true;
                break;
            }
        }
        assert!(saw_skip, "worker must report non-craftable skip on manual paste");
        // Auto-triggered non-craftable emits SolveSkipped { req_id } so HUD never spins!
        req_tx
            .send(CraftLabReq::SolveText {
                req_id: 2,
                item_text: exalted.into(),
                depth: DEFAULT_SOLVE_DEPTH,
                include_mdp: false,
                auto_triggered: true,
            })
            .unwrap();
        let skipped_evt = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("auto non-craftable must emit SolveSkipped");
        assert!(
            matches!(skipped_evt, CraftLabEvt::SolveSkipped { req_id: 2 }),
            "expected SolveSkipped {{ req_id: 2 }}, got {skipped_evt:?}"
        );
        let hist_path = poe2_merchant::craft_history_path(&tmp.join("leagues").join("standard"));
        assert!(
            poe2_merchant::read_history_tail(&hist_path, 10).is_empty(),
            "non-craftable clipboard item MUST NOT be logged to craft_history.jsonl"
        );

        // 2. Send a real craftable Boot -> MUST solve at DEFAULT_SOLVE_DEPTH (auto 4 on 3P/3S) and log Schema v2
        let boot = "Item Class: Boots\nRarity: Rare\nWrath Road\nElaborate Sandals\n--------\nEnergy Shield: 120 (augmented)\n--------\nSockets: S S \n--------\nItem Level: 82\n--------\n{ Prefix Modifier \"Hellion's\" (Tier: 1) — Speed }\n35% increased Movement Speed\n{ Prefix Modifier \"Protective\" (Tier: 5) — Energy Shield }\n54(43-55)% increased Energy Shield\n{ Prefix Modifier \"Gentian\" (Tier: 2) — Mana }\n+98(90-104) to maximum Mana\n{ Suffix Modifier \"of the Virtuoso\" (Tier: 1) — Attribute }\n+33(31-33) to Intelligence\n{ Suffix Modifier \"of the Kiln\" (Tier: 5) — Elemental, Fire, Resistance }\n+24(21-25)% to Fire Resistance\n{ Suffix Modifier \"of the Troll\" (Tier: 3) — Life }\n11.2(9.1-13) Life Regeneration per second";
        req_tx
            .send(CraftLabReq::SolveText {
                req_id: 3,
                item_text: boot.into(),
                depth: DEFAULT_SOLVE_DEPTH,
                include_mdp: false,
                auto_triggered: false,
            })
            .unwrap();
        let mut solved_rep = None;
        for _ in 0..5 {
            if let Ok(CraftLabEvt::Snapshot(s)) =
                evt_rx.recv_timeout(std::time::Duration::from_secs(10))
                && !s.solving
                && s.report.is_some()
            {
                solved_rep = s.report;
                break;
            }
        }
        let rep = solved_rep.expect("worker must solve Wrath Road boot");
        assert_eq!(rep.depth, 4, "clean 3P/3S boot must auto-bump depth 3 -> 4");

        let tail = poe2_merchant::read_history_tail(&hist_path, 10);
        assert_eq!(tail.len(), 1, "must log exactly 1 Schema v2 record for Wrath Road");
        let rec = &tail[0];
        assert_eq!(rec.schema_version, poe2_merchant::CRAFT_HISTORY_SCHEMA_VERSION);
        assert_eq!(rec.source, "desktop_ui");
        assert_eq!(rec.depth, 4);
        assert_eq!(rec.sockets, 2);
        assert_eq!(rec.n_prefixes, 3);
        assert_eq!(rec.n_suffixes, 3);
        assert!(!rec.alternatives.is_empty(), "must log top alternatives");
        assert!(!rec.plan_steps.is_empty(), "must log plan_steps");
        assert!(rec.projected_es.is_some(), "must log projected_es");

        // 3. Sanctified item MUST be permanently locked (STOP only) in desktop_ui worker just like pcb.exe
        let sanctified = "Item Class: Body Armours\nRarity: Rare\nDread Curtain\nVile Robe\n--------\nQuality: +29% (augmented)\nEnergy Shield: 973 (augmented)\n--------\nSockets: S S S\nItem Level: 79\n--------\n{ Fractured Prefix Modifier \"Exarch's\" (Tier: 2) }\n38% increased Energy Shield\n+35 to maximum Life\n{ Prefix Modifier \"Unfaltering\" (Tier: 1) }\n90% increased Energy Shield\n--------\nSanctified\n--------\nFractured Item";
        req_tx
            .send(CraftLabReq::SolveText {
                req_id: 4,
                item_text: sanctified.into(),
                depth: DEFAULT_SOLVE_DEPTH,
                include_mdp: false,
                auto_triggered: false,
            })
            .unwrap();
        let mut sanc_snap = None;
        for _ in 0..5 {
            if let Ok(CraftLabEvt::Snapshot(s)) =
                evt_rx.recv_timeout(std::time::Duration::from_secs(10))
                && !s.solving
                && s.report.as_ref().is_some_and(|r| r.item.contains("Dread Curtain"))
            {
                sanc_snap = Some(s);
                break;
            }
        }
        let ss = sanc_snap.expect("worker must solve Sanctified Dread Curtain");
        let srep = ss.report.expect("sanctified report");
        assert!(srep.corrupted, "Sanctified item must set corrupted/locked flag");
        assert_eq!(srep.ranked_lines.len(), 1, "Sanctified item must allow STOP only");
        assert_eq!(srep.ranked_lines[0].kind, "STOP");

        let _ = req_tx.send(CraftLabReq::Shutdown);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn worker_set_min_craft_net_re_evaluates_current_item_live() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2-craft-lab-min-net-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let (evt_tx, evt_rx) = mpsc::channel();
        let req_tx = spawn_craft_lab_worker(
            tmp.clone(),
            tmp.clone(),
            "Standard".into(),
            PriceBook::new("Standard"),
            evt_tx,
        )
        .unwrap();
        let _ = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("init");

        req_tx
            .send(CraftLabReq::SolveText {
                req_id: 1,
                item_text: SAMPLE_BOOTS.to_string(),
                depth: DEFAULT_SOLVE_DEPTH,
                include_mdp: false,
                auto_triggered: false,
            })
            .unwrap();

        let mut base_snap = None;
        for _ in 0..4 {
            if let CraftLabEvt::Snapshot(s) = evt_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("solve")
                && !s.solving
                && s.report.is_some()
            {
                base_snap = Some(s);
                break;
            }
        }
        let base_snap = base_snap.expect("base solved snap");
        let base_rep = base_snap.report.expect("base report");
        let orig_top = base_rep.ranked_lines[0].clone();

        // Raise threshold well above any move's gain -> re-evaluates immediately on SetMinCraftNet
        req_tx.send(CraftLabReq::SetMinCraftNet(500.0)).unwrap();
        let CraftLabEvt::Snapshot(high_snap) = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("high min net snapshot")
        else {
            panic!("expected snapshot");
        };
        assert!((high_snap.min_craft_net_div - 500.0).abs() < 1e-9);
        let high_rep = high_snap.report.expect("high report");
        if !orig_top.kind.eq_ignore_ascii_case("STOP") {
            assert_eq!(high_rep.ranked_lines[0].kind, "STOP");
            assert_eq!(high_rep.ranked_lines[1].short_name, orig_top.short_name);
            assert!(high_rep.min_net_skipped.is_some());
        }

        // Lower back to 0.0 -> restores original #1 immediately
        req_tx.send(CraftLabReq::SetMinCraftNet(0.0)).unwrap();
        let CraftLabEvt::Snapshot(off_snap) = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("off min net snapshot")
        else {
            panic!("expected snapshot");
        };
        let off_rep = off_snap.report.expect("off report");
        assert_eq!(off_rep.ranked_lines[0].short_name, orig_top.short_name);
        assert!(off_rep.min_net_skipped.is_none());

        let _ = req_tx.send(CraftLabReq::Shutdown);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn live_surface_valuator_cache_hits_memory_and_reloads_on_mtime_change() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2_ledger_surface_cache_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let surf_path = tmp.join("live_surface_boots_int.json");

        let sample_listing = poe2_merchant::live_surface::SurfaceListing {
            id: "b1".into(),
            name: "Sample Boot".into(),
            base_type: "Sekhema Sandals".into(),
            ilvl: 82,
            sockets: 2,
            ms: 35,
            has_horror: true,
            has_cbf: false,
            has_chill_imm: false,
            has_cb_imm: false,
            has_grenade: false,
            listed_es: 260.0,
            proj_es: 260.0,
            ele_res: 40.0,
            chaos_res: 0.0,
            int_attr: 0.0,
            rarity: 0.0,
            minion_skills: 0,
            spell_skills: 0,
            melee_skills: 0,
            proj_skills: 0,
            cast_speed: 0.0,
            atk_speed: 0.0,
            es_recharge: 0.0,
            crit_score: 0.0,
            more_spell_dmg: 0.0,
            flat_atk_dmg: 0.0,
            spirit: 0.0,
            quality: 20,
            eff_res_score: 40.0,
            fractured: false,
            crafted: true,
            desecrated: false,
            corrupted: false,
            price_amount: 15.0,
            price_currency: "divine".into(),
            price_div: 15.0,
            price_label: "15d".into(),
            indexed_utc: String::new(),
            key_stats: String::new(),
            source_query: "test".into(),
            ..Default::default()
        };
        let mut surf = poe2_merchant::live_surface::LiveSlotSurface {
            schema_version: poe2_merchant::live_surface::LIVE_SURFACE_SCHEMA_VERSION,
            league: "Standard".to_string(),
            slot_key: "Boots (INT)".to_string(),
            slot_id: SLOT_BOOTS,
            fetched_at_utc: "2026-12-21T00:00:00Z".to_string(),
            fetched_at_epoch_s: 1_766_275_200,
            chaos_per_div: 22.5,
            ex_per_div: 250.0,
            queries: Vec::new(),
            listings: vec![sample_listing],
            clean_base_floor_by_base: Default::default(),
            ..Default::default()
        };
        poe2_merchant::live_surface::save_live_surface_atomic(&surf_path, &surf).unwrap();

        let mut cache: HashMap<PathBuf, (SystemTime, LiveSurfaceValuator)> = HashMap::new();
        {
            let v1 = load_live_surface_valuator_cached(&surf_path, &mut cache)
                .expect("first load parses from disk");
            assert_eq!(v1.surface().fetched_at_epoch_s, 1_766_275_200);
        }
        assert_eq!(cache.len(), 1);
        // Second call with unchanged mtime hits in-memory cache (0ms disk/JSON parse)
        let ptr_before = cache.get(&surf_path).unwrap().1.surface() as *const _;
        let ptr_after = load_live_surface_valuator_cached(&surf_path, &mut cache)
            .expect("cached hit")
            .surface() as *const _;
        assert_eq!(ptr_before, ptr_after, "unchanged mtime must reuse cached LiveSurfaceValuator");

        // Update file with a bumped mtime and new timestamp -> cache must reload cleanly
        std::thread::sleep(std::time::Duration::from_millis(25));
        surf.fetched_at_epoch_s = 1_766_275_999;
        poe2_merchant::live_surface::save_live_surface_atomic(&surf_path, &surf).unwrap();
        let v2 = load_live_surface_valuator_cached(&surf_path, &mut cache)
            .expect("reloaded after mtime change");
        assert_eq!(v2.surface().fetched_at_epoch_s, 1_766_275_999);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn attack_weapon_telemetry_never_sets_projected_es() {
        let xbow = "\
Item Class: Crossbows
Rarity: Rare
Honour Core
Infernal Crossbow
--------
Physical Damage: 25-149 (augmented)
Elemental Damage: 127-239 (fire), 31-54 (cold)
Critical Hit Chance: 5.00%
Attacks per Second: 1.50
--------
Sockets: S S
--------
Item Level: 82
--------
{ Prefix Modifier \"Cremating\" (Tier: 2) — Damage, Elemental, Fire, Attack }
Adds 117(93-119) to 182(142-182) Fire Damage
{ Suffix Modifier \"of the Sniper\" (Tier: 1) }
+5 to Level of all Projectile Skills";
        let engine = CraftSolverEngine::load_optional(None, None);
        let parsed = engine.parse_item(xbow).expect("parse crossbow");
        let telem = build_telemetry_from_parsed(&parsed, false, None, 0, &[]);
        assert_eq!(
            telem.projected_es, None,
            "attack weapon telemetry must NOT populate projected_es with weapon DPS"
        );
        assert_eq!(telem.observed_es, None);
    }

    #[test]
    fn set_league_clears_stale_state_reload_surface_pushes_and_new_veiled_item_clears_unveil() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2_craft_lab_state_hygiene_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let (evt_tx, evt_rx) = mpsc::channel();
        let req_tx = spawn_craft_lab_worker(
            tmp.clone(),
            tmp.clone(),
            "Standard".into(),
            PriceBook::new("Standard"),
            evt_tx,
        )
        .unwrap();
        let _ = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("init");

        let recv_settled_snap = |rx: &mpsc::Receiver<CraftLabEvt>| -> CraftLabSnapshot {
            for _ in 0..5 {
                if let CraftLabEvt::Snapshot(s) =
                    rx.recv_timeout(std::time::Duration::from_secs(5)).expect("snap")
                    && !s.solving
                {
                    return *s;
                }
            }
            panic!("did not receive settled snapshot");
        };

        // 1. Solve Item A and attach an unveil card
        let veiled_a = format!("{SAMPLE_BOOTS}\nUnrevealed Desecrated Modifier");
        req_tx
            .send(CraftLabReq::SolveText {
                req_id: 1,
                item_text: veiled_a.clone(),
                depth: DEFAULT_SOLVE_DEPTH,
                include_mdp: false,
                auto_triggered: false,
            })
            .unwrap();
        let s1 = recv_settled_snap(&evt_rx);
        assert!(s1.report.is_some());

        let dummy_card = poe2_core::models::HudUnveilCard {
            modal_title: "WELL OF SOULS".into(),
            item_name: "Item A".into(),
            base_type: "Sekhema Sandals".into(),
            slot_key: "Boots (INT)".into(),
            ilvl: 82,
            reroll_ev_div: 1.0,
            recommend_reroll: false,
            verdict_banner: "PICK #1".into(),
            choices: Vec::new(),
            elapsed_ms: 12,
            modal_right_x: None,
            choice_y_centers: Vec::new(),
        };
        req_tx
            .send(CraftLabReq::SetUnveilCard(Some(dummy_card)))
            .unwrap();
        let s_card = recv_settled_snap(&evt_rx);
        assert!(s_card.last_unveil_card.is_some());

        // 2. Solving a DIFFERENT item B that ALSO has an unrevealed veil MUST clear Item A's unveil card
        let veiled_b = veiled_a.replace("Grim Tread", "Gale Stride");
        assert_ne!(veiled_a, veiled_b);
        req_tx
            .send(CraftLabReq::SolveText {
                req_id: 2,
                item_text: veiled_b,
                depth: DEFAULT_SOLVE_DEPTH,
                include_mdp: false,
                auto_triggered: false,
            })
            .unwrap();
        let s2 = recv_settled_snap(&evt_rx);
        assert!(
            s2.last_unveil_card.is_none(),
            "different item with unrevealed veil must clear previous item's unveil card"
        );

        // 3. ReloadSurface MUST push a fresh snapshot to the UI channel
        let prev_seq = s2.seq;
        req_tx
            .send(CraftLabReq::ReloadSurface("Boots (INT)".into()))
            .unwrap();
        let s_reload = recv_settled_snap(&evt_rx);
        assert!(
            s_reload.seq > prev_seq,
            "ReloadSurface must push an updated snapshot"
        );

        // 4. SetLeague MUST clear report, last_raw_text, last_unveil_card, live_comps, and surface metadata
        req_tx
            .send(CraftLabReq::SetLeague("Conquerors of Wraeclast".into()))
            .unwrap();
        let s_league = recv_settled_snap(&evt_rx);
        assert_eq!(s_league.league, "Conquerors of Wraeclast");
        assert!(s_league.report.is_none());
        assert!(s_league.last_raw_text.is_none());
        assert!(s_league.last_unveil_card.is_none());
        assert!(s_league.live_comps.is_none());
        assert!(!s_league.surface_used);
        assert_eq!(s_league.surface_listings, 0);
        assert!(s_league.surface_age_secs.is_none());

        // Changing SetMinCraftNet after SetLeague must NOT resurrect old league's last_raw_report!
        req_tx.send(CraftLabReq::SetMinCraftNet(2.0)).unwrap();
        let s_after_net = recv_settled_snap(&evt_rx);
        assert!(
            s_after_net.report.is_none(),
            "SetMinCraftNet after SetLeague must not resurrect old league report"
        );

        let _ = req_tx.send(CraftLabReq::Shutdown);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
