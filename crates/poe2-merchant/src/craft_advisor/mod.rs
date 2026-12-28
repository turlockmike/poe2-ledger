//! Concrete-Outcome V3 Craft Advisor (`poe2-merchant::craft_advisor`).
//!
//! Evaluates a curated set of legal, trap-guarded PoE2 1.0 crafting moves by synthesizing
//! concrete resulting item texts (`synth.rs`), pricing all unique outcomes in ONE parallel
//! `poe2price -m` batch call (`eval.rs`), and ratio-anchoring them to the V3 Unified Live
//! Pricer (`v3_pricer.rs`) so there are zero cross-model cliffs.
//!
//! Headless, zero UI/OS coupling, `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

pub mod eval;
pub mod moves;
pub mod policy_iter;
pub mod pool_eval;
pub mod synth;
pub mod unveil;

#[cfg(test)]
#[path = "../../../poe2-craft-solver/tests/golden/mod.rs"]
mod golden;
#[cfg(test)]
mod golden_tests;

#[cfg(test)]
mod tests;

use crate::local_model::{load_local_factor_model_cached, load_model_overrides_cached};
use crate::v3_pricer::{
    V3PriceRequest, V3PriceSource, V3PriceVerdict, finish_stage_b_live_comps, stage_a_price_item_v3,
};
use anyhow::{Result, anyhow};
use poe2_craft_solver::{
    ParsedItem, Poe2Db, SolverPrices, compute_finishing_cost, parse_poe2_item, state_from_parsed,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Instant;

pub use eval::{
    BellmanContext, BranchContinuation, CollectedOutcomes, DEFAULT_BELLMAN_DEPTH,
    MAX_ADVISOR_UNIQUE_OUTCOMES, MAX_CONTINUATION_OUTCOMES, MAX_CONTINUATION_STATES,
    PolicyContinuations, RootMovePolicyEval, canonical_state_hash, collect_unique_outcome_texts,
    compute_branch_continuations, compute_policy_continuations, evaluate_candidates,
    evaluate_candidates_with_evaluator, evaluate_candidates_with_evaluator_and_policy,
    price_outcome_texts_with_local_model, prune_dominated_candidates, rerank_advisor_moves,
    rerank_advisor_moves_with_policy, score_candidates_with_batch_prices,
    score_candidates_with_batch_prices_checked_with_policy,
    score_candidates_with_continuation_and_policy, score_candidates_with_policy_and_cycles,
};
pub use policy_iter::{
    CycleSummary, MAX_PI_ITERS, MAX_POLICY_STATES, PolicyAction, PolicyChoice, PolicyEvalResult,
    PolicyIterationResult, PolicyNode, PolicyTarget, PolicyTransition, evaluate_policy,
    evaluate_root_action_with_cycle, run_policy_iteration, solve_linear_system, tarjan_scc,
};
pub use moves::{
    CandidateMove, CandidateOutcome, MoveGenMode, OutcomeAlgebra, generate_candidate_moves,
    generate_candidate_moves_with_mode, generate_candidate_moves_with_model, lookup_mod_factor,
};
pub use pool_eval::{
    ExactPoolEval, ModOddsEntry, ScoredPoolMod, evaluate_lord_pool_move, evaluate_normal_pool_move,
    evaluate_replacement_move, render_poe2db_midroll_text,
};
pub use synth::{
    BREACH_MAX_QUALITY_MOD_TEXT, HORROR_MOD_TEXT, add_horror_and_project_runes,
    catalyst_name_for_quality_kind, clear_catalyst_quality, detect_existing_catalyst_kind,
    remove_mod_and_add, replace_ele_res_with_chaos_res, set_catalyst_quality,
};
pub use unveil::{
    V3UnveilContext, V3UnveilOption, V3UnveilReport, evaluate_well_unveil_options_v3,
    evaluate_well_unveil_options_v3_with_evaluator, evaluate_well_unveil_v3,
    evaluate_well_unveil_v3_with_evaluator,
};

/// Input parameters for [`advise_item_v3`].
#[derive(Clone, Debug)]
pub struct CraftAdvisorRequest<'a> {
    pub item_text: &'a str,
    pub league: &'a str,
    pub league_dir: &'a Path,
    pub pdb: &'a Poe2Db,
    pub prices: &'a SolverPrices,
    pub allow_live_comps: bool,
    pub no_cache: bool,
    pub min_craft_net_div: f64,
    pub poesessid: Option<&'a str>,
    pub bin_override: Option<&'a Path>,
}

