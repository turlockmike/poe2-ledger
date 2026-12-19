//! Dedicated background worker thread for the native GPUI Craft Lab tab.
//!
//! Owns a `poe2_craft_solver::CraftSolverEngine`, hot-reloads per-league `eval_trees_1_0.bin`
//! and `poe2db_1_0.json` from `league_state_dir(&state_dir, &league)` via mtime checks before
//! every solve, tracks live Divine currency rates, and maintains a deduplicated 25-item
//! `Ctrl+C` solve history pushed back to the companion snapshot via `mpsc`.

use chrono::Utc;
use poe2_core::market::PriceBook;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::{CraftSolverEngine, SolveReport, SolverPrices};
use poe2_merchant::brief::{CraftBrief, CraftBriefOptions, build_craft_brief};
use poe2_merchant::history::{
    CRAFT_HISTORY_SCHEMA_VERSION, CraftHistoryRecord, append_history_record, hash_item_text,
    read_history_tail,
};
use poe2_merchant::live_comps::{LiveCompQueryInput, LiveCompsResult, fetch_live_comps};
use poe2_merchant::neon_judge::{
    DEFAULT_NEON_MODEL, NeonJudgeOptions, NeonJudgeResult, append_judge_eval_case, judge_with_neon,
};
use poe2_merchant::paths::craft_history_path;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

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
    SolveText {
        item_text: String,
        depth: u8,
        include_mdp: bool,
        auto_triggered: bool,
    },
    FetchLiveComps {
        no_cache: bool,
    },
    SetNeonAuto(bool),
    SetNeonModel(String),
    AskNeon {
        no_cache: bool,
    },
    FlagNeon {
        note: String,
    },
    /// Internal completion callback from the background `poe2-neon-judge` thread.
    NeonCompleted {
        generation: u64,
        raw_text: String,
        brief: Option<Box<CraftBrief>>,
        result: Box<Result<NeonJudgeResult, String>>,
    },
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum CraftLabEvt {
    Snapshot(Box<CraftLabSnapshot>),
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
    pub live_comps_loading: bool,
    #[serde(default)]
    pub live_comps_error: Option<String>,
    #[serde(default)]
    pub live_comps: Option<LiveCompsResult>,
    #[serde(default = "default_neon_auto")]
    pub neon_auto: bool,
    #[serde(default = "default_neon_model")]
    pub neon_model: String,
    #[serde(default)]
    pub neon_loading: bool,
    #[serde(default)]
    pub neon_error: Option<String>,
    #[serde(default)]
    pub neon_verdict: Option<NeonJudgeResult>,
    #[serde(default)]
    pub neon_brief: Option<CraftBrief>,
    #[serde(default)]
    pub neon_flagged: bool,
    #[serde(default)]
    pub neon_flag_notice: Option<String>,
    pub history: Vec<CraftHistoryEntry>,
}

fn default_neon_auto() -> bool {
    true
}

fn default_neon_model() -> String {
    DEFAULT_NEON_MODEL.to_string()
}

pub fn spawn_craft_lab_worker(
    state_dir: PathBuf,
    data_dir: PathBuf,
    initial_league: String,
    initial_price_book: PriceBook,
    evt_tx: mpsc::Sender<CraftLabEvt>,
) -> std::io::Result<mpsc::Sender<CraftLabReq>> {
    spawn_craft_lab_worker_with_neon_default(
        state_dir,
        data_dir,
        initial_league,
        initial_price_book,
        true,
        evt_tx,
    )
}

pub fn spawn_craft_lab_worker_with_neon_default(
    state_dir: PathBuf,
    data_dir: PathBuf,
    initial_league: String,
    initial_price_book: PriceBook,
    initial_neon_auto: bool,
    evt_tx: mpsc::Sender<CraftLabEvt>,
) -> std::io::Result<mpsc::Sender<CraftLabReq>> {
    let (req_tx, req_rx) = mpsc::channel::<CraftLabReq>();
    let self_req_tx = req_tx.clone();
    std::thread::Builder::new()
        .name("poe2-craft-lab".into())
        .spawn(move || {
            run_craft_lab_worker(
                state_dir,
                data_dir,
                initial_league,
                initial_price_book,
                initial_neon_auto,
                req_rx,
                self_req_tx,
                evt_tx,
            );
        })?;
    Ok(req_tx)
}

