//! Dedicated background worker thread for the native GPUI Craft Lab tab and `Ctrl+C` Craft HUD.
//!
//! Powered by the V3 Unified Live Pricer + Concrete-Outcome Craft Advisor (`poe2_merchant::craft_advisor`)
//! and the 10-slot Declarative Recipe Scanner (`poe2_merchant::recipes`). Hot-reloads `poe2db_1_0.json`
//! via mtime checks, passes authenticated `POESESSID` for `45/305s` Trade2 headroom, tracks live
//! Divine currency rates, and maintains a deduplicated 25-item `Ctrl+C` solve history persisted to
//! `craft_history.jsonl`.

use chrono::Utc;
use poe2_core::market::PriceBook;
use poe2_core::state::league_state_dir;
use poe2_craft_solver::{Poe2Db, SolverPrices};
use poe2_merchant::craft_advisor::{
    CraftAdvisorReport, CraftAdvisorRequest, advise_item_v3, advise_item_v3_with_preview,
    rerank_advisor_moves,
};
use poe2_merchant::history::{
    CRAFT_HISTORY_SCHEMA_VERSION, CraftHistoryAlt, CraftHistoryRecord, append_history_record,
    hash_item_text, is_craftable_clipboard_item, read_history_tail,
};
use poe2_merchant::live_comps::LiveCompsResult;
use poe2_merchant::paths::craft_history_path;
use poe2_merchant::recipes::{
    RECIPES_SCHEMA_VERSION, RecipeEvalSheet, evaluate_recipe_live, load_recipe_catalog,
};
use poe2_merchant::v3_pricer::V3PriceSource;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::SystemTime;

pub const MAX_CRAFT_HISTORY: usize = 25;

/// Build live dynamic [`SolverPrices`] from a `poe.ninja` [`PriceBook`].
/// Falls back to `fallback_cpd` / `fallback_epd` when the book has missing/zero exchange rates,
/// and leaves unpriced currencies absent (gracefully skipped by the advisor).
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

/// Build an exact `item_name -> Divine` map from a [`PriceBook`] for live recipe material math.
pub fn orb_prices_div_from_book(book: &PriceBook) -> HashMap<String, f64> {
    let cpd = if book.chaos_per_div.is_finite() && book.chaos_per_div > 0.0 {
        book.chaos_per_div
    } else {
        22.5
    };
    let epd = if book.ex_per_div.is_finite() && book.ex_per_div > 0.0 {
        book.ex_per_div
    } else {
        250.0
    };
    let mut out = HashMap::with_capacity(book.by_name.len());
    for (name, p) in &book.by_name {
        let div = if p.divine.is_finite() && p.divine > 0.0 {
            p.divine
        } else if p.chaos.is_finite() && p.chaos > 0.0 {
            p.chaos / cpd
        } else if p.exalted.is_finite() && p.exalted > 0.0 {
            p.exalted / epd
        } else {
            continue;
        };
        out.insert(name.clone(), div);
    }
    out
}