/// One concrete branch outcome for a candidate crafting move.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OutcomeDetail {
    pub label: String,
    pub prob: f64,
    pub value_div: f64,
    pub is_hit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synthesized_text: Option<String>,
}

/// One evaluated crafting move (or `Sell As-Is` / `Vendor for Gold`) ranked by risk-adjusted EV.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AdvisorMove {
    pub move_id: String,
    pub short_name: String,
    pub action_label: String,
    pub badge: String,
    pub target_slot: String,
    pub target_mod: String,
    pub cost_div: f64,
    pub ev_div: f64,
    pub net_div: f64,
    pub hit_prob: f64,
    pub expected_downside_div: f64,
    pub transparent_summary: String,
    pub outcomes: Vec<OutcomeDetail>,
    pub plan_steps: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub top_mod_odds: Vec<ModOddsEntry>,
}

/// Complete Concrete-Outcome Craft Advisor report returned by [`advise_item_v3`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CraftAdvisorReport {
    pub item_name: String,
    pub base_type: String,
    pub slot_key: String,
    pub rarity: String,
    pub ilvl: u8,
    pub quality: u8,
    pub sockets: u8,
    pub prefixes: u8,
    pub suffixes: u8,
    pub max_prefixes: u8,
    pub max_suffixes: u8,
    pub is_crafted: bool,
    pub is_fractured: bool,
    pub is_desecrated: bool,
    pub is_corrupted: bool,
    pub observed_es: i32,
    pub projected_es: i32,
    pub pricing: V3PriceVerdict,
    pub verdict: AdvisorMove,
    pub alternatives: Vec<AdvisorMove>,
    pub warnings: Vec<String>,
    pub elapsed_ms: u64,
    /// Bellman lookahead depth actually executed (`2` for Depth-2 continuation, `1` for Depth-1).
    #[serde(default)]
    pub depth: u8,
}

impl CraftAdvisorReport {
    /// True when the item was classified as `Vendor for Gold` by pricing or move ranking.
    pub fn is_vendor_for_gold(&self) -> bool {
        self.pricing.source == V3PriceSource::Vendor
            || self.verdict.badge.eq_ignore_ascii_case("VENDOR")
    }
}

