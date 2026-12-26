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

use crate::craft_advisor::synth::{remove_mod_and_add, set_catalyst_quality};
use crate::poe2price::{fetch_poe2price_batch, project_unfinished_defences_for_poe2price};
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

/// Evaluate 3 Well of Souls unveil options in parallel via `fetch_poe2price_batch` (`~120ms`).
pub fn evaluate_well_unveil_v3(
    base_item_text: &str,
    options: &[String; 3],
    ctx: &V3UnveilContext<'_>,
) -> Result<V3UnveilReport> {
    evaluate_well_unveil_v3_with_evaluator(base_item_text, options, ctx, |texts| {
        fetch_poe2price_batch(
            texts,
            ctx.league,
            ctx.league_dir,
            ctx.prices.effective_epd(),
            false,
            ctx.no_cache,
            ctx.bin_override,
        )
        .into_iter()
        .map(|opt| opt.map(|e| e.price_div))
        .collect()
    })
}

/// Deterministic testable version of [`evaluate_well_unveil_v3`] accepting an offline batch
/// evaluator closure.
pub fn evaluate_well_unveil_v3_with_evaluator<F>(
    base_item_text: &str,
    options: &[String; 3],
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

    let synth_opts: [String; 3] = [
        synthesize_unveil_candidate(&stripped, &parsed_base, &options[0], ctx.pdb, cat_kind.as_deref()),
        synthesize_unveil_candidate(&stripped, &parsed_base, &options[1], ctx.pdb, cat_kind.as_deref()),
        synthesize_unveil_candidate(&stripped, &parsed_base, &options[2], ctx.pdb, cat_kind.as_deref()),
    ];
    let base_proj = project_unfinished_defences_for_poe2price(&stripped, &parsed_base)
        .unwrap_or_else(|| stripped.clone());

    let batch_inputs: [&str; 4] = [
        synth_opts[0].as_str(),
        synth_opts[1].as_str(),
        synth_opts[2].as_str(),
        base_proj.as_str(),
    ];
    let vals = batch_eval(&batch_inputs);

    let opt_vals: [f64; 3] = [
        round_4dp(vals.first().copied().flatten().unwrap_or(0.0)),
        round_4dp(vals.get(1).copied().flatten().unwrap_or(0.0)),
        round_4dp(vals.get(2).copied().flatten().unwrap_or(0.0)),
    ];
    let base_value_div = round_4dp(vals.get(3).copied().flatten().unwrap_or(0.0));

    let mut ranked: Vec<V3UnveilOption> = (0..3)
        .map(|i| V3UnveilOption {
            index: i,
            rank: 0,
            option_text: options[i].trim().to_string(),
            value_div: opt_vals[i],
            delta_vs_second_div: 0.0,
            synthesized_text: synth_opts[i].clone(),
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.value_div
            .total_cmp(&a.value_div)
            .then_with(|| a.index.cmp(&b.index))
    });

    let best_val = ranked[0].value_div;
    let second_val = ranked[1].value_div;
    let margin = round_4dp((best_val - second_val).max(0.0));

    for (pos, opt) in ranked.iter_mut().enumerate() {
        opt.rank = pos + 1;
        opt.delta_vs_second_div = if pos == 0 {
            margin
        } else {
            -((best_val - opt.value_div).max(0.0) * 10_000.0).round() * 0.0001
        };
    }

    let echoes_cost_div = round_4dp(
        ctx.prices
            .price_div("Omen of Abyssal Echoes")
            .unwrap_or(0.0),
    );
    // Recommend Omen of Abyssal Echoes reroll when all 3 unveil options are weak (adding less
    // than 25% of the Echoes cost over the unfinished base value) on a high-value base worth
    // at least 1.5x the Echoes cost.
    let best_lift = (best_val - base_value_div).max(0.0);
    let recommend_echoes_reroll = echoes_cost_div > 0.0
        && base_value_div >= echoes_cost_div * 1.5
        && best_lift < echoes_cost_div * 0.25;

    let best_pick_num = ranked[0].index + 1;
    let verdict_banner = if recommend_echoes_reroll {
        format!(
            "REROLL w/ Abyssal Echoes ({echoes_cost_div:.2}d) — all 3 options weak (best #{best_pick_num}: {best_val:.2}d vs {base_value_div:.2}d base)"
        )
    } else {
        format!(
            "PICK #{best_pick_num} ({best_val:.2}d, +{margin:.2}d over #2)"
        )
    };

    Ok(V3UnveilReport {
        item_name: if parsed_base.name.trim().is_empty() {
            parsed_base.base_type.clone()
        } else {
            parsed_base.name.clone()
        },
        base_type: parsed_base.base_type,
        slot_key: parsed_base.slot_key,
        best_index: ranked[0].index,
        best_value_div: best_val,
        margin_over_second_div: margin,
        base_value_div,
        echoes_cost_div,
        recommend_echoes_reroll,
        verdict_banner,
        options: ranked,
        elapsed_ms: t0.elapsed().as_millis() as u64,
    })
}