#[derive(Debug, Clone)]
pub enum CraftLabReq {
    SetLeague(String),
    SetPriceBook(Box<PriceBook>),
    SetMinCraftNet(f64),
    SetUnveilCard(Option<poe2_core::models::HudUnveilCard>),
    RefreshRecipes {
        no_cache: bool,
    },
    SolveText {
        req_id: u64,
        item_text: String,
        auto_triggered: bool,
    },
    /// On-demand Live Trade2 Comps lookup triggered from the in-game overlay (`F9`) for a
    /// specific HUD request ID and item text (runs Stage B + Stage C in parallel).
    FetchLiveCompsForHud {
        req_id: u64,
        item_text: String,
        no_cache: bool,
    },
    FetchLiveComps {
        no_cache: bool,
    },
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum CraftLabEvt {
    QuickPreview {
        req_id: u64,
        report: Box<CraftAdvisorReport>,
        raw_text: String,
        cpd: f64,
    },
    Snapshot(Box<CraftLabSnapshot>),
    SolveSkipped { req_id: u64 },
    LiveCompsFailed { req_id: u64, reason: String },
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
    #[serde(default)]
    pub advisor_report: Option<CraftAdvisorReport>,
    #[serde(default)]
    pub recipes_sheet: Option<RecipeEvalSheet>,
    #[serde(default)]
    pub recipes_loading: bool,
    #[serde(default)]
    pub recipes_error: Option<String>,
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

fn read_poe_session_cookie() -> Option<String> {
    #[cfg(windows)]
    {
        poe2_win::credential::read_poe_session()
    }
    #[cfg(not(windows))]
    {
        None
    }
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

fn recipes_sheet_path(league_dir: &Path) -> PathBuf {
    league_dir.join("recipes_eval_sheet.json")
}

struct CachedPoe2Db {
    path: Option<PathBuf>,
    mtime: Option<SystemTime>,
    db: Poe2Db,
    loaded: bool,
}

impl CachedPoe2Db {
    fn load(state_dir: &Path, data_dir: &Path, league: &str) -> Self {
        let mut s = Self {
            path: None,
            mtime: None,
            db: Poe2Db::empty(),
            loaded: false,
        };
        s.reload_if_changed(state_dir, data_dir, league);
        s
    }

    fn reload_if_changed(&mut self, state_dir: &Path, data_dir: &Path, league: &str) -> bool {
        let path = resolve_artifact_path(state_dir, data_dir, league, "poe2db_1_0.json");
        let Ok(mtime) = std::fs::metadata(&path).and_then(|m| m.modified()) else {
            return false;
        };
        if self.path.as_deref() == Some(path.as_path()) && self.mtime == Some(mtime) {
            return false;
        }
        match Poe2Db::load_from_file(&path) {
            Ok(db) => {
                self.path = Some(path);
                self.mtime = Some(mtime);
                self.loaded = db.slot_count() > 0;
                self.db = db;
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, path = %path.display(), "failed to reload poe2db_1_0.json");
                false
            }
        }
    }
}

fn sync_meta(snap: &mut CraftLabSnapshot, db_loaded: bool, prices: &SolverPrices) {
    snap.poe2db_loaded = db_loaded;
    snap.chaos_per_div = prices.cpd;
    snap.ex_per_div = prices.ex_per_div;
    snap.live_prices_resolved = prices.live_count().min(u16::MAX as usize) as u16;
    snap.fallback_prices_used = 0;
}

fn push_snapshot(snap: &mut CraftLabSnapshot, evt_tx: &mpsc::Sender<CraftLabEvt>) {
    snap.seq = snap.seq.saturating_add(1);
    let _ = evt_tx.send(CraftLabEvt::Snapshot(Box::new(snap.clone())));
}

/// Re-apply `min_craft_net_div` hurdle in-memory on an already-evaluated [`CraftAdvisorReport`]
/// (`0ms`, zero subprocess/network calls) so toggling the Min Profit preset pills re-ranks instantly.
///
/// Delegates to [`poe2_merchant::craft_advisor::rerank_advisor_moves`] so GPUI/HUD re-ranking
/// never diverges from the advisor's canonical `UNVEIL` priority and hurdle math.
pub fn apply_min_craft_net_to_advisor_report(
    report: &mut CraftAdvisorReport,
    min_craft_net_div: f64,
) {
    report.alternatives =
        rerank_advisor_moves(&report.alternatives, report.pricing.fair_div, min_craft_net_div);
    if let Some(first) = report.alternatives.first() {
        report.verdict = first.clone();
    }
}

/// Parse an optional hideout merchant buyout ask (`Note: ~b/o 5 divine`, `Note: ~price 80 chaos`)
/// from raw PoE2 clipboard text into `(divines, compact_label)`.
pub fn parse_listed_ask_from_raw(raw_text: &str, cpd: f64, epd: f64) -> Option<(f64, String)> {
    let eff_cpd = if cpd.is_finite() && cpd > 0.0 { cpd } else { 22.5 };
    let eff_epd = if epd.is_finite() && epd > 0.0 { epd } else { 250.0 };
    for line in raw_text.lines().rev().take(8) {
        let trimmed = line.trim();
        let Some(rest) = trimmed
            .strip_prefix("Note:")
            .map(str::trim)
        else {
            continue;
        };
        let body = rest
            .strip_prefix("~b/o")
            .or_else(|| rest.strip_prefix("~price"))
            .map(str::trim)?;
        let mut parts = body.split_whitespace();
        let amt_s = parts.next()?;
        let cur_s = parts.next()?.to_ascii_lowercase();
        let amt: f64 = if let Some((num, den)) = amt_s.split_once('/') {
            let n: f64 = num.parse().ok()?;
            let d: f64 = den.parse().ok()?;
            if d > 0.0 { n / d } else { return None }
        } else {
            amt_s.parse().ok()?
        };
        if !amt.is_finite() || amt <= 0.0 {
            continue;
        }
        let (div, short_unit) = match cur_s.as_str() {
            "divine" | "div" | "d" => (amt, "d"),
            "chaos" | "c" => (amt / eff_cpd, "c"),
            "exalted" | "exalt" | "ex" => (amt / eff_epd, "ex"),
            "mirror" => (amt * 1_000.0, "mir"),
            _ => continue,
        };
        let label = if (amt - amt.round()).abs() < 0.05 {
            format!("{:.0}{short_unit}", amt.round())
        } else {
            format!("{amt:.1}{short_unit}")
        };
        return Some((div, label));
    }
    None
}

fn report_display_title(report: &CraftAdvisorReport) -> String {
    let name = report.item_name.trim();
    let base = report.base_type.trim();
    let core = if name.is_empty() {
        base.to_string()
    } else if base.is_empty() || name.eq_ignore_ascii_case(base) {
        name.to_string()
    } else {
        format!("{name} ({base})")
    };
    if report.ilvl > 0 && !core.is_empty() {
        format!("{core} (i{})", report.ilvl)
    } else if core.is_empty() {
        report.slot_key.clone()
    } else {
        core
    }
}

/// Insert a solved item into the bounded history list, deduplicating consecutive identical
/// clipboard texts (updating the top entry in place when the same item is re-solved).
pub fn record_history_entry_v3(
    history: &mut Vec<CraftHistoryEntry>,
    next_id: &mut u64,
    report: &CraftAdvisorReport,
    raw_text: &str,
    auto_triggered: bool,
) {
    let title = report_display_title(report);
    let best_action = if report.verdict.short_name.trim().is_empty() {
        "Sell As-Is".to_string()
    } else {
        report.verdict.short_name.clone()
    };
    let best_ev_d = report.verdict.ev_div;
    let vendor_for_gold = report.pricing.source == V3PriceSource::Vendor
        || report.verdict.badge.eq_ignore_ascii_case("VENDOR");

    if let Some(top) = history.first_mut()
        && top.raw_text == raw_text
    {
        top.at_utc = Utc::now().to_rfc3339();
        top.item_title = title;
        top.slot_key = report.slot_key.clone();
        top.current_value_d = report.pricing.fair_div;
        top.best_action = best_action;
        top.best_ev_d = best_ev_d;
        top.vendor_for_gold = vendor_for_gold;
        return;
    }

    *next_id = next_id.saturating_add(1);
    history.insert(
        0,
        CraftHistoryEntry {
            id: *next_id,
            at_utc: Utc::now().to_rfc3339(),
            item_title: title,
            slot_key: report.slot_key.clone(),
            current_value_d: report.pricing.fair_div,
            best_action,
            best_ev_d,
            vendor_for_gold,
            auto_triggered,
            raw_text: raw_text.to_string(),
        },
    );
    if history.len() > MAX_CRAFT_HISTORY {
        history.truncate(MAX_CRAFT_HISTORY);
    }
}

/// Build a full Schema v2 [`CraftHistoryRecord`] directly from a V3 [`CraftAdvisorReport`].
pub fn build_history_record_v3(
    league: &str,
    report: &CraftAdvisorReport,
    raw_text: &str,
    cpd: f64,
    epd: f64,
) -> CraftHistoryRecord {
    let click_target = if !report.verdict.target_slot.is_empty()
        && !report.verdict.target_mod.is_empty()
    {
        format!("{}: {}", report.verdict.target_slot, report.verdict.target_mod)
    } else if !report.verdict.target_mod.is_empty() {
        report.verdict.target_mod.clone()
    } else {
        report.verdict.target_slot.clone()
    };

    let vendor_for_gold = report.pricing.source == V3PriceSource::Vendor
        || report.verdict.badge.eq_ignore_ascii_case("VENDOR");

    let alternatives: Vec<CraftHistoryAlt> = report
        .alternatives
        .iter()
        .take(6)
        .map(|mv| CraftHistoryAlt {
            action: mv.action_label.clone(),
            short_action: mv.short_name.clone(),
            ev_div: mv.ev_div,
            net_div: mv.net_div,
            cost_div: mv.cost_div,
            p_hit: mv.hit_prob,
            badge: mv.badge.clone(),
        })
        .collect();

    let (live_comps_count, live_comps_median_div) = report
        .pricing
        .live_comps
        .as_ref()
        .map(|lc| (lc.comp_count, lc.median_div))
        .unwrap_or((0, None));

    let (listed_ask_div, listed_ask_label) = match parse_listed_ask_from_raw(raw_text, cpd, epd) {
        Some((d, l)) => (Some(d), Some(l)),
        None => (None, None),
    };

    let has_horror = raw_text
        .to_ascii_lowercase()
        .contains("effect of socketed augment");

    CraftHistoryRecord {
        schema_version: CRAFT_HISTORY_SCHEMA_VERSION,
        timestamp_utc: Utc::now().to_rfc3339(),
        league: league.to_string(),
        hash: hash_item_text(raw_text),
        item_name: report.item_name.clone(),
        base_type: report.base_type.clone(),
        slot_key: report.slot_key.clone(),
        ilvl: report.ilvl,
        rarity: if report.rarity.is_empty() {
            "Rare".to_string()
        } else {
            report.rarity.clone()
        },
        sell_div: report.pricing.fair_div,
        top_action: report.verdict.action_label.clone(),
        top_short_action: report.verdict.short_name.clone(),
        top_badge: report.verdict.badge.clone(),
        top_ev_div: report.verdict.ev_div,
        top_net_div: report.verdict.net_div,
        top_cost_div: report.verdict.cost_div,
        click_target,
        vendor_for_gold,
        source: "desktop_ui".to_string(),
        engine: report.pricing.source.as_str().to_string(),
        depth: 1,
        elapsed_ms: report.elapsed_ms as f64,
        surface_age_secs: None,
        surface_listings: 0,
        observed_es: (report.observed_es > 0).then_some(report.observed_es as f64),
        projected_es: (report.projected_es > 0).then_some(report.projected_es as f64),
        projected_es_with_horror: None,
        sockets: report.sockets,
        n_prefixes: report.prefixes,
        n_suffixes: report.suffixes,
        is_fractured: report.is_fractured,
        is_desecrated: report.is_desecrated,
        has_horror,
        is_corrupted: report.is_corrupted,
        plan_steps: report.verdict.plan_steps.clone(),
        alternatives,
        live_comps_count,
        live_comps_median_div,
        warnings: report.warnings.clone(),
        listed_ask_div,
        listed_ask_label,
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

fn run_craft_lab_worker(
    state_dir: PathBuf,
    data_dir: PathBuf,
    initial_league: String,
    initial_price_book: PriceBook,
    req_rx: mpsc::Receiver<CraftLabReq>,
    evt_tx: mpsc::Sender<CraftLabEvt>,
) {
    let mut league = initial_league;
    let mut prices = solver_prices_from_book(&initial_price_book);
    let mut orb_prices_div = orb_prices_div_from_book(&initial_price_book);
    let mut db_cache = CachedPoe2Db::load(&state_dir, &data_dir, &league);
    let mut next_history_id: u64 = 0;
    let mut min_craft_net_div: f64 = 0.0;
    let mut last_raw_report: Option<CraftAdvisorReport> = None;

    let mut snap = CraftLabSnapshot {
        league: league.clone(),
        ..Default::default()
    };
    let initial_league_dir = league_state_dir(&state_dir, &league);
    snap.history = seed_history_from_disk(&initial_league_dir, &mut next_history_id);
    snap.recipes_sheet = RecipeEvalSheet::load(&recipes_sheet_path(&initial_league_dir)).ok();
    sync_meta(&mut snap, db_cache.loaded, &prices);
    tracing::info!(
        league = %league,
        poe2db_loaded = snap.poe2db_loaded,
        cpd = snap.chaos_per_div,
        live_prices = snap.live_prices_resolved,
        cached_recipes = snap.recipes_sheet.as_ref().map_or(0, |s| s.results.len()),
        "V3 craft advisor worker ready"
    );
    push_snapshot(&mut snap, &evt_tx);

    while let Ok(req) = req_rx.recv() {
        match req {
            CraftLabReq::Shutdown => return,
            CraftLabReq::SetLeague(new_league) => {
                if new_league == league {
                    continue;
                }
                league = new_league;
                db_cache = CachedPoe2Db::load(&state_dir, &data_dir, &league);
                last_raw_report = None;
                snap.league = league.clone();
                snap.advisor_report = None;
                snap.last_raw_text = None;
                snap.last_error = None;
                snap.last_unveil_card = None;
                snap.live_comps = None;
                snap.live_comps_error = None;
                snap.live_comps_loading = false;
                snap.recipes_loading = false;
                snap.recipes_error = None;
                let new_league_dir = league_state_dir(&state_dir, &league);
                snap.history = seed_history_from_disk(&new_league_dir, &mut next_history_id);
                snap.recipes_sheet =
                    RecipeEvalSheet::load(&recipes_sheet_path(&new_league_dir)).ok();
                sync_meta(&mut snap, db_cache.loaded, &prices);
                tracing::info!(
                    league = %league,
                    poe2db_loaded = snap.poe2db_loaded,
                    "V3 craft advisor worker switched league"
                );
                push_snapshot(&mut snap, &evt_tx);
            }
            CraftLabReq::SetUnveilCard(card) => {
                snap.last_unveil_card = card;
                push_snapshot(&mut snap, &evt_tx);
            }
            CraftLabReq::RefreshRecipes { no_cache } => {
                let catalog_path =
                    resolve_artifact_path(&state_dir, &data_dir, &league, "craft_recipes.json");
                let catalog = match load_recipe_catalog(&catalog_path) {
                    Ok(c) => c,
                    Err(err) => {
                        snap.recipes_loading = false;
                        snap.recipes_error = Some(format!(
                            "Could not load craft_recipes.json ({}): {err}",
                            catalog_path.display()
                        ));
                        push_snapshot(&mut snap, &evt_tx);
                        continue;
                    }
                };
                snap.recipes_loading = true;
                snap.recipes_error = None;
                push_snapshot(&mut snap, &evt_tx);

                let league_dir = league_state_dir(&state_dir, &league);
                let poesessid = read_poe_session_cookie();
                let cpd = prices.effective_cpd();
                let epd = prices.effective_epd();

                let mut results = Vec::with_capacity(catalog.recipes.len());
                let mut errors: Vec<String> = Vec::new();
                for spec in &catalog.recipes {
                    match evaluate_recipe_live(
                        spec,
                        &league,
                        &league_dir,
                        &orb_prices_div,
                        cpd,
                        epd,
                        poesessid.as_deref(),
                        no_cache,
                    ) {
                        Ok(ev) => results.push(ev),
                        Err(err) => {
                            let msg = format!("{}: {err}", spec.id);
                            tracing::warn!(recipe = %spec.id, error = %err, "recipe evaluation failed");
                            errors.push(msg);
                        }
                    }
                }

                let mut sheet = RecipeEvalSheet {
                    schema_version: RECIPES_SCHEMA_VERSION,
                    league: league.clone(),
                    updated_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                    results,
                };
                sheet.sort_by_profit_desc();
                if !sheet.results.is_empty() {
                    if let Err(err) = sheet.save_atomic(&recipes_sheet_path(&league_dir)) {
                        tracing::warn!(error = %err, "failed to save recipes_eval_sheet.json");
                    }
                    snap.recipes_sheet = Some(sheet);
                }
                snap.recipes_error = if errors.is_empty() {
                    None
                } else {
                    Some(format!(
                        "{} recipe(s) skipped/rate-limited ({})",
                        errors.len(),
                        errors[0]
                    ))
                };
                snap.recipes_loading = false;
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
                    apply_min_craft_net_to_advisor_report(&mut filtered, min_craft_net_div);
                    if let Some(raw_txt) = snap.last_raw_text.as_deref()
                        && let Some(top_h) = snap.history.first_mut()
                        && top_h.raw_text == raw_txt
                    {
                        top_h.best_action = filtered.verdict.short_name.clone();
                        top_h.best_ev_d = filtered.verdict.ev_div;
                    }
                    snap.advisor_report = Some(filtered);
                }
                tracing::info!(
                    min_craft_net_div,
                    re_evaluated = snap.advisor_report.is_some(),
                    "craft lab worker updated min craft net profit threshold"
                );
                push_snapshot(&mut snap, &evt_tx);
            }
            CraftLabReq::SetPriceBook(book) => {
                let next = solver_prices_from_book_with_fallback(
                    &book,
                    prices.cpd,
                    prices.ex_per_div,
                );
                orb_prices_div = orb_prices_div_from_book(&book);
                let live_cnt = next.live_count();
                let next_cpd = next.cpd;
                let next_epd = next.ex_per_div;
                prices = next;
                sync_meta(&mut snap, db_cache.loaded, &prices);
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

                if db_cache.reload_if_changed(&state_dir, &data_dir, &league) {
                    tracing::info!(league = %league, "hot-reloaded poe2db_1_0.json");
                }
                sync_meta(&mut snap, db_cache.loaded, &prices);

                if snap.last_raw_text.as_deref() != Some(trimmed) {
                    snap.last_unveil_card = None;
                }
                if !auto_triggered {
                    snap.solving = true;
                    snap.last_error = None;
                    push_snapshot(&mut snap, &evt_tx);
                }

                let league_dir = league_state_dir(&state_dir, &league);
                let poesessid = read_poe_session_cookie();
                // Instant Ctrl+C mode (`auto_triggered: true`): ML Estimate + Craft EV ONLY
                // (0ms cached live comps if already on disk, ZERO Trade2 network wait; user presses
                // F9 on the overlay for on-demand Live Trade2 Comps!). Manual desktop solves still
                // run Stage B + Stage C in parallel.
                let adv_req = CraftAdvisorRequest {
                    item_text: trimmed,
                    league: &league,
                    league_dir: &league_dir,
                    pdb: &db_cache.db,
                    prices: &prices,
                    allow_live_comps: !auto_triggered,
                    no_cache: false,
                    min_craft_net_div,
                    poesessid: poesessid.as_deref(),
                    bin_override: None,
                };

                let mut pending_hist_rec = None;
                let mut skipped_auto_err = false;
                let preview_cpd = prices.effective_cpd();
                let preview_raw = trimmed.to_string();
                let preview_tx = evt_tx.clone();
                match advise_item_v3_with_preview(&adv_req, |preview_report| {
                    let _ = preview_tx.send(CraftLabEvt::QuickPreview {
                        req_id,
                        report: Box::new(preview_report),
                        raw_text: preview_raw.clone(),
                        cpd: preview_cpd,
                    });
                }) {
                    Ok(report) => {
                        last_raw_report = Some(report.clone());
                        record_history_entry_v3(
                            &mut snap.history,
                            &mut next_history_id,
                            &report,
                            trimmed,
                            auto_triggered,
                        );
                        pending_hist_rec = Some(build_history_record_v3(
                            &league,
                            &report,
                            trimmed,
                            prices.effective_cpd(),
                            prices.effective_epd(),
                        ));
                        snap.last_req_id = req_id;
                        if snap.last_raw_text.as_deref() != Some(trimmed) {
                            snap.last_unveil_card = None;
                        }
                        snap.last_raw_text = Some(trimmed.to_string());
                        snap.last_error = None;
                        snap.live_comps = report.pricing.live_comps.clone();
                        snap.live_comps_error = None;
                        snap.live_comps_loading = false;
                        snap.advisor_report = Some(report);
                    }
                    Err(err) => {
                        if !auto_triggered {
                            snap.last_req_id = req_id;
                            snap.last_error = Some(format!("Could not evaluate PoE2 item: {err}"));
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
                    let needs_auto_live_comps = snap.advisor_report.as_ref().is_some_and(|rep| {
                        rep.pricing.live_comps.is_none()
                            && !rep.rarity.eq_ignore_ascii_case("Normal")
                            && (rep.pricing.source == poe2_merchant::V3PriceSource::Unavailable
                                || (rep.pricing.source == poe2_merchant::V3PriceSource::LocalModel
                                    && (rep.pricing.reliability
                                        == poe2_merchant::PriceReliability::Low
                                        || rep.pricing.fair_div >= 8.0)))
                    });
                    if needs_auto_live_comps {
                        snap.live_comps_loading = true;
                    }
                    push_snapshot(&mut snap, &evt_tx);
                    // Auto-escalate to Stage B Live Trade2 Comps when our native local model
                    // has low confidence, high-value stakes (>=8d), or no slot coverage yet —
                    // updating the HUD in place and teaching `local_factor_model.json` automatically!
                    if needs_auto_live_comps {
                        let live_req = CraftAdvisorRequest {
                            item_text: trimmed,
                            league: &league,
                            league_dir: &league_dir,
                            pdb: &db_cache.db,
                            prices: &prices,
                            allow_live_comps: true,
                            no_cache: false,
                            min_craft_net_div,
                            poesessid: poesessid.as_deref(),
                            bin_override: None,
                        };
                        match advise_item_v3(&live_req) {
                            Ok(live_report) => {
                                last_raw_report = Some(live_report.clone());
                                record_history_entry_v3(
                                    &mut snap.history,
                                    &mut next_history_id,
                                    &live_report,
                                    trimmed,
                                    true,
                                );
                                let final_hist_rec = build_history_record_v3(
                                    &league,
                                    &live_report,
                                    trimmed,
                                    prices.effective_cpd(),
                                    prices.effective_epd(),
                                );
                                snap.last_req_id = req_id;
                                snap.last_raw_text = Some(trimmed.to_string());
                                snap.last_error = None;
                                snap.live_comps = live_report.pricing.live_comps.clone();
                                snap.live_comps_error = None;
                                snap.live_comps_loading = false;
                                snap.advisor_report = Some(live_report);
                                push_snapshot(&mut snap, &evt_tx);
                                write_history(final_hist_rec);
                            }
                            Err(err) => {
                                tracing::debug!(
                                    req_id,
                                    error = %err,
                                    "auto Stage B live-comp escalation failed"
                                );
                                snap.live_comps_loading = false;
                                push_snapshot(&mut snap, &evt_tx);
                                if let Some(rec) = pending_hist_rec {
                                    write_history(rec);
                                }
                            }
                        }
                    } else if let Some(rec) = pending_hist_rec {
                        write_history(rec);
                    }
                } else {
                    if let Some(rec) = pending_hist_rec {
                        write_history(rec);
                    }
                    push_snapshot(&mut snap, &evt_tx);
                }
            }
            CraftLabReq::FetchLiveCompsForHud {
                req_id,
                item_text,
                no_cache,
            } => {
                let trimmed = item_text.trim();
                if trimmed.is_empty() {
                    let _ = evt_tx.send(CraftLabEvt::SolveSkipped { req_id });
                    continue;
                }
                if db_cache.reload_if_changed(&state_dir, &data_dir, &league) {
                    tracing::info!(league = %league, "hot-reloaded poe2db_1_0.json");
                }
                sync_meta(&mut snap, db_cache.loaded, &prices);

                let league_dir = league_state_dir(&state_dir, &league);
                let poesessid = read_poe_session_cookie();
                let adv_req = CraftAdvisorRequest {
                    item_text: trimmed,
                    league: &league,
                    league_dir: &league_dir,
                    pdb: &db_cache.db,
                    prices: &prices,
                    allow_live_comps: true,
                    no_cache,
                    min_craft_net_div,
                    poesessid: poesessid.as_deref(),
                    bin_override: None,
                };
                match advise_item_v3(&adv_req) {
                    Ok(report) => {
                        last_raw_report = Some(report.clone());
                        record_history_entry_v3(
                            &mut snap.history,
                            &mut next_history_id,
                            &report,
                            trimmed,
                            true,
                        );
                        snap.last_req_id = req_id;
                        snap.last_raw_text = Some(trimmed.to_string());
                        snap.last_error = None;
                        snap.live_comps = report.pricing.live_comps.clone();
                        snap.live_comps_error = None;
                        snap.live_comps_loading = false;
                        snap.advisor_report = Some(report);
                        snap.solving = false;
                        push_snapshot(&mut snap, &evt_tx);
                    }
                    Err(err) => {
                        tracing::warn!(req_id, error = %err, "F9 live comps HUD fetch failed");
                        let reason = format!("Live Trade2 Comps refresh failed: {err}");
                        snap.live_comps_error = Some(reason.clone());
                        snap.live_comps_loading = false;
                        snap.solving = false;
                        let _ = evt_tx.send(CraftLabEvt::LiveCompsFailed { req_id, reason });
                    }
                }
            }
            CraftLabReq::FetchLiveComps { no_cache } => {
                let Some(raw) = snap.last_raw_text.clone() else {
                    snap.live_comps_error = Some(
                        "Solve an item first before checking live Trade2 comps.".into(),
                    );
                    push_snapshot(&mut snap, &evt_tx);
                    continue;
                };
                snap.live_comps_loading = true;
                snap.live_comps_error = None;
                push_snapshot(&mut snap, &evt_tx);

                let league_dir = league_state_dir(&state_dir, &league);
                let poesessid = read_poe_session_cookie();
                let adv_req = CraftAdvisorRequest {
                    item_text: &raw,
                    league: &league,
                    league_dir: &league_dir,
                    pdb: &db_cache.db,
                    prices: &prices,
                    allow_live_comps: true,
                    no_cache,
                    min_craft_net_div,
                    poesessid: poesessid.as_deref(),
                    bin_override: None,
                };
                match advise_item_v3(&adv_req) {
                    Ok(report) => {
                        last_raw_report = Some(report.clone());
                        snap.live_comps = report.pricing.live_comps.clone();
                        snap.live_comps_error = None;
                        snap.advisor_report = Some(report);
                    }
                    Err(err) => {
                        snap.live_comps_error =
                            Some(format!("Live Trade2 Comps refresh failed: {err}"));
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
    use poe2_merchant::craft_advisor::AdvisorMove;
    use poe2_merchant::live_comps::PriceReliability;
    use poe2_merchant::v3_pricer::V3PriceVerdict;

    fn sample_advisor_report() -> CraftAdvisorReport {
        let craft_mv = AdvisorMove {
            move_id: "horror".into(),
            short_name: "Essence of Horror".into(),
            action_label: "Essence of Horror (3/3 Suffixes full)".into(),
            badge: "CRAFT".into(),
            target_slot: "S3".into(),
            target_mod: "+14 to Stun Threshold".into(),
            cost_div: 0.4,
            ev_div: 18.0,
            net_div: 6.0,
            hit_prob: 0.67,
            expected_downside_div: 2.0,
            transparent_summary: "67% hit (22.0d) / 33% miss (10.0d) -> Net +6.0d".into(),
            outcomes: Vec::new(),
            plan_steps: vec!["Apply Essence of Horror".into()],
            top_mod_odds: Vec::new(),
        };
        let stop_mv = AdvisorMove {
            move_id: "stop".into(),
            short_name: "Sell As-Is".into(),
            action_label: "STOP & Sell As-Is".into(),
            badge: "STOP".into(),
            ev_div: 12.0,
            net_div: 0.0,
            hit_prob: 1.0,
            transparent_summary: "Sell As-Is (12.00d)".into(),
            ..Default::default()
        };
        CraftAdvisorReport {
            item_name: "Grim Tread".into(),
            base_type: "Sekhema Sandals".into(),
            slot_key: "Boots (INT)".into(),
            rarity: "Rare".into(),
            ilvl: 82,
            quality: 20,
            sockets: 2,
            prefixes: 3,
            suffixes: 3,
            max_prefixes: 3,
            max_suffixes: 3,
            observed_es: 242,
            projected_es: 242,
            pricing: V3PriceVerdict {
                fair_div: 12.0,
                fast_div: 10.5,
                as_is_ml_div: 11.5,
                source: V3PriceSource::LiveCompsAndMl,
                reliability: PriceReliability::High,
                ..Default::default()
            },
            verdict: craft_mv.clone(),
            alternatives: vec![craft_mv, stop_mv],
            warnings: Vec::new(),
            elapsed_ms: 95,
            ..Default::default()
        }
    }

    #[test]
    fn history_v3_dedupes_consecutive_identical_items_and_caps_at_25() {
        let rep = sample_advisor_report();
        let raw = "Item Class: Boots\nRarity: Rare\nGrim Tread\nSekhema Sandals\n--------\nItem Level: 82";
        let mut hist = Vec::new();
        let mut next_id = 0u64;

        record_history_entry_v3(&mut hist, &mut next_id, &rep, raw, true);
        record_history_entry_v3(&mut hist, &mut next_id, &rep, raw, false);
        assert_eq!(hist.len(), 1, "consecutive identical text should dedupe");
        assert_eq!(next_id, 1);

        for i in 0..30 {
            let unique_txt = format!("{raw}\n# item {i}");
            record_history_entry_v3(&mut hist, &mut next_id, &rep, &unique_txt, false);
        }
        assert_eq!(hist.len(), MAX_CRAFT_HISTORY);
        assert!(hist[0].raw_text.ends_with("# item 29"));
    }

    #[test]
    fn min_craft_net_hurdle_promotes_stop_and_restores_craft() {
        let mut rep = sample_advisor_report();
        assert_eq!(rep.verdict.move_id, "horror");

        // Raise threshold above +6.0d -> Sell As-Is becomes verdict
        apply_min_craft_net_to_advisor_report(&mut rep, 10.0);
        assert_eq!(rep.verdict.move_id, "stop");
        assert_eq!(rep.alternatives[0].move_id, "stop");

        // Lower back to 2.0d -> Horror returns as verdict
        apply_min_craft_net_to_advisor_report(&mut rep, 2.0);
        assert_eq!(rep.verdict.move_id, "horror");
    }

    #[test]
    fn build_history_record_v3_captures_ask_and_v3_fields() {
        let rep = sample_advisor_report();
        let raw = "Item Class: Boots\nRarity: Rare\nGrim Tread\nSekhema Sandals\n--------\nItem Level: 82\n--------\nNote: ~b/o 5 divine";
        let rec = build_history_record_v3("Conquerors of Wraeclast", &rep, raw, 25.0, 250.0);
        assert_eq!(rec.schema_version, CRAFT_HISTORY_SCHEMA_VERSION);
        assert_eq!(rec.engine, "LiveCompsAndMl");
        assert_eq!(rec.sell_div, 12.0);
        assert_eq!(rec.top_short_action, "Essence of Horror");
        assert_eq!(rec.top_net_div, 6.0);
        assert_eq!(rec.listed_ask_div, Some(5.0));
        assert_eq!(rec.listed_ask_label.as_deref(), Some("5d"));
        assert_eq!(rec.alternatives.len(), 2);
    }

    #[test]
    fn worker_skips_non_craftable_updates_prices_and_resets_on_league_switch() {
        let tmp = std::env::temp_dir().join(format!(
            "poe2-v3-craft-lab-worker-test-{}",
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

        let CraftLabEvt::Snapshot(init) = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("initial snapshot")
        else {
            panic!("expected initial snapshot");
        };
        assert_eq!(init.league, "Standard");
        assert!((init.chaos_per_div - 22.0).abs() < 0.01);

        // Push live PriceBook update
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
        req_tx
            .send(CraftLabReq::SetPriceBook(Box::new(live_book)))
            .unwrap();
        let CraftLabEvt::Snapshot(updated) = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("price book snapshot")
        else {
            panic!("expected snapshot");
        };
        assert!((updated.chaos_per_div - 30.0).abs() < 0.01);
        assert_eq!(updated.live_prices_resolved, 1);

        // Non-craftable clipboard item skipped cleanly
        let exalted = "Item Class: Stackable Currency\nRarity: Currency\nExalted Orb\n--------\nStack Size: 10/20";
        req_tx
            .send(CraftLabReq::SolveText {
                req_id: 2,
                item_text: exalted.into(),
                auto_triggered: true,
            })
            .unwrap();
        let skipped = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("auto non-craftable must emit SolveSkipped");
        assert!(matches!(skipped, CraftLabEvt::SolveSkipped { req_id: 2 }));

        // SetLeague clears state cleanly
        req_tx
            .send(CraftLabReq::SetLeague("Conquerors of Wraeclast".into()))
            .unwrap();
        let CraftLabEvt::Snapshot(switched) = evt_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("switched snapshot")
        else {
            panic!("expected snapshot");
        };
        assert_eq!(switched.league, "Conquerors of Wraeclast");
        assert!(switched.advisor_report.is_none());
        assert!(switched.last_raw_text.is_none());
        assert!(switched.live_comps.is_none());

        let _ = req_tx.send(CraftLabReq::Shutdown);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn solver_prices_from_book_and_orb_prices_div_resolve_cleanly() {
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
            .insert("Omen of Whittling".into(), mk(120.0, 3.0));
        book.by_name
            .insert("Essence of Horror".into(), mk(16.0, 0.0));

        let pr = solver_prices_from_book(&book);
        assert!((pr.cpd - 40.0).abs() < 1e-9);
        assert!((pr.price_chaos("Omen of Whittling").unwrap() - 120.0).abs() < 1e-9);

        let orbs = orb_prices_div_from_book(&book);
        assert!((orbs["Omen of Whittling"] - 3.0).abs() < 1e-9);
        assert!((orbs["Essence of Horror"] - 0.4).abs() < 1e-9);
    }
}