/// Run the Concrete-Outcome Craft Advisor end-to-end on a pasted PoE2 item with progressive
/// Stage A preview and parallel Stage B (live Trade2 comps) + Stage C (candidate outcome
/// `poe2price -m` batch) execution.
///
/// 1. Parses the item (`<1ms`) and runs [`stage_a_price_item_v3`] (`~150ms` uncached / `0ms`
///    cached, `0` Trade2 calls).
/// 2. Immediately assembles a fast Stage A preview [`CraftAdvisorReport`] (parsed mods, `P/S`,
///    observed/projected ES, Stage A `fair_div`/`fast_div` ML price, and `"Fetching live Trade2
///    comps + craft EV…"` status) and invokes `on_preview(preview_report)`.
/// 3. Generates candidate moves (`<1ms`) and caps unique synthesized outcomes to
///    [`MAX_ADVISOR_UNIQUE_OUTCOMES`] (`8`).
/// 4. Runs Stage B ([`finish_stage_b_live_comps`]) and Stage C (`fetch_poe2price_batch`) in
///    parallel via `std::thread::scope`.
/// 5. Joins both threads and runs pure ratio-anchoring + ranking (`<1ms`) against the final
///    reconciled [`V3PriceVerdict`].
pub fn advise_item_v3_with_preview<F>(
    req: &CraftAdvisorRequest<'_>,
    mut on_preview: F,
) -> Result<CraftAdvisorReport>
where
    F: FnMut(CraftAdvisorReport),
{
    let t0 = Instant::now();
    let parsed = parse_poe2_item(req.item_text, req.pdb)
        .map_err(|e| anyhow!("Failed to parse PoE2 item: {e}"))?;
    let (_, meta) = state_from_parsed(&parsed);
    let fin = compute_finishing_cost(&meta, req.prices);

    let mut price_req = V3PriceRequest::new(
        req.item_text,
        req.league,
        req.league_dir.to_path_buf(),
        req.prices.effective_cpd(),
        req.prices.effective_epd(),
    );
    price_req.allow_live_comps = req.allow_live_comps;
    price_req.no_cache = req.no_cache;
    price_req.poesessid = req.poesessid.map(str::to_string);
    price_req.poe2price_bin = req.bin_override.map(Path::to_path_buf);
    price_req.parsed = Some(parsed.clone());
    price_req.finishing_cost_div = Some(fin.total_div);

    // 1. Stage A: fast normalized (+ projected) ML estimate, zero Trade2 calls
    let stage_a = stage_a_price_item_v3(&price_req)?;

    // 2. Immediately emit Stage A preview report for progressive HUD rendering
    let preview_status = if req.allow_live_comps {
        "Fetching live Trade2 comps + craft EV…"
    } else {
        "Computing craft EV… · [F9] Live Comps"
    };
    let preview_move = AdvisorMove {
        move_id: "preview".to_string(),
        short_name: if stage_a.preliminary_verdict.fair_div > 0.0 {
            "ML Estimate".to_string()
        } else {
            "Checking…".to_string()
        },
        action_label: preview_status.to_string(),
        badge: "PREVIEW".to_string(),
        ev_div: stage_a.preliminary_verdict.fair_div,
        net_div: 0.0,
        hit_prob: 1.0,
        transparent_summary: preview_status.to_string(),
        ..Default::default()
    };
    let preview_report = assemble_report(
        req.item_text,
        &parsed,
        stage_a.preliminary_verdict.clone(),
        vec![preview_move],
        Vec::new(),
        t0.elapsed().as_millis() as u64,
        1,
    );
    on_preview(preview_report);

    // 3. Generate candidate moves (<1ms) using Stage A pricing + live learned local model & poe2db
    let local_model = load_local_factor_model_cached(req.league_dir, req.league);
    let model_overrides = load_model_overrides_cached(req.league_dir);
    let (raw_candidates, mut warnings) = moves::generate_candidate_moves_with_model(
        &parsed,
        req.item_text,
        req.pdb,
        req.prices,
        &stage_a.preliminary_verdict,
        &local_model,
        &model_overrides,
    );
    let candidates = eval::prune_dominated_candidates(raw_candidates);
    let collected = eval::collect_unique_outcome_texts(
        &candidates,
        eval::MAX_ADVISOR_UNIQUE_OUTCOMES,
    );

    // 4. Run Stage B (live Trade2 comps) AND Stage C (candidate outcome poe2price batch) IN PARALLEL
    let run_stage_c =
        stage_a.preliminary_verdict.ml_estimate.is_some() && !collected.unique_texts.is_empty();
    let (pricing_res, batch_prices): (Result<V3PriceVerdict>, Vec<Option<f64>>) =
        std::thread::scope(|scope| {
            let stage_b_handle = scope.spawn(|| finish_stage_b_live_comps(&price_req, stage_a));
            let batch_prices = if run_stage_c {
                let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
                eval::price_outcome_texts_with_local_model(
                    &refs,
                    req.league,
                    req.league_dir,
                    req.prices.effective_epd(),
                    false,
                    req.no_cache,
                    req.bin_override,
                    req.pdb,
                )
            } else {
                vec![None; collected.unique_texts.len()]
            };
            let pricing_res = stage_b_handle
                .join()
                .unwrap_or_else(|_| Err(anyhow!("Stage B live comps thread panicked")));
            (pricing_res, batch_prices)
        });
    let pricing = pricing_res?;

    // 5. Induced-graph Howard Policy Iteration + Tarjan SCC cycle solver + ratio-anchoring + move
    //    ranking against final reconciled V3PriceVerdict.
    let allow_vendor = !crate::v3_pricer::is_exceptional_uncorrupted(&parsed);
    let bellman = eval::BellmanContext {
        root_item_text: req.item_text,
        pdb: req.pdb,
        prices: req.prices,
        local_model: &local_model,
        overrides: &model_overrides,
        depth: eval::DEFAULT_BELLMAN_DEPTH,
    };
    let policy_cont = eval::compute_policy_continuations(
        &candidates,
        &pricing,
        req.min_craft_net_div,
        &collected,
        &batch_prices,
        &bellman,
        |texts| {
            eval::price_outcome_texts_with_local_model(
                texts,
                req.league,
                req.league_dir,
                req.prices.effective_epd(),
                false,
                req.no_cache,
                req.bin_override,
                req.pdb,
            )
        },
    );
    let actual_depth = if pricing.source == V3PriceSource::Unavailable {
        1
    } else {
        bellman.depth.max(1)
    };
    let (mut alternatives, dropped_unpriced) = eval::score_candidates_with_policy_and_cycles(
        &candidates,
        &pricing,
        req.min_craft_net_div,
        &collected,
        &batch_prices,
        &policy_cont,
        allow_vendor,
    );
    if dropped_unpriced > 0 {
        warnings.push(format!(
            "Skipped {dropped_unpriced} craft move(s): ML pricer rate-limited or unavailable — retry shortly"
        ));
    }
    if pricing.source == V3PriceSource::Unavailable && parsed.rarity.eq_ignore_ascii_case("Normal")
    {
        for mv in &mut alternatives {
            if mv.badge.eq_ignore_ascii_case("CHECK") {
                mv.action_label = "CHECK — ML pricer does not price Normal bases".to_string();
                mv.transparent_summary =
                    "ML pricer does not support Normal bases — check base Trade2 comps manually"
                        .to_string();
            }
        }
    }

    Ok(assemble_report(
        req.item_text,
        &parsed,
        pricing,
        alternatives,
        warnings,
        t0.elapsed().as_millis() as u64,
        actual_depth,
    ))
}

