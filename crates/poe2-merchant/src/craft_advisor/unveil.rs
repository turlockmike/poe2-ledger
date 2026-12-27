//! Well of Souls 3-Way Unveil Picker (`craft_advisor::unveil`).
//!
//! Synthesizes each of the 3 unveiled candidate options directly onto the stripped item
//! (preserving Catalyst quality scaling & Q20/Iron Rune projection), evaluates all 3 options
//! plus the base item in ONE parallel `fetch_poe2price_batch` call (`~120ms`), ranks picks
//! 1/2/3 with exact Divine values & `+div` margin over #2, and advises whether an
//! `Omen of Abyssal Echoes` reroll is worthwhile when all 3 options are weak.
//!
//! `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::craft_advisor::eval::price_outcome_texts_with_local_model;
use crate::craft_advisor::synth::{remove_mod_and_add, set_catalyst_quality};
use crate::poe2price::project_unfinished_defences_for_poe2price;
use anyhow::{Result, anyhow};
use poe2_craft_solver::{
    Poe2Db, SolverPrices, parse_poe2_item, strip_veiled_placeholder,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Instant;

/// Context for [`evaluate_well_unveil_v3`].
#[derive(Clone, Debug)]
pub struct V3UnveilContext<'a> {
    pub league: &'a str,
    pub league_dir: &'a Path,
    pub pdb: &'a Poe2Db,
    pub prices: &'a SolverPrices,
    pub no_cache: bool,
    pub bin_override: Option<&'a Path>,
}

/// One ranked Well of Souls unveil choice.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct V3UnveilOption {
    /// Original 0-based index (`0`, `1`, or `2`) in the input `options` array.
    pub index: usize,
    /// 1-based rank (`1` = best pick).
    pub rank: usize,
    pub option_text: String,
    pub value_div: f64,
    /// For `#1`: positive edge over `#2`. For `#2`/`#3`: negative delta vs `#1`.
    pub delta_vs_second_div: f64,
    pub synthesized_text: String,
}

/// Ranked 3-way Well of Souls unveil recommendation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct V3UnveilReport {
    pub item_name: String,
    pub base_type: String,
    pub slot_key: String,
    pub best_index: usize,
    pub best_value_div: f64,
    pub margin_over_second_div: f64,
    pub base_value_div: f64,
    pub echoes_cost_div: f64,
    pub recommend_echoes_reroll: bool,
    pub verdict_banner: String,
    /// Ranked best-first (`options[0]` is `#1 TAKE`).
    pub options: Vec<V3UnveilOption>,
    pub elapsed_ms: u64,
}

fn round_4dp(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        (v * 10_000.0).round() * 0.0001
    } else {
        0.0
    }
}

fn detect_catalyst_kind_from_text(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Quality (")
            && let Some(end) = rest.find(')')
        {
            let kind = rest[..end].trim();
            if !kind.is_empty() {
                return Some(kind.to_string());
            }
        }
    }
    None
}

fn synthesize_unveil_candidate(
    stripped_text: &str,
    parsed_base: &poe2_craft_solver::ParsedItem,
    option_text: &str,
    pdb: &Poe2Db,
    cat_kind: Option<&str>,
) -> String {
    let added = remove_mod_and_add(
        stripped_text,
        parsed_base,
        None,
        Some(option_text.trim()),
        false,
        false,
        true,
    );
    let with_cat = if let Some(kind) = cat_kind
        && parsed_base.quality > 0
        && let Ok(re_parsed) = parse_poe2_item(&added, pdb)
    {
        set_catalyst_quality(&added, &re_parsed, parsed_base.quality, kind)
    } else {
        added
    };
    if let Ok(re_parsed) = parse_poe2_item(&with_cat, pdb)
        && let Some(projected) = project_unfinished_defences_for_poe2price(&with_cat, &re_parsed)
    {
        return projected;
    }
    with_cat
}

/// Evaluate 2 or 3 real Well of Souls unveil options in `<2ms` purely via our native
/// [`LocalFactorModel`] (zero external `poe2price` dependency).
pub fn evaluate_well_unveil_options_v3(
    base_item_text: &str,
    options: &[String],
    ctx: &V3UnveilContext<'_>,
) -> Result<V3UnveilReport> {
    evaluate_well_unveil_options_v3_with_evaluator(base_item_text, options, ctx, |texts| {
        price_outcome_texts_with_local_model(
            texts,
            ctx.league,
            ctx.league_dir,
            ctx.prices.effective_epd(),
            true,
            ctx.no_cache,
            ctx.bin_override,
            ctx.pdb,
        )
    })
}

/// Evaluate 3 Well of Souls unveil options in `<2ms` via our native [`LocalFactorModel`].
pub fn evaluate_well_unveil_v3(
    base_item_text: &str,
    options: &[String; 3],
    ctx: &V3UnveilContext<'_>,
) -> Result<V3UnveilReport> {
    evaluate_well_unveil_options_v3(base_item_text, &options[..], ctx)
}

