//! Concrete-Outcome V3 Craft Advisor (`poe2-merchant::craft_advisor`, `#![forbid(unsafe_code)]`).
//!
//! Synthesizes concrete PoE2 1.0 crafting outcomes (`synth.rs`), prices unique outcomes in ONE
//! parallel batch (`eval.rs` / `outcome_pricing.rs`), and ratio-anchors to `v3_pricer.rs`.

#![forbid(unsafe_code)]

pub mod confidence;
pub mod eval;
pub mod moves;
pub mod outcome_pricing;
pub mod policy_iter;
pub mod pool_eval;
pub mod synth;
pub mod unveil;
pub use confidence::estimate_rare_outcome_confidence;

#[cfg(test)]
#[path = "../../../poe2-craft-solver/tests/golden/mod.rs"]
mod golden;
#[cfg(test)]
mod golden_tests;

#[cfg(test)]
mod tests;

use crate::history::hash_item_text;
use crate::local_model::{
    LocalFactorModel, load_local_factor_model_cached_arc, load_model_overrides_cached_arc,
};
use crate::normal_bases::load_normal_base_prices_cached_arc;
use crate::paths::low_confidence_queue_path;
use crate::v3_pricer::{
    V3PriceRequest, V3PriceSource, V3PriceVerdict, finish_stage_b_live_comps, stage_a_price_item_v3,
};
use anyhow::{Result, anyhow};
use chrono::Utc;
use poe2_craft_solver::{ParsedItem, Poe2Db, SolverPrices, parse_poe2_item};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;
use std::time::Instant;

/// Default minimum calibrated confidence score (`0..=100`) required before emitting craft
/// recommendations. Estimates below this threshold fail explicitly (`LOW_CONF`) and trigger
/// automated market-data resolution (Hard Invariant #2). Set `min_confidence = 0` to disable.
pub const DEFAULT_MIN_CONFIDENCE: u8 = 50;

/// Structured low-confidence resolution request appended to
/// `<league_dir>/low_confidence_resolution_queue.jsonl` so background/Kaizen workers
/// automatically fetch missing Trade2 comps and retrain sparse/unseen slots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LowConfidenceResolutionRequest {
    pub slot_key: String,
    pub base_type: String,
    pub item_hash: String,
    pub confidence_score: u8,
    pub reason: String,
    pub raw_text: String,
    pub queued_at_utc: String,
}