fn load_engine_for_league(
    state_dir: &Path,
    league: &str,
    prices: SolverPrices,
) -> CraftSolverEngine {
    let dir = league_state_dir(state_dir, league);
    let gbdt_path = dir.join("eval_trees_1_0.bin");
    let poe2db_path = dir.join("poe2db_1_0.json");
    let mut engine = CraftSolverEngine::load_optional(Some(&gbdt_path), Some(&poe2db_path));
    engine.set_prices(prices);
    engine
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

/// Build a persistent JSONL [`CraftHistoryRecord`] from a solved item report.
pub fn build_history_record(
    league: &str,
    report: &SolveReport,
    raw_text: &str,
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
            if !m.target_slot_id.is_empty() && !m.target_mod_text.is_empty() {
                format!("{}: {}", m.target_slot_id, m.target_mod_text)
            } else if !m.target_mod_text.is_empty() {
                m.target_mod_text.clone()
            } else {
                m.target_slot_id.clone()
            }
        })
        .unwrap_or_default();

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

#[allow(clippy::too_many_arguments)]
fn spawn_neon_judge_job(
    generation: u64,
    gen_counter: Arc<AtomicU64>,
    state_dir: PathBuf,
    data_dir: PathBuf,
    league: String,
    prices: SolverPrices,
    model: String,
    no_cache: bool,
    raw_text: String,
    callback_tx: mpsc::Sender<CraftLabReq>,
) {
    let raw_for_thread = raw_text.clone();
    let tx_for_thread = callback_tx.clone();
    let spawn_res = std::thread::Builder::new()
        .name("poe2-neon-judge".into())
        .spawn(move || {
            if gen_counter.load(Ordering::Acquire) != generation {
                return;
            }
            let league_dir = league_state_dir(&state_dir, &league);
            let poe2db_league = league_dir.join("poe2db_1_0.json");
            let poe2db_data = data_dir.join("poe2db_1_0.json");
            let poe2db_path = if poe2db_league.is_file() {
                Some(poe2db_league)
            } else if poe2db_data.is_file() {
                Some(poe2db_data)
            } else {
                None
            };
            let mut engine = CraftSolverEngine::load_optional(None, poe2db_path.as_deref());
            engine.set_prices(prices);

            let brief_opts = CraftBriefOptions {
                league: league.clone(),
                league_dir: league_dir.clone(),
                data_dir: Some(data_dir),
                live_comps: true,
                no_cache_comps: no_cache,
            };
            let brief = match build_craft_brief(&raw_for_thread, &mut engine, &brief_opts) {
                Ok(b) => b,
                Err(err) => {
                    let _ = tx_for_thread.send(CraftLabReq::NeonCompleted {
                        generation,
                        raw_text: raw_for_thread,
                        brief: None,
                        result: Box::new(Err(format!("Brief build failed: {err}"))),
                    });
                    return;
                }
            };

            if gen_counter.load(Ordering::Acquire) != generation {
                return;
            }

            let mut judge_opts = NeonJudgeOptions::new(league_dir);
            judge_opts.model = model;
            judge_opts.no_cache = no_cache;

            let res = judge_with_neon(&brief, &judge_opts).map_err(|e| e.to_string());
            if gen_counter.load(Ordering::Acquire) != generation {
                return;
            }
            let _ = tx_for_thread.send(CraftLabReq::NeonCompleted {
                generation,
                raw_text: raw_for_thread,
                brief: Some(Box::new(brief)),
                result: Box::new(res),
            });
        });

    if let Err(err) = spawn_res {
        let _ = callback_tx.send(CraftLabReq::NeonCompleted {
            generation,
            raw_text,
            brief: None,
            result: Box::new(Err(format!("Failed to spawn Neon Judge thread: {err}"))),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn run_craft_lab_worker(
    state_dir: PathBuf,
    data_dir: PathBuf,
    initial_league: String,
    initial_price_book: PriceBook,
    initial_neon_auto: bool,
    req_rx: mpsc::Receiver<CraftLabReq>,
    self_req_tx: mpsc::Sender<CraftLabReq>,
    evt_tx: mpsc::Sender<CraftLabEvt>,
) {
    let mut league = initial_league;
    let initial_prices = solver_prices_from_book(&initial_price_book);
    let mut engine = load_engine_for_league(&state_dir, &league, initial_prices);
    let mut next_history_id: u64 = 0;
    let neon_gen = Arc::new(AtomicU64::new(0));

    let mut snap = CraftLabSnapshot {
        league: league.clone(),
        neon_auto: initial_neon_auto,
        neon_model: DEFAULT_NEON_MODEL.to_string(),
        ..Default::default()
    };
    let initial_league_dir = league_state_dir(&state_dir, &league);
    snap.history = seed_history_from_disk(&initial_league_dir, &mut next_history_id);
    sync_engine_meta(&mut snap, &engine);
    tracing::info!(
        league = %league,
        gbdt_loaded = snap.gbdt_loaded,
        gbdt_slots = snap.gbdt_slots,
        poe2db_loaded = snap.poe2db_loaded,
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
                engine = load_engine_for_league(&state_dir, &league, prev_pr);
                snap.league = league.clone();
                let new_league_dir = league_state_dir(&state_dir, &league);
                snap.history = seed_history_from_disk(&new_league_dir, &mut next_history_id);
                sync_engine_meta(&mut snap, &engine);
                tracing::info!(
                    league = %league,
                    gbdt_loaded = snap.gbdt_loaded,
                    gbdt_slots = snap.gbdt_slots,
                    poe2db_loaded = snap.poe2db_loaded,
                    "craft lab worker switched league"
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
                item_text,
                depth,
                include_mdp,
                auto_triggered,
            } => {
                let trimmed = item_text.trim();
                if trimmed.is_empty() {
                    if !auto_triggered {
                        snap.last_error = Some(
                            "Clipboard is empty — hover a PoE2 item and press Ctrl+C (or Ctrl+Alt+C) first."
                                .to_string(),
                        );
                        push_snapshot(&mut snap, &evt_tx);
                    }
                    continue;
                }

                if engine.reload_if_changed() {
                    tracing::info!(league = %league, "hot-reloaded craft solver artifacts");
                }
                sync_engine_meta(&mut snap, &engine);

                snap.solving = true;
                if !auto_triggered {
                    snap.last_error = None;
                }
                push_snapshot(&mut snap, &evt_tx);

                let clamped_depth = depth.clamp(1, 4);
                let mut solved_raw_for_neon: Option<String> = None;
                match engine.solve_item(trimmed, clamped_depth, include_mdp) {
                    Ok(report) => {
                        record_history_entry(
                            &mut snap.history,
                            &mut next_history_id,
                            &report,
                            trimmed,
                            auto_triggered,
                        );
                        let league_dir = league_state_dir(&state_dir, &league);
                        let hist_path = craft_history_path(&league_dir);
                        let rec = build_history_record(&league, &report, trimmed);
                        if let Err(err) = append_history_record(&hist_path, &rec) {
                            tracing::warn!(
                                error = %err,
                                path = %hist_path.display(),
                                "best-effort craft_history.jsonl append failed"
                            );
                        }
                        snap.last_raw_text = Some(trimmed.to_string());
                        snap.last_error = None;
                        snap.live_comps = None;
                        snap.live_comps_error = None;
                        snap.live_comps_loading = false;
                        // Supersede any in-flight Neon Judge job cleanly
                        let _ = neon_gen.fetch_add(1, Ordering::AcqRel);
                        snap.neon_verdict = None;
                        snap.neon_brief = None;
                        snap.neon_error = None;
                        snap.neon_flagged = false;
                        snap.neon_flag_notice = None;
                        snap.neon_loading = snap.neon_auto;
                        snap.report = Some(report);
                        if snap.neon_auto {
                            solved_raw_for_neon = Some(trimmed.to_string());
                        }
                    }
                    Err(err) => {
                        if !auto_triggered {
                            snap.last_error = Some(format!("Could not parse PoE2 item: {err}"));
                        } else {
                            tracing::debug!(error = %err, "ignored non-craftable auto-clipboard text");
                        }
                    }
                }
                snap.solving = false;
                push_snapshot(&mut snap, &evt_tx);

                if let Some(raw_for_neon) = solved_raw_for_neon {
                    let next_g = neon_gen.fetch_add(1, Ordering::AcqRel) + 1;
                    spawn_neon_judge_job(
                        next_g,
                        Arc::clone(&neon_gen),
                        state_dir.clone(),
                        data_dir.clone(),
                        league.clone(),
                        engine.prices().clone(),
                        snap.neon_model.clone(),
                        false,
                        raw_for_neon,
                        self_req_tx.clone(),
                    );
                }
            }
            CraftLabReq::SetNeonAuto(on) => {
                snap.neon_auto = on;
                if !on {
                    let _ = neon_gen.fetch_add(1, Ordering::AcqRel);
                    snap.neon_loading = false;
                }
                push_snapshot(&mut snap, &evt_tx);
            }
            CraftLabReq::SetNeonModel(model) => {
                let clean = model.trim().to_string();
                if !clean.is_empty() && clean != snap.neon_model {
                    snap.neon_model = clean;
                    push_snapshot(&mut snap, &evt_tx);
                }
            }
            CraftLabReq::AskNeon { no_cache } => {
                let Some(raw) = snap.last_raw_text.clone() else {
                    snap.neon_error = Some("Solve an item first before asking Gemini Neon.".into());
                    push_snapshot(&mut snap, &evt_tx);
                    continue;
                };
                let next_g = neon_gen.fetch_add(1, Ordering::AcqRel) + 1;
                snap.neon_loading = true;
                snap.neon_error = None;
                snap.neon_flagged = false;
                snap.neon_flag_notice = None;
                push_snapshot(&mut snap, &evt_tx);
                spawn_neon_judge_job(
                    next_g,
                    Arc::clone(&neon_gen),
                    state_dir.clone(),
                    data_dir.clone(),
                    league.clone(),
                    engine.prices().clone(),
                    snap.neon_model.clone(),
                    no_cache,
                    raw,
                    self_req_tx.clone(),
                );
            }
            CraftLabReq::FlagNeon { note } => {
                if let (Some(raw), Some(brief), Some(res)) = (
                    snap.last_raw_text.as_deref(),
                    snap.neon_brief.as_ref(),
                    snap.neon_verdict.as_ref(),
                ) {
                    let league_dir = league_state_dir(&state_dir, &league);
                    match append_judge_eval_case(
                        &league_dir,
                        raw,
                        brief,
                        &res.verdict,
                        &res.model,
                        res.latency_ms,
                        &note,
                    ) {
                        Ok(()) => {
                            snap.neon_flagged = true;
                            snap.neon_flag_notice =
                                Some("Flagged for daily recalibration".to_string());
                        }
                        Err(err) => {
                            snap.neon_flag_notice =
                                Some(format!("Failed to save flag: {err}"));
                        }
                    }
                    push_snapshot(&mut snap, &evt_tx);
                }
            }
            CraftLabReq::NeonCompleted {
                generation,
                raw_text,
                brief,
                result,
            } => {
                if generation != neon_gen.load(Ordering::Acquire)
                    || snap.last_raw_text.as_deref() != Some(raw_text.as_str())
                {
                    continue;
                }
                snap.neon_loading = false;
                if let Some(b) = brief {
                    snap.neon_brief = Some(*b);
                }
                match *result {
                    Ok(res) => {
                        tracing::info!(
                            verdict = %res.verdict.verdict,
                            list_price = %res.verdict.list_price,
                            model = %res.model,
                            from_cache = res.from_cache,
                            latency_ms = res.latency_ms,
                            "Gemini Neon Judge verdict ready"
                        );
                        snap.neon_verdict = Some(res);
                        snap.neon_error = None;
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "Gemini Neon Judge unavailable");
                        snap.neon_error = Some(err);
                    }
                }
                push_snapshot(&mut snap, &evt_tx);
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
                        let mods: Vec<String> = parsed
                            .mods
                            .iter()
                            .filter(|m| !m.text.trim().is_empty())
                            .map(|m| {
                                if m.desecrated && !m.text.contains("(desecrated)") {
                                    format!("{} (desecrated)", m.text)
                                } else {
                                    m.text.clone()
                                }
                            })
                            .collect();
                        let input = LiveCompQueryInput {
                            league: league.clone(),
                            slot_key: parsed.slot_key,
                            base_type: parsed.base_type,
                            ilvl: parsed.ilvl,
                            es: parsed.energy_shield.max(0) as f64,
                            ev: parsed.evasion.max(0) as f64,
                            ar: parsed.armour.max(0) as f64,
                            total_dps: parsed.total_dps,
                            mods,
                        };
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
        let req_tx = spawn_craft_lab_worker_with_neon_default(
            tmp.clone(),
            tmp.clone(),
            "Standard".into(),
            init_book,
            false,
            evt_tx,
        )
        .unwrap();

        // Initial startup snapshot
        let CraftLabEvt::Snapshot(init) = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("initial snapshot");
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
            },
        );
        req_tx
            .send(CraftLabReq::SetPriceBook(Box::new(live_book)))
            .unwrap();
        let CraftLabEvt::Snapshot(updated) = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("updated price book snapshot");
        assert!((updated.chaos_per_div - 30.0).abs() < 0.01);
        assert_eq!(updated.live_prices_resolved, 2);

        // Solve sample boots
        req_tx
            .send(CraftLabReq::SolveText {
                item_text: SAMPLE_BOOTS.to_string(),
                depth: 2,
                include_mdp: false,
                auto_triggered: false,
            })
            .unwrap();

        let mut solved_snap = None;
        for _ in 0..4 {
            let CraftLabEvt::Snapshot(s) = evt_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .expect("solve snapshot");
            if !s.solving && s.report.is_some() {
                solved_snap = Some(s);
                break;
            }
        }
        let s = solved_snap.expect("solved snapshot");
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
        let req_tx2 = spawn_craft_lab_worker_with_neon_default(
            tmp.clone(),
            tmp.clone(),
            "Standard".into(),
            PriceBook::new("Standard"),
            false,
            evt_tx2,
        )
        .unwrap();
        let CraftLabEvt::Snapshot(restarted) = evt_rx2
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("restarted initial snapshot");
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
}