/// Deterministic testable version of [`evaluate_well_unveil_v3`] accepting an arbitrary slice of
/// real non-empty unveil options (`2` or `3` options; empty padded entries are ignored) and an
/// offline batch evaluator closure.
///
/// Returns `Err` if ALL options fail to price (`None` from rate-limiting/offline), and marks the
/// verdict banner `"CHECK"` if any option could not be priced so we never print fake `"PICK #1 (0.00d)"`.
pub fn evaluate_well_unveil_options_v3_with_evaluator<F>(
    base_item_text: &str,
    options: &[String],
    ctx: &V3UnveilContext<'_>,
    mut batch_eval: F,
) -> Result<V3UnveilReport>
where
    F: FnMut(&[&str]) -> Vec<Option<f64>>,
{
    let t0 = Instant::now();
    let stripped = strip_veiled_placeholder(base_item_text);
    let parsed_base = parse_poe2_item(&stripped, ctx.pdb)
        .map_err(|e| anyhow!("Failed to parse unveil base item: {e}"))?;
    let cat_kind = detect_catalyst_kind_from_text(&stripped);

    let real_opts: Vec<(usize, String)> = options
        .iter()
        .enumerate()
        .filter_map(|(idx, s)| {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| (idx, trimmed.to_string()))
        })
        .collect();
    if real_opts.is_empty() {
        return Err(anyhow!("No non-empty unveil options provided"));
    }

    let synth_opts: Vec<String> = real_opts
        .iter()
        .map(|(_, txt)| {
            synthesize_unveil_candidate(&stripped, &parsed_base, txt, ctx.pdb, cat_kind.as_deref())
        })
        .collect();
    let base_proj = project_unfinished_defences_for_poe2price(&stripped, &parsed_base)
        .unwrap_or_else(|| stripped.clone());

    let mut batch_inputs: Vec<&str> = Vec::with_capacity(synth_opts.len() + 1);
    for s in &synth_opts {
        batch_inputs.push(s.as_str());
    }
    batch_inputs.push(base_proj.as_str());
    let vals = batch_eval(&batch_inputs);

    let opt_raw: Vec<Option<f64>> = (0..real_opts.len())
        .map(|i| {
            vals.get(i)
                .copied()
                .flatten()
                .filter(|v| v.is_finite() && *v >= 0.0)
        })
        .collect();
    let priced_count = opt_raw.iter().filter(|v| v.is_some()).count();
    if priced_count == 0 {
        return Err(anyhow!(
            "Unveil pricing unavailable (all {} options unpriced / rate-limited)",
            real_opts.len()
        ));
    }
    let any_missing = priced_count < real_opts.len();
    let base_value_div = round_4dp(
        vals.get(real_opts.len())
            .copied()
            .flatten()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0),
    );

    let mut ranked: Vec<(V3UnveilOption, bool)> = real_opts
        .iter()
        .enumerate()
        .map(|(pos, (orig_idx, txt))| {
            let val_opt = opt_raw[pos];
            (
                V3UnveilOption {
                    index: *orig_idx,
                    rank: 0,
                    option_text: txt.clone(),
                    value_div: round_4dp(val_opt.unwrap_or(0.0)),
                    delta_vs_second_div: 0.0,
                    synthesized_text: synth_opts[pos].clone(),
                },
                val_opt.is_some(),
            )
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.0.value_div.total_cmp(&a.0.value_div))
            .then_with(|| a.0.index.cmp(&b.0.index))
    });

    let mut ranked_opts: Vec<V3UnveilOption> = ranked.into_iter().map(|(o, _)| o).collect();
    let best_val = ranked_opts[0].value_div;
    let second_val = ranked_opts.get(1).map(|o| o.value_div).unwrap_or(0.0);
    let margin = round_4dp((best_val - second_val).max(0.0));

    for (pos, opt) in ranked_opts.iter_mut().enumerate() {
        opt.rank = pos + 1;
        opt.delta_vs_second_div = if pos == 0 {
            margin
        } else {
            let diff = ((best_val - opt.value_div).max(0.0) * 10_000.0).round() * 0.0001;
            if diff <= 1e-6 { 0.0 } else { -diff }
        };
    }

    let echoes_cost_div = round_4dp(
        ctx.prices
            .price_div("Omen of Abyssal Echoes")
            .unwrap_or(0.0),
    );
    let best_lift = (best_val - base_value_div).max(0.0);
    let recommend_echoes_reroll = !any_missing
        && echoes_cost_div > 0.0
        && base_value_div >= echoes_cost_div * 1.5
        && best_lift < echoes_cost_div * 0.25;

    let best_pick_num = ranked_opts[0].index + 1;
    let verdict_banner = if any_missing {
        format!(
            "CHECK — partial unveil pricing ({priced_count}/{} priced; best priced Box#{best_pick_num}: {best_val:.2}d)",
            real_opts.len()
        )
    } else if recommend_echoes_reroll {
        format!(
            "REROLL w/ Abyssal Echoes ({echoes_cost_div:.2}d) — all {} options weak (best Box#{best_pick_num}: {best_val:.2}d vs {base_value_div:.2}d base)",
            real_opts.len()
        )
    } else {
        format!("PICK Box#{best_pick_num} ({best_val:.2}d, +{margin:.2}d over 2nd)")
    };

    Ok(V3UnveilReport {
        item_name: if parsed_base.name.trim().is_empty() {
            parsed_base.base_type.clone()
        } else {
            parsed_base.name.clone()
        },
        base_type: parsed_base.base_type,
        slot_key: parsed_base.slot_key,
        best_index: ranked_opts[0].index,
        best_value_div: best_val,
        margin_over_second_div: margin,
        base_value_div,
        echoes_cost_div,
        recommend_echoes_reroll,
        verdict_banner,
        options: ranked_opts,
        elapsed_ms: t0.elapsed().as_millis() as u64,
    })
}

/// Deterministic testable version of [`evaluate_well_unveil_v3`] accepting a 3-element option array.
pub fn evaluate_well_unveil_v3_with_evaluator<F>(
    base_item_text: &str,
    options: &[String; 3],
    ctx: &V3UnveilContext<'_>,
    batch_eval: F,
) -> Result<V3UnveilReport>
where
    F: FnMut(&[&str]) -> Vec<Option<f64>>,
{
    evaluate_well_unveil_options_v3_with_evaluator(base_item_text, &options[..], ctx, batch_eval)
}
