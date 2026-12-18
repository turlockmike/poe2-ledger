//! Dedicated background worker thread for the native GPUI Craft Lab tab.
//!
//! Owns a `poe2_craft_solver::CraftSolverEngine`, hot-reloads per-league `eval_trees_1_0.bin`
//! and `poe2db_1_0.json` from `league_state_dir(&state_dir, &league)` via mtime checks before
//! every solve, tracks live Divine currency rates, and maintains a deduplicated 25-item
//! `Ctrl+C` solve history pushed back to the companion snapshot via `mpsc`.

use chrono::Utc;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::{CraftSolverEngine, SolveReport};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

pub const MAX_CRAFT_HISTORY: usize = 25;

#[derive(Debug, Clone)]
pub enum CraftLabReq {
    SetLeague(String),
    SetRates {
        chaos_per_div: f64,
        ex_per_div: f64,
    },
    SolveText {
        item_text: String,
        depth: u8,
        include_mdp: bool,
        auto_triggered: bool,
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
    pub solving: bool,
    pub last_error: Option<String>,
    pub last_raw_text: Option<String>,
    pub report: Option<SolveReport>,
    pub history: Vec<CraftHistoryEntry>,
}

pub fn spawn_craft_lab_worker(
    state_dir: PathBuf,
    initial_league: String,
    initial_chaos_per_div: f64,
    initial_ex_per_div: f64,
    evt_tx: mpsc::Sender<CraftLabEvt>,
) -> std::io::Result<mpsc::Sender<CraftLabReq>> {
    let (req_tx, req_rx) = mpsc::channel::<CraftLabReq>();
    std::thread::Builder::new()
        .name("poe2-craft-lab".into())
        .spawn(move || {
            run_craft_lab_worker(
                state_dir,
                initial_league,
                initial_chaos_per_div,
                initial_ex_per_div,
                req_rx,
                evt_tx,
            );
        })?;
    Ok(req_tx)
}

fn load_engine_for_league(
    state_dir: &Path,
    league: &str,
    chaos_per_div: f64,
    ex_per_div: f64,
) -> CraftSolverEngine {
    let dir = league_state_dir(state_dir, league);
    let gbdt_path = dir.join("eval_trees_1_0.bin");
    let poe2db_path = dir.join("poe2db_1_0.json");
    let mut engine = CraftSolverEngine::load_optional(Some(&gbdt_path), Some(&poe2db_path));
    apply_rates(&mut engine, chaos_per_div, ex_per_div);
    engine
}

fn apply_rates(engine: &mut CraftSolverEngine, chaos_per_div: f64, ex_per_div: f64) {
    let cur = engine.prices();
    let cpd = if chaos_per_div.is_finite() && chaos_per_div > 0.0 {
        chaos_per_div
    } else {
        cur.cpd
    };
    let epd = if ex_per_div.is_finite() && ex_per_div > 0.0 {
        ex_per_div
    } else {
        cur.ex_per_div
    };
    engine.set_currency_rates(cpd, epd);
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

fn run_craft_lab_worker(
    state_dir: PathBuf,
    initial_league: String,
    initial_chaos_per_div: f64,
    initial_ex_per_div: f64,
    req_rx: mpsc::Receiver<CraftLabReq>,
    evt_tx: mpsc::Sender<CraftLabEvt>,
) {
    let mut league = initial_league;
    let mut engine = load_engine_for_league(
        &state_dir,
        &league,
        initial_chaos_per_div,
        initial_ex_per_div,
    );
    let mut next_history_id: u64 = 0;

    let mut snap = CraftLabSnapshot {
        league: league.clone(),
        ..Default::default()
    };
    sync_engine_meta(&mut snap, &engine);
    tracing::info!(
        league = %league,
        gbdt_loaded = snap.gbdt_loaded,
        gbdt_slots = snap.gbdt_slots,
        poe2db_loaded = snap.poe2db_loaded,
        cpd = snap.chaos_per_div,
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
                let prev_pr = engine.prices();
                league = new_league;
                engine = load_engine_for_league(&state_dir, &league, prev_pr.cpd, prev_pr.ex_per_div);
                snap.league = league.clone();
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
            CraftLabReq::SetRates {
                chaos_per_div,
                ex_per_div,
            } => {
                let prev = engine.prices();
                apply_rates(&mut engine, chaos_per_div, ex_per_div);
                let next = engine.prices();
                if (prev.cpd - next.cpd).abs() > 0.005 || (prev.ex_per_div - next.ex_per_div).abs() > 0.05 {
                    sync_engine_meta(&mut snap, &engine);
                    push_snapshot(&mut snap, &evt_tx);
                }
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
                match engine.solve_item(trimmed, clamped_depth, include_mdp) {
                    Ok(report) => {
                        record_history_entry(
                            &mut snap.history,
                            &mut next_history_id,
                            &report,
                            trimmed,
                            auto_triggered,
                        );
                        snap.last_raw_text = Some(trimmed.to_string());
                        snap.last_error = None;
                        snap.report = Some(report);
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
        let req_tx =
            spawn_craft_lab_worker(tmp.clone(), "Standard".into(), 22.0, 250.0, evt_tx).unwrap();

        // Initial startup snapshot
        let CraftLabEvt::Snapshot(init) = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("initial snapshot");
        assert_eq!(init.league, "Standard");
        assert!(!init.gbdt_loaded);
        assert!((init.chaos_per_div - 22.0).abs() < 0.01);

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
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