/// Run the Concrete-Outcome Craft Advisor end-to-end on a pasted PoE2 item.
pub fn advise_item_v3(req: &CraftAdvisorRequest<'_>) -> Result<CraftAdvisorReport> {
    advise_item_v3_with_preview(req, |_| {})
}

/// Deterministic testable entrypoint allowing unit tests to inject a precomputed [`V3PriceVerdict`]
/// and an offline batch price evaluator closure without spawning `poe2price.exe` (runs at
/// [`DEFAULT_BELLMAN_DEPTH`]).
pub fn advise_item_v3_with_evaluator<F>(
    req: &CraftAdvisorRequest<'_>,
    pricing: V3PriceVerdict,
    batch_eval: F,
) -> Result<CraftAdvisorReport>
where
    F: FnMut(&[&str]) -> Vec<Option<f64>>,
{
    advise_item_v3_with_evaluator_depth(req, pricing, eval::DEFAULT_BELLMAN_DEPTH, batch_eval)
}

/// Deterministic testable entrypoint with explicit Bellman `depth` (`1` for pure Depth-1 vs `2`
/// for Depth-2 Bellman continuation lookahead).
pub fn advise_item_v3_with_evaluator_depth<F>(
    req: &CraftAdvisorRequest<'_>,
    mut pricing: V3PriceVerdict,
    depth: u8,
    mut batch_eval: F,
) -> Result<CraftAdvisorReport>
where
    F: FnMut(&[&str]) -> Vec<Option<f64>>,
{
    let t0 = Instant::now();
    let parsed = parse_poe2_item(req.item_text, req.pdb)
        .map_err(|e| anyhow!("Failed to parse PoE2 item: {e}"))?;
    let is_exceptional = crate::v3_pricer::is_exceptional_uncorrupted(&parsed);
    if is_exceptional {
        if pricing.source == V3PriceSource::Vendor {
            pricing.source = V3PriceSource::LocalModel;
        }
        if !parsed.rarity.eq_ignore_ascii_case("Rare")
            && pricing
                .live_comps
                .as_ref()
                .is_none_or(|lc| lc.comp_count == 0)
        {
            pricing.reliability = crate::live_comps::PriceReliability::Low;
        }
    }
    let local_model = load_local_factor_model_cached(req.league_dir, req.league);
    let model_overrides = load_model_overrides_cached(req.league_dir);
    let (raw_candidates, warnings) = moves::generate_candidate_moves_with_model(
        &parsed,
        req.item_text,
        req.pdb,
        req.prices,
        &pricing,
        &local_model,
        &model_overrides,
    );
    let candidates = eval::prune_dominated_candidates(raw_candidates);
    let effective_depth = if pricing.source == V3PriceSource::Unavailable {
        1
    } else {
        depth.max(1)
    };
    let alternatives = if pricing.source == V3PriceSource::Unavailable {
        eval::score_candidates_with_batch_prices_checked_with_policy(
            &candidates,
            &pricing,
            req.min_craft_net_div,
            &eval::CollectedOutcomes::default(),
            &[],
            !is_exceptional,
        )
        .0
    } else {
        let collected =
            eval::collect_unique_outcome_texts(&candidates, eval::MAX_ADVISOR_UNIQUE_OUTCOMES);
        let batch_prices: Vec<Option<f64>> = if collected.unique_texts.is_empty() {
            Vec::new()
        } else {
            let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
            batch_eval(&refs)
        };
        let bellman = eval::BellmanContext {
            root_item_text: req.item_text,
            pdb: req.pdb,
            prices: req.prices,
            local_model: &local_model,
            overrides: &model_overrides,
            depth: effective_depth,
        };
        let policy_cont = eval::compute_policy_continuations(
            &candidates,
            &pricing,
            req.min_craft_net_div,
            &collected,
            &batch_prices,
            &bellman,
            batch_eval,
        );
        eval::score_candidates_with_policy_and_cycles(
            &candidates,
            &pricing,
            req.min_craft_net_div,
            &collected,
            &batch_prices,
            &policy_cont,
            !is_exceptional,
        )
        .0
    };

    Ok(assemble_report(
        req.item_text,
        &parsed,
        pricing,
        alternatives,
        warnings,
        t0.elapsed().as_millis() as u64,
        effective_depth,
    ))
}