/// Append a deduplicated [`LowConfidenceResolutionRequest`] to
/// `<league_dir>/low_confidence_resolution_queue.jsonl`.
///
/// Deduplicates by `item_hash` across existing queued entries so repeated solves of the same
/// low-confidence item never spam the queue. Returns `Ok(true)` when queued (newly written or
/// already pending in the queue).
pub fn enqueue_low_confidence_resolution(
    league_dir: &Path,
    entry: &LowConfidenceResolutionRequest,
) -> Result<bool> {
    if league_dir.as_os_str().is_empty() || entry.item_hash.trim().is_empty() {
        return Ok(false);
    }
    let path = low_confidence_queue_path(league_dir);
    if let Ok(existing) = fs::read_to_string(&path) {
        for line in existing.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(rec) = serde_json::from_str::<LowConfidenceResolutionRequest>(trimmed)
                && rec.item_hash == entry.item_hash
            {
                return Ok(true);
            }
        }
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let line = serde_json::to_string(entry)?;
    let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(f, "{line}")?;
    Ok(true)
}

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
    CycleSummary, INTERNAL_BELLMAN_MIN_NET_DIV, MAX_PI_ITERS, MAX_POLICY_STATES, PolicyAction,
    PolicyChoice, PolicyEvalResult, PolicyIterationResult, PolicyNode, PolicyTarget,
    PolicyTransition, evaluate_policy, evaluate_root_action_with_cycle, extract_policy_chain,
    run_policy_iteration, solve_linear_system, tarjan_scc,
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
    /// Minimum calibrated confidence score (`0..=100`) required before recommending craft moves
    /// (default: [`DEFAULT_MIN_CONFIDENCE`] = `50`; `0` disables confidence gating).
    pub min_confidence: u8,
    /// Allow appending deduplicated low-confidence auto-resolution requests to
    /// `<league_dir>/low_confidence_resolution_queue.jsonl` (disabled when CLI passes `--no-log`).
    pub allow_auto_resolve_queue: bool,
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
    /// EV-weighted terminal `LocalFactorModel` confidence (`0..=95`) propagated backwards from
    /// multi-step Bellman continuation states when Bellman continuation improved this branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_confidence: Option<u8>,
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
    /// Full expected crafting spend across step 1 + all downstream Bellman/MDP continuations,
    /// retries, and replacement bases (Divines). Defaults to `cost_div` on 1-step moves.
    #[serde(default)]
    pub total_expected_cost_div: f64,
    /// Optional calibrated Rare outcome confidence (`0..=95`) computed directly on synthesized
    /// Rare target items (e.g. MDP archetypes) so Normal-base floor confidence never masks sparse
    /// Rare slot models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_confidence: Option<u8>,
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
    /// Bellman lookahead depth actually executed (`1` = root only, `2..=4+` = multi-hop graph).
    #[serde(default)]
    pub depth: u8,
    /// Deepest induced-graph lookahead depth actually reached during Bellman policy search.
    #[serde(default)]
    pub search_depth_reached: u8,
    /// Total induced MDP states (`1` root + expanded continuation states) explored in the graph.
    #[serde(default)]
    pub policy_states_explored: usize,
    /// Empirically calibrated confidence score (`0..=100`) combining slot sample depth, residual
    /// accuracy, feature coverage, live comp support, and data freshness.
    #[serde(default)]
    pub confidence_score: u8,
    /// True when `min_confidence > 0` and `confidence_score < min_confidence`, causing the advisor
    /// to refuse speculative craft clicks explicitly instead of guessing blindly.
    #[serde(default)]
    pub confidence_gated: bool,
    /// Explicit diagnostic reason naming why confidence fell below threshold when gated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence_error: Option<String>,
    /// True when a deduplicated auto-resolution request was queued to
    /// `<league_dir>/low_confidence_resolution_queue.jsonl`.
    #[serde(default)]
    pub auto_resolve_queued: bool,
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
    let fin_cost_div =
        crate::poe2price::finishing_cost_preserving_non_iron_runes_div(&parsed, req.prices);

    let mut price_req = V3PriceRequest::new(
        req.item_text,
        req.league,
        req.league_dir.to_path_buf(),
        req.prices.effective_cpd(),
        req.prices.effective_epd(),
    );
    price_req.allow_live_comps = req.allow_live_comps;
    price_req.no_cache = req.no_cache;
    price_req.min_confidence = req.min_confidence;
    price_req.poesessid = req.poesessid.map(str::to_string);
    price_req.poe2price_bin = req.bin_override.map(Path::to_path_buf);
    price_req.parsed = Some(parsed.clone());
    price_req.finishing_cost_div = Some(fin_cost_div);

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
        1,
        1,
        0,
        false,
        req.league_dir,
        None,
        None,
        None,
        req.prices.effective_epd(),
    );
    on_preview(preview_report);

    // 3. Generate candidate moves (<1ms) using Stage A pricing + live learned local model & poe2db
    let _pool_cache_guard = pool_eval::enter_scoped_pool_cache();
    let _hash_cache_guard = eval::enter_scoped_hash_cache();
    let local_model = load_local_factor_model_cached_arc(req.league_dir, req.league);
    let model_overrides = load_model_overrides_cached_arc(req.league_dir);
    let normal_bases = load_normal_base_prices_cached_arc(req.league_dir);
    let is_locked = parsed.corrupted || parsed.rarity.eq_ignore_ascii_case("Unique");
    let has_veil = poe2_craft_solver::has_unrevealed_veil(req.item_text);
    let offline_low_conf_gated = !req.allow_live_comps
        && !is_locked
        && !has_veil
        && req.min_confidence > 0
        && stage_a.preliminary_verdict.source != V3PriceSource::Unavailable
        && stage_a.preliminary_verdict.calibrated_confidence() < req.min_confidence;
    let (raw_candidates, mut warnings) = moves::generate_candidate_moves_with_model_and_bases(
        &parsed,
        req.item_text,
        req.pdb,
        req.prices,
        &stage_a.preliminary_verdict,
        &local_model,
        &model_overrides,
        &normal_bases,
    );
    let candidates = eval::prune_dominated_candidates(raw_candidates);
    let collected = eval::collect_unique_outcome_texts(
        &candidates,
        eval::MAX_ADVISOR_UNIQUE_OUTCOMES,
    );

    // 4. Run Stage B (live Trade2 comps) AND Stage C (candidate outcome local-model batch) IN PARALLEL
    let run_stage_c = !offline_low_conf_gated
        && stage_a.preliminary_verdict.ml_estimate.is_some()
        && !collected.unique_texts.is_empty();
    let (pricing_res, batch_priced): (Result<V3PriceVerdict>, Vec<Option<(f64, u8)>>) =
        std::thread::scope(|scope| {
            let stage_b_handle = scope.spawn(|| finish_stage_b_live_comps(&price_req, stage_a));
            let batch_priced = if run_stage_c {
                let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
                eval::price_outcome_texts_with_conf_and_cpd(
                    &refs,
                    &local_model,
                    &model_overrides,
                    req.prices.effective_epd(),
                    req.prices.effective_cpd(),
                    req.pdb,
                )
            } else {
                vec![None; collected.unique_texts.len()]
            };
            let pricing_res = stage_b_handle
                .join()
                .unwrap_or_else(|_| Err(anyhow!("Stage B live comps thread panicked")));
            (pricing_res, batch_priced)
        });
    let pricing = pricing_res?;
    let batch_prices: Vec<Option<f64>> = batch_priced.iter().map(|o| o.map(|(v, _)| v)).collect();

    // 5. Induced-graph Howard Policy Iteration + Tarjan SCC cycle solver + ratio-anchoring + move
    //    ranking against final reconciled V3PriceVerdict. Skip speculative Depth-4 search when the
    //    Hard Invariant #2 confidence gate will unconditionally refuse craft clicks anyway.
    let allow_vendor = !crate::v3_pricer::is_exceptional_uncorrupted(&parsed);
    let confidence_gated_skip = !is_locked
        && !has_veil
        && req.min_confidence > 0
        && pricing.source != V3PriceSource::Unavailable
        && pricing.calibrated_confidence() < req.min_confidence;
    let bellman = eval::BellmanContext {
        root_item_text: req.item_text,
        pdb: req.pdb,
        prices: req.prices,
        local_model: &local_model,
        overrides: &model_overrides,
        depth: eval::DEFAULT_BELLMAN_DEPTH,
    };
    let policy_cont = if confidence_gated_skip {
        eval::PolicyContinuations::default()
    } else {
        eval::compute_policy_continuations(
            &candidates,
            &pricing,
            req.min_craft_net_div,
            &collected,
            &batch_priced,
            &bellman,
            |texts| {
                eval::price_outcome_texts_with_conf_and_cpd(
                    texts,
                    &local_model,
                    &model_overrides,
                    req.prices.effective_epd(),
                    req.prices.effective_cpd(),
                    req.pdb,
                )
            },
        )
    };
    let skip_graph = pricing.source == V3PriceSource::Unavailable || confidence_gated_skip;
    let search_depth_reached = if skip_graph { 1 } else { policy_cont.search_depth_reached.max(1) };
    let policy_states_explored = if skip_graph { 1 } else { policy_cont.policy_states_explored.max(1) };
    let actual_depth = if skip_graph { 1 } else { bellman.depth.max(search_depth_reached) };
    let (mut alternatives, dropped_unpriced) = if confidence_gated_skip {
        (Vec::new(), 0)
    } else {
        eval::score_candidates_with_policy_and_cycles(
            &candidates,
            &pricing,
            req.min_craft_net_div,
            &collected,
            &batch_prices,
            &policy_cont,
            allow_vendor,
        )
    };
    if dropped_unpriced > 0 {
        warnings.push(format!(
            "Skipped {dropped_unpriced} craft move(s): ML pricer rate-limited or unavailable — retry shortly"
        ));
    }
    rewrite_unavailable_check_messages(&mut alternatives, &parsed, &pricing);

    Ok(assemble_report(
        req.item_text,
        &parsed,
        pricing,
        alternatives,
        warnings,
        t0.elapsed().as_millis() as u64,
        actual_depth,
        search_depth_reached,
        policy_states_explored,
        req.min_confidence,
        req.allow_auto_resolve_queue,
        req.league_dir,
        Some(req.pdb),
        Some(&local_model),
        Some(&model_overrides),
        req.prices.effective_epd(),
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
pub fn advise_item_v3_with_evaluator_depth<P, F>(
    req: &CraftAdvisorRequest<'_>,
    mut pricing: V3PriceVerdict,
    depth: u8,
    mut batch_eval: F,
) -> Result<CraftAdvisorReport>
where
    P: eval::BatchPriceItem,
    F: FnMut(&[&str]) -> Vec<P>,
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
    let _pool_cache_guard = pool_eval::enter_scoped_pool_cache();
    let _hash_cache_guard = eval::enter_scoped_hash_cache();
    let local_model = load_local_factor_model_cached_arc(req.league_dir, req.league);
    let model_overrides = load_model_overrides_cached_arc(req.league_dir);
    let normal_bases = load_normal_base_prices_cached_arc(req.league_dir);
    let (raw_candidates, warnings) = moves::generate_candidate_moves_with_model_and_bases(
        &parsed,
        req.item_text,
        req.pdb,
        req.prices,
        &pricing,
        &local_model,
        &model_overrides,
        &normal_bases,
    );
    let candidates = eval::prune_dominated_candidates(raw_candidates);
    let effective_depth = if pricing.source == V3PriceSource::Unavailable { 1 } else { depth.max(1) };
    let (mut alternatives, search_depth_reached, policy_states_explored) =
        if pricing.source == V3PriceSource::Unavailable {
            (
                eval::score_candidates_with_batch_prices_checked_with_policy(
                    &candidates,
                    &pricing,
                    req.min_craft_net_div,
                    &eval::CollectedOutcomes::default(),
                    &[],
                    !is_exceptional,
                )
                .0,
                1u8,
                1usize,
            )
        } else {
            let collected =
                eval::collect_unique_outcome_texts(&candidates, eval::MAX_ADVISOR_UNIQUE_OUTCOMES);
            let batch_priced: Vec<P> = if collected.unique_texts.is_empty() {
                Vec::new()
            } else {
                let refs: Vec<&str> = collected.unique_texts.iter().map(String::as_str).collect();
                batch_eval(&refs)
            };
            let batch_prices: Vec<Option<f64>> =
                batch_priced.iter().map(|item| item.price_and_conf().map(|(v, _)| v)).collect();
            let bellman = eval::BellmanContext {
                root_item_text: req.item_text, pdb: req.pdb, prices: req.prices,
                local_model: &local_model, overrides: &model_overrides, depth: effective_depth,
            };
            let policy_cont = eval::compute_policy_continuations(
                &candidates,
                &pricing,
                req.min_craft_net_div,
                &collected,
                &batch_priced,
                &bellman,
                batch_eval,
            );
            let depth_reached = policy_cont.search_depth_reached.max(1);
            let states_explored = policy_cont.policy_states_explored.max(1);
            let scored = eval::score_candidates_with_policy_and_cycles(
                &candidates,
                &pricing,
                req.min_craft_net_div,
                &collected,
                &batch_prices,
                &policy_cont,
                !is_exceptional,
            )
            .0;
            (scored, depth_reached, states_explored)
        };

    rewrite_unavailable_check_messages(&mut alternatives, &parsed, &pricing);

    Ok(assemble_report(
        req.item_text,
        &parsed,
        pricing,
        alternatives,
        warnings,
        t0.elapsed().as_millis() as u64,
        effective_depth,
        search_depth_reached,
        policy_states_explored,
        req.min_confidence,
        req.allow_auto_resolve_queue,
        req.league_dir,
        Some(req.pdb),
        Some(&local_model),
        Some(&model_overrides),
        req.prices.effective_epd(),
    ))
}

fn rewrite_unavailable_check_messages(
    alternatives: &mut [AdvisorMove],
    parsed: &ParsedItem,
    pricing: &V3PriceVerdict,
) {
    if pricing.source != V3PriceSource::Unavailable {
        return;
    }
    if parsed.rarity.eq_ignore_ascii_case("Unique") {
        let msg = "Unique not in local price book — press F9 for live Trade2 comps";
        for mv in alternatives {
            if mv.badge.eq_ignore_ascii_case("CHECK") {
                mv.action_label = msg.to_string();
                mv.transparent_summary = msg.to_string();
                mv.plan_steps = vec![msg.to_string()];
                for o in &mut mv.outcomes {
                    o.label = "Press F9 for live Trade2 comps".to_string();
                }
            }
        }
    } else if parsed.rarity.eq_ignore_ascii_case("Normal") {
        for mv in alternatives {
            if mv.badge.eq_ignore_ascii_case("CHECK") {
                mv.action_label = "CHECK — ML pricer does not price Normal bases".to_string();
                mv.transparent_summary =
                    "ML pricer does not support Normal bases — check base Trade2 comps manually"
                        .to_string();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn assemble_report(
    item_text: &str,
    parsed: &ParsedItem,
    pricing: V3PriceVerdict,
    mut alternatives: Vec<AdvisorMove>,
    mut warnings: Vec<String>,
    elapsed_ms: u64,
    depth: u8,
    search_depth_reached: u8,
    policy_states_explored: usize,
    min_confidence: u8,
    allow_auto_resolve_queue: bool,
    league_dir: &Path,
    pdb: Option<&Poe2Db>,
    local_model: Option<&LocalFactorModel>,
    model_overrides: Option<&crate::local_model::ModelOverridesFile>,
    ex_per_div: f64,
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

    let base_confidence_score = pricing.calibrated_confidence();

    let mut verdict = alternatives.first().cloned().unwrap_or_else(|| AdvisorMove {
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
    let is_locked = parsed.corrupted || parsed.rarity.eq_ignore_ascii_case("Unique");
    // A pending unrevealed veil requires unveiling at the Well of Souls / Forgemark by game rules
    // before any other currency can be applied (0-cost mandatory state reveal, not a speculative craft).
    let is_mandatory_free_unveil =
        verdict.move_id == "unveil_required" && verdict.badge.eq_ignore_ascii_case("UNVEIL");
    // Unpriced Normal bases already emit an explicit `CHECK` refusal with zero speculative moves.
    let is_unpriced_normal_check = pricing.source == V3PriceSource::Unavailable
        && parsed.rarity.eq_ignore_ascii_case("Normal")
        && verdict.badge.eq_ignore_ascii_case("CHECK");

    let is_non_stop_craft = !is_preview
        && !is_locked
        && !is_mandatory_free_unveil
        && !is_unpriced_normal_check
        && verdict.move_id != "stop"
        && verdict.move_id != "vendor"
        && !verdict.badge.eq_ignore_ascii_case("STOP")
        && !verdict.badge.eq_ignore_ascii_case("VENDOR")
        && !verdict.badge.eq_ignore_ascii_case("CHECK");

    // Hard Invariant #2 (Anti-Confidence-Laundering): When a Normal/Magic base was priced by
    // `NormalBasePriceTable` (high confidence from white-base listings) and the advisor recommends
    // crafting into a Rare, cap report confidence by the slot's real Rare `LocalFactorModel`
    // outcome confidence so sparse/untrained Rare slots (e.g. n=2 comps) never masquerade at 90%!
    let priced_by_normal_base_table = pricing
        .liquidity_note
        .as_deref()
        .is_some_and(|n| n.starts_with("Normal base floor"));
    let mut confidence_score = base_confidence_score;
    if is_non_stop_craft
        && priced_by_normal_base_table
        && (parsed.rarity.eq_ignore_ascii_case("Normal")
            || parsed.rarity.eq_ignore_ascii_case("Magic"))
        && let (Some(pdb_ref), Some(model_ref), Some(ov_ref)) = (pdb, local_model, model_overrides)
    {
        let rare_conf = estimate_rare_outcome_confidence(
            parsed, &verdict, pdb_ref, model_ref, ov_ref, ex_per_div,
        );
        if rare_conf < confidence_score {
            confidence_score = rare_conf;
        }
        if rare_conf < DEFAULT_MIN_CONFIDENCE {
            let msg = format!(
                "Rare outcome valuation confidence for '{}' is {}% (< {}% threshold; Normal base floor {}% does not cover Rare craft outcomes).",
                parsed.slot_key, rare_conf, DEFAULT_MIN_CONFIDENCE, base_confidence_score
            );
            if !warnings.iter().any(|w| w == &msg) {
                warnings.push(msg);
            }
        }
    }

    let mut confidence_gated = false;
    let mut confidence_error: Option<String> = None;
    let mut auto_resolve_queued = false;

    if !is_preview
        && !is_locked
        && !is_mandatory_free_unveil
        && min_confidence > 0
        && confidence_score < min_confidence
    {
        confidence_gated = true;
        let reason = confidence::build_low_confidence_reason(parsed, &pricing, confidence_score, min_confidence, local_model);
        if allow_auto_resolve_queue && !league_dir.as_os_str().is_empty() {
            let entry = LowConfidenceResolutionRequest {
                slot_key: parsed.slot_key.clone(),
                base_type: parsed.base_type.clone(),
                item_hash: hash_item_text(item_text),
                confidence_score,
                reason: reason.clone(),
                raw_text: item_text.to_string(),
                queued_at_utc: Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
            };
            auto_resolve_queued = enqueue_low_confidence_resolution(league_dir, &entry).unwrap_or(false);
        }
        if !is_unpriced_normal_check {
            let action_label = format!(
                "LOW CONFIDENCE (<{min_confidence}%) — {}",
                if auto_resolve_queued {
                    "Auto-Resolving Market Data"
                } else {
                    "Fetch Live Comps / Retrain Slot"
                }
            );
            let plan_steps = if auto_resolve_queued {
                vec![
                    format!("Refused blind craft click: {reason}"),
                    "Queued deduplicated market-data resolution request in low_confidence_resolution_queue.jsonl".to_string(),
                    "Press [F9] Live Comps or re-run without --no-live to resolve immediately".to_string(),
                ]
            } else {
                vec![
                    format!("Refused blind craft click: {reason}"),
                    "Press [F9] Live Comps or run without --no-live (or pass --min-confidence 0 to inspect ungated moves)".to_string(),
                ]
            };
            verdict = AdvisorMove {
                move_id: "low_confidence".to_string(),
                short_name: format!("LOW CONF ({confidence_score}%)"),
                action_label,
                badge: "LOW_CONF".to_string(),
                target_slot: parsed.slot_key.clone(),
                target_mod: String::new(),
                cost_div: 0.0,
                total_expected_cost_div: 0.0,
                outcome_confidence: None,
                ev_div: pricing.fair_div,
                net_div: 0.0,
                hit_prob: 0.0,
                expected_downside_div: 0.0,
                transparent_summary: reason.clone(),
                outcomes: Vec::new(),
                plan_steps,
                top_mod_odds: Vec::new(),
            };
            // Clear all speculative craft alternatives so callers never hand the user a blind click.
            alternatives = vec![verdict.clone()];
        }
        if !warnings.iter().any(|w| w == &reason) {
            warnings.push(reason.clone());
        }
        confidence_error = Some(reason);
    }

    let has_normal_base_floor = pricing
        .liquidity_note
        .as_deref()
        .is_some_and(|n| n.starts_with("Normal base floor") && !n.contains("STALE"));
    if !is_preview
        && !has_normal_base_floor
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
        search_depth_reached,
        policy_states_explored,
        confidence_score,
        confidence_gated,
        confidence_error,
        auto_resolve_queued,
    }
}
