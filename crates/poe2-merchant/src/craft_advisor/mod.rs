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
pub mod synth;
pub mod unveil;

#[cfg(test)]
mod tests;

use crate::v3_pricer::{V3PriceRequest, V3PriceVerdict, price_item_v3};
use anyhow::{Result, anyhow};
use poe2_craft_solver::{
    ParsedItem, Poe2Db, SolverPrices, compute_finishing_cost, parse_poe2_item, state_from_parsed,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Instant;

pub use eval::{evaluate_candidates, evaluate_candidates_with_evaluator};
pub use moves::{CandidateMove, CandidateOutcome, generate_candidate_moves};
pub use synth::{
    BREACH_MAX_QUALITY_MOD_TEXT, HORROR_MOD_TEXT, add_horror_and_project_runes,
    remove_mod_and_add, replace_ele_res_with_chaos_res, set_catalyst_quality,
};
pub use unveil::{
    V3UnveilContext, V3UnveilOption, V3UnveilReport, evaluate_well_unveil_v3,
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
}

/// Run the Concrete-Outcome Craft Advisor end-to-end on a pasted PoE2 item.
pub fn advise_item_v3(req: &CraftAdvisorRequest<'_>) -> Result<CraftAdvisorReport> {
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

    let pricing = price_item_v3(&price_req)?;

    let (candidates, warnings) =
        moves::generate_candidate_moves(&parsed, req.item_text, req.pdb, req.prices, &pricing);
    let alternatives = eval::evaluate_candidates(
        &candidates,
        &pricing,
        req.league,
        req.league_dir,
        req.prices.effective_epd(),
        false,
        req.no_cache,
        req.min_craft_net_div,
        req.bin_override,
    );

    Ok(assemble_report(
        &parsed,
        pricing,
        alternatives,
        warnings,
        t0.elapsed().as_millis() as u64,
    ))
}

/// Deterministic testable entrypoint allowing unit tests to inject a precomputed [`V3PriceVerdict`]
/// and an offline batch price evaluator closure without spawning `poe2price.exe`.
pub fn advise_item_v3_with_evaluator<F>(
    req: &CraftAdvisorRequest<'_>,
    pricing: V3PriceVerdict,
    batch_eval: F,
) -> Result<CraftAdvisorReport>
where
    F: FnMut(&[&str]) -> Vec<Option<f64>>,
{
    let t0 = Instant::now();
    let parsed = parse_poe2_item(req.item_text, req.pdb)
        .map_err(|e| anyhow!("Failed to parse PoE2 item: {e}"))?;
    let (candidates, warnings) =
        moves::generate_candidate_moves(&parsed, req.item_text, req.pdb, req.prices, &pricing);
    let alternatives = eval::evaluate_candidates_with_evaluator(
        &candidates,
        &pricing,
        req.min_craft_net_div,
        batch_eval,
    );

    Ok(assemble_report(
        &parsed,
        pricing,
        alternatives,
        warnings,
        t0.elapsed().as_millis() as u64,
    ))
}

fn assemble_report(
    parsed: &ParsedItem,
    pricing: V3PriceVerdict,
    alternatives: Vec<AdvisorMove>,
    mut warnings: Vec<String>,
    elapsed_ms: u64,
) -> CraftAdvisorReport {
    let (_, meta) = state_from_parsed(parsed);
    let (max_prefixes, max_suffixes) = meta.max_ps();
    let prefixes = parsed.mods.iter().filter(|m| m.side == "prefix").count() as u8;
    let suffixes = parsed.mods.iter().filter(|m| m.side == "suffix").count() as u8;
    let is_crafted = parsed.mods.iter().any(|m| m.crafted);
    let is_fractured = parsed.fractured_item || parsed.mods.iter().any(|m| m.fractured);
    let is_desecrated = parsed.mods.iter().any(|m| m.desecrated);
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
    }
}