fn assemble_report(
    item_text: &str,
    parsed: &ParsedItem,
    pricing: V3PriceVerdict,
    alternatives: Vec<AdvisorMove>,
    mut warnings: Vec<String>,
    elapsed_ms: u64,
    depth: u8,
) -> CraftAdvisorReport {
    let (max_prefixes, max_suffixes) = parsed.max_prefix_suffix_caps();
    let prefixes = parsed.mods.iter().filter(|m| m.side == "prefix").count() as u8;
    let suffixes = parsed.mods.iter().filter(|m| m.side == "suffix").count() as u8;
    let is_crafted = parsed.mods.iter().any(|m| m.crafted);
    let is_fractured = parsed.fractured_item || parsed.mods.iter().any(|m| m.fractured);
    let is_desecrated =
        parsed.mods.iter().any(|m| m.desecrated) || poe2_craft_solver::has_unrevealed_veil(item_text);
    let (obs_es, proj_es) = synth::observe_and_project_es(parsed);

    if let Some(ref note) = pricing.unfinished_finish_note
        && !warnings.iter().any(|w| w == note)
    {
        warnings.push(note.clone());
    }

    let verdict = alternatives.first().cloned().unwrap_or_else(|| AdvisorMove {
        move_id: "stop".to_string(),
        short_name: "Sell As-Is".to_string(),
        action_label: "STOP & Sell As-Is".to_string(),
        badge: "STOP".to_string(),
        ev_div: pricing.fair_div,
        hit_prob: 1.0,
        transparent_summary: format!("Sell As-Is ({:.2}d)", pricing.fair_div),
        ..Default::default()
    });

    let is_preview =
        verdict.move_id == "preview" || verdict.badge.eq_ignore_ascii_case("PREVIEW");
    if !is_preview
        && crate::v3_pricer::is_exceptional_uncorrupted(parsed)
        && parsed.ilvl >= 80
        && pricing.fair_div < 0.50
    {
        let normal_max = poe2_craft_solver::normal_max_sockets(&parsed.slot_key);
        let msg = format!(
            "Exceptional +1 socket base ({}S > {}S normal max, i{}) — local estimate ({:.2}d) may undervalue raw crafting bases; press [F9] Live Comps to check market floor.",
            parsed.sockets, normal_max, parsed.ilvl, pricing.fair_div
        );
        if !warnings.iter().any(|w| w == &msg) {
            warnings.push(msg);
        }
    }

    CraftAdvisorReport {
        item_name: if parsed.name.trim().is_empty() {
            parsed.base_type.clone()
        } else {
            parsed.name.clone()
        },
        base_type: parsed.base_type.clone(),
        slot_key: parsed.slot_key.clone(),
        rarity: parsed.rarity.clone(),
        ilvl: parsed.ilvl,
        quality: parsed.quality,
        sockets: parsed.sockets,
        prefixes,
        suffixes,
        max_prefixes,
        max_suffixes,
        is_crafted,
        is_fractured,
        is_desecrated,
        is_corrupted: parsed.corrupted,
        observed_es: pricing.observed_es.unwrap_or(obs_es),
        projected_es: pricing.projected_es.unwrap_or(proj_es),
        pricing,
        verdict,
        alternatives,
        warnings,
        elapsed_ms,
        depth,
    }
}
