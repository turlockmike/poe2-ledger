//! Well of Souls & Reforging Bench 3-Way Unveil Picker (`craft_advisor::unveil`).
//!
//! Synthesizes each of the 2–3 unveiled candidate options directly onto the stripped item
//! (preserving side, Forgemark/Fractured vs Desecrated tags, Catalyst quality scaling, and
//! Q20/Iron Rune projection), evaluates all options + base + exact `poe2db_1_0.json` pool
//! `Echoes Reroll` expectation + fast Depth-1 post-unveil continuation lookahead (`sell_div` vs
//! `continuation_ev_div`) purely in-process via [`LocalFactorModel`], and ranks picks 1/2/3.
//!
//! `#![forbid(unsafe_code)]`.

#![forbid(unsafe_code)]

use crate::craft_advisor::eval::{
    CollectedOutcomes, MAX_CONTINUATION_OUTCOMES, price_outcome_texts_with_loaded_model_and_cpd,
    prune_dominated_candidates, score_candidates_with_batch_prices,
};
use crate::craft_advisor::moves::{
    CandidateMove, MoveGenMode, generate_candidate_moves_with_mode,
};
use crate::craft_advisor::pool_eval::{enter_scoped_pool_cache, evaluate_normal_pool_move};
use crate::craft_advisor::synth::{
    mod_text_matches_catalyst_with_db, remove_mod_and_add_with_side,
};
use crate::history::hash_item_text;
use crate::local_model::{
    LocalFactorModel, ModelOverridesFile, load_local_factor_model_cached_arc,
    load_model_overrides_cached_arc,
};
use crate::poe2price::{
    normalize_ctrl_alt_c_for_poe2price, project_unfinished_defences_for_poe2price,
};
use crate::v3_pricer::{V3PriceSource, V3PriceVerdict};
use anyhow::{Result, anyhow};
use poe2_craft_solver::{
    Poe2Db, SolverPrices, WELL_CHOICES, infer_plain_mod_side, normalize_ocr_mod_display,
    parse_poe2_item, state_from_parsed, strip_veiled_placeholder_detailed,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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
    /// True when OCR detected the Reforging Bench modal (Forgemark / Bloodmark reveal).
    /// Even when `false`, a Forgemark/Bloodmark placeholder in the item text also activates
    /// Forgemark reveal mode automatically via [`strip_veiled_placeholder_detailed`].
    pub is_reforging_bench: bool,
}

/// One ranked Well of Souls / Reforging Bench unveil choice.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct V3UnveilOption {
    /// Original 0-based index (`0`, `1`, or `2`) in the input `options` array.
    pub index: usize,
    /// 1-based rank (`1` = best pick).
    pub rank: usize,
    pub option_text: String,
    /// Effective value used for ranking (`sell_div.max(continuation_ev_div)`).
    pub value_div: f64,
    /// Direct sell-as-is value after unveiling this option (Divines).
    #[serde(default)]
    pub sell_div: f64,
    /// Post-unveil optimal continuation EV (`>= sell_div`) when a fast follow-up craft lifts
    /// EV above selling immediately (Divines; equals `sell_div` when STOP is best).
    #[serde(default)]
    pub continuation_ev_div: f64,
    /// Optional short name of the optimal post-unveil follow-up craft (e.g. `"Essence of Horror"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_move: Option<String>,
    /// For `#1`: positive edge over `#2`. For `#2`/`#3`: negative delta vs `#1`.
    pub delta_vs_second_div: f64,
    pub synthesized_text: String,
}

/// Ranked 3-way Well of Souls / Reforging Bench unveil recommendation.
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
    /// Expected value (Divines) of a fresh 3-option Well of Souls draw from `poe2db_1_0.json`
    /// (`0.0` for Reforging Bench Forgemark/Bloodmark reveals or when `poe2db` is unavailable).
    #[serde(default)]
    pub reroll_ev_div: f64,
    /// True when unveiling a Forgemark or Bloodmark at the Reforging Bench (locks as Fractured;
    /// `Omen of Abyssal Echoes` is strictly illegal).
    #[serde(default)]
    pub is_forgemark_reveal: bool,
    /// Detected unveiled modifier side (`"prefix"` or `"suffix"`, empty if unknown).
    #[serde(default)]
    pub unveil_side: String,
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

fn project_candidate_defences(unprojected: String, pdb: &Poe2Db) -> (String, String) {
    let projected = if let Ok(re_parsed) = parse_poe2_item(&unprojected, pdb)
        && let Some(proj) = project_unfinished_defences_for_poe2price(&unprojected, &re_parsed)
    {
        proj
    } else {
        unprojected.clone()
    };
    (unprojected, projected)
}

/// Scale ONLY a newly unveiled/rolled modifier by an existing jewellery Catalyst quality (`Q%`),
/// consulting `poe2db_1_0.json` catalyst tags first. Existing `Ctrl+Alt+C` modifiers are already
/// scaled once by `remove_mod_and_add_with_side` via `m.effective_quality_pct()`, so scaling only
/// the newly added modifier avoids destructive whole-item unscale/rescale round-trips.
fn maybe_scale_new_unveil_mod(
    option_text: &str,
    slot_key: &str,
    side: Option<&str>,
    is_desecrated: bool,
    base_quality: u8,
    cat_kind: Option<&str>,
    pdb: &Poe2Db,
) -> String {
    let trimmed = option_text.trim();
    if base_quality == 0 {
        return trimmed.to_string();
    }
    let Some(kind) = cat_kind else {
        return trimmed.to_string();
    };
    if mod_text_matches_catalyst_with_db(
        slot_key,
        side.unwrap_or(""),
        trimmed,
        is_desecrated,
        kind,
        pdb,
    ) {
        poe2_craft_solver::scale_mod_text_by_quality_pct(trimmed, i32::from(base_quality))
    } else {
        trimmed.to_string()
    }
}

fn synthesize_unveil_candidate(
    stripped_text: &str,
    parsed_base: &poe2_craft_solver::ParsedItem,
    option_text: &str,
    side: Option<&str>,
    is_forgemark: bool,
    pdb: &Poe2Db,
    cat_kind: Option<&str>,
) -> (String, String) {
    let scaled_opt = maybe_scale_new_unveil_mod(
        option_text,
        &parsed_base.slot_key,
        side,
        !is_forgemark,
        parsed_base.quality,
        cat_kind,
        pdb,
    );
    let added = remove_mod_and_add_with_side(
        stripped_text,
        parsed_base,
        None,
        Some(&scaled_opt),
        side,
        false,
        is_forgemark,
        !is_forgemark,
    );
    project_candidate_defences(added, pdb)
}

fn infer_unveil_side(
    stripped_side: Option<&'static str>,
    parsed_base: &poe2_craft_solver::ParsedItem,
    real_opts: &[(usize, String)],
    is_forgemark: bool,
    pdb: &Poe2Db,
) -> Option<&'static str> {
    if let Some(s) = stripped_side {
        return Some(s);
    }
    if !pdb.is_empty() {
        let mut p_votes = 0usize;
        let mut s_votes = 0usize;
        for (_, opt) in real_opts {
            let joined = opt.replace('\n', " + ");
            let (pf, _, _) = pdb.lookup_mod_meta_with_tier(
                &parsed_base.slot_key,
                "prefix",
                "",
                &joined,
                !is_forgemark,
            );
            let (sf, _, _) = pdb.lookup_mod_meta_with_tier(
                &parsed_base.slot_key,
                "suffix",
                "",
                &joined,
                !is_forgemark,
            );
            let p_hit = !pf.is_empty();
            let s_hit = !sf.is_empty();
            if p_hit && !s_hit {
                p_votes += 1;
            } else if s_hit && !p_hit {
                s_votes += 1;
            }
        }
        if p_votes > s_votes {
            return Some("prefix");
        }
        if s_votes > p_votes {
            return Some("suffix");
        }
    }
    let (st, meta) = state_from_parsed(parsed_base);
    let (max_p, max_s) = st.max_ps_for(&meta);
    let p_count = parsed_base
        .mods
        .iter()
        .filter(|m| m.side.eq_ignore_ascii_case("prefix"))
        .count() as u8;
    let s_count = parsed_base
        .mods
        .iter()
        .filter(|m| m.side.eq_ignore_ascii_case("suffix"))
        .count() as u8;
    let p_open = max_p.saturating_sub(p_count);
    let s_open = max_s.saturating_sub(s_count);
    if p_open > 0 && s_open == 0 {
        return Some("prefix");
    }
    if s_open > 0 && p_open == 0 {
        return Some("suffix");
    }
    let mut p_votes = 0usize;
    let mut s_votes = 0usize;
    for (_, opt) in real_opts {
        let low = opt.replace('\n', " + ").to_ascii_lowercase();
        match infer_plain_mod_side(&low, &parsed_base.slot_key) {
            "prefix" => p_votes += 1,
            "suffix" => s_votes += 1,
            _ => {}
        }
    }
    if p_votes > s_votes {
        Some("prefix")
    } else if s_votes > p_votes {
        Some("suffix")
    } else {
        None
    }
}

/// Fast Depth-1 post-unveil continuation lookahead across `<= 6` candidate unveiled states (the
/// 2–3 offered options plus up to 3 representative `Echoes Reroll` pool outcomes).
///
/// Generates legal `MoveGenMode::Continuation` follow-up moves on each unprojected candidate,
/// deduplicates all unique follow-up outcome texts into ONE single `batch_eval` call, and scores
/// them with the exact same downside-risk hurdle & no-arbitrage rules as `advise_item_v3`.
fn evaluate_post_unveil_continuations<F>(
    states: &[(String, Option<f64>)],
    corrupted: bool,
    ctx: &V3UnveilContext<'_>,
    local_model: &LocalFactorModel,
    overrides: &ModelOverridesFile,
    batch_eval: &mut F,
) -> Vec<(f64, Option<String>)>
where
    F: FnMut(&[&str]) -> Vec<Option<f64>>,
{
    let mut results: Vec<(f64, Option<String>)> = states
        .iter()
        .map(|(_, sell_opt)| (round_4dp(sell_opt.unwrap_or(0.0)), None))
        .collect();
    if corrupted || states.is_empty() {
        return results;
    }

    struct StateCont {
        state_idx: usize,
        sell_div: f64,
        pricing: V3PriceVerdict,
        cands: Vec<CandidateMove>,
    }

    let mut expanded: Vec<StateCont> = Vec::with_capacity(states.len());
    for (state_idx, (unproj_text, sell_opt)) in states.iter().enumerate() {
        let Some(sell_div) = sell_opt.filter(|v| v.is_finite() && *v > 0.0) else {
            continue;
        };
        let Ok(cand_parsed) = parse_poe2_item(unproj_text, ctx.pdb) else {
            continue;
        };
        let child_pricing = V3PriceVerdict {
            fair_div: sell_div,
            fast_div: sell_div * 0.90,
            as_is_ml_div: sell_div,
            projected_ml_div: None,
            source: V3PriceSource::LocalModel,
            ml_estimate: None,
            live_comps: None,
            ..V3PriceVerdict::default()
        };
        let (raw_cands, _) = generate_candidate_moves_with_mode(
            &cand_parsed,
            unproj_text,
            ctx.pdb,
            ctx.prices,
            &child_pricing,
            local_model,
            overrides,
            MoveGenMode::Continuation,
        );
        // Drop `FINISH` (already projected on `sell_div`) and `UNVEIL` moves; keep `STOP` + real crafts.
        let filtered: Vec<CandidateMove> = prune_dominated_candidates(raw_cands)
            .into_iter()
            .filter(|c| {
                !c.badge.eq_ignore_ascii_case("FINISH")
                    && !c.badge.eq_ignore_ascii_case("UNVEIL")
                    && c.move_id != "unveil_required"
                    && c.move_id != "unveil_echoes"
            })
            .collect();
        let has_craft = filtered
            .iter()
            .any(|c| c.move_id != "stop" && !c.badge.eq_ignore_ascii_case("STOP"));
        if has_craft {
            expanded.push(StateCont {
                state_idx,
                sell_div,
                pricing: child_pricing,
                cands: filtered,
            });
        }
    }

    if expanded.is_empty() {
        return results;
    }

    // Collect all unique follow-up outcome texts across all expanded states in ONE batch call.
    let mut unique_texts: Vec<String> = Vec::new();
    let mut hash_to_idx: HashMap<String, usize> = HashMap::new();
    let mut included_per_state: Vec<Vec<bool>> = expanded
        .iter()
        .map(|s| vec![false; s.cands.len()])
        .collect();

    for (s_pos, st) in expanded.iter().enumerate() {
        for (c_idx, cand) in st.cands.iter().enumerate() {
            let mut needed: Vec<(String, String)> = Vec::new();
            for out in &cand.outcomes {
                if out.fixed_value_div.is_some() || out.algebra.is_some() {
                    continue;
                }
                if let Some(ref txt) = out.synthesized_text {
                    let norm = normalize_ctrl_alt_c_for_poe2price(txt);
                    let h = hash_item_text(&norm);
                    if !hash_to_idx.contains_key(&h) && !needed.iter().any(|(nh, _)| nh == &h) {
                        needed.push((h, txt.clone()));
                    }
                }
            }
            if unique_texts.len() + needed.len() <= MAX_CONTINUATION_OUTCOMES {
                for (h, txt) in needed {
                    let idx = unique_texts.len();
                    hash_to_idx.insert(h, idx);
                    unique_texts.push(txt);
                }
                included_per_state[s_pos][c_idx] = true;
            }
        }
    }

    let m2_prices = if unique_texts.is_empty() {
        Vec::new()
    } else {
        let refs: Vec<&str> = unique_texts.iter().map(String::as_str).collect();
        batch_eval(&refs)
    };

    for (s_pos, st) in expanded.iter().enumerate() {
        let collected = CollectedOutcomes {
            unique_texts: unique_texts.clone(),
            hash_to_idx: hash_to_idx.clone(),
            included_candidates: included_per_state[s_pos].clone(),
        };
        let scored = score_candidates_with_batch_prices(
            &st.cands,
            &st.pricing,
            0.05,
            &collected,
            &m2_prices,
        );
        if let Some(top) = scored.first() {
            let is_terminal = top.move_id == "stop"
                || top.move_id == "vendor"
                || top.badge.eq_ignore_ascii_case("STOP")
                || top.badge.eq_ignore_ascii_case("VENDOR")
                || top.badge.eq_ignore_ascii_case("CHECK")
                || top.badge.eq_ignore_ascii_case("FINISH")
                || top.badge.eq_ignore_ascii_case("UNVEIL");
            if !is_terminal
                && top.ev_div.is_finite()
                && top.ev_div > st.sell_div + 0.05
                && top.net_div > 0.05
            {
                results[st.state_idx] = (round_4dp(top.ev_div), Some(top.short_name.clone()));
            }
        }
    }

    results
}

/// Evaluate 2 or 3 real Well of Souls / Reforging Bench unveil options purely via our native
/// [`LocalFactorModel`] (zero external `poe2price` dependency).
pub fn evaluate_well_unveil_options_v3(
    base_item_text: &str,
    options: &[String],
    ctx: &V3UnveilContext<'_>,
) -> Result<V3UnveilReport> {
    let local_model = load_local_factor_model_cached_arc(ctx.league_dir, ctx.league);
    let overrides = load_model_overrides_cached_arc(ctx.league_dir);
    evaluate_well_unveil_options_v3_with_evaluator(base_item_text, options, ctx, |texts| {
        price_outcome_texts_with_loaded_model_and_cpd(
            texts,
            &local_model,
            &overrides,
            ctx.prices.effective_epd(), ctx.prices.effective_cpd(),
            ctx.pdb,
        )
    })
}

/// Evaluate 3 Well of Souls / Reforging Bench unveil options via our native [`LocalFactorModel`].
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
    let _pool_cache_guard = enter_scoped_pool_cache();
    let stripped_info = strip_veiled_placeholder_detailed(base_item_text);
    let is_forgemark_reveal = stripped_info.is_forgemark || ctx.is_reforging_bench;
    let parsed_base = parse_poe2_item(&stripped_info.stripped, ctx.pdb)
        .map_err(|e| anyhow!("Failed to parse unveil base item: {e}"))?;
    let cat_kind = detect_catalyst_kind_from_text(&stripped_info.stripped);

    let real_opts: Vec<(usize, String)> = options
        .iter()
        .enumerate()
        .filter_map(|(idx, s)| {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| (idx, normalize_ocr_mod_display(trimmed)))
        })
        .collect();
    if real_opts.is_empty() {
        return Err(anyhow!("No non-empty unveil options provided"));
    }

    let unveil_side_opt = infer_unveil_side(
        stripped_info.side,
        &parsed_base,
        &real_opts,
        is_forgemark_reveal,
        ctx.pdb,
    );

    let synth_pairs: Vec<(String, String)> = real_opts
        .iter()
        .map(|(_, txt)| {
            // Only force `stripped_info.side` when the veiled placeholder explicitly named a side
            // (`Desecrated Prefix` / `Forgemarked Suffix`). For generic `Desecrated Modifier` /
            // `Bloodmarked` placeholders whose choices can span both sides, pass `None` so each
            // option keeps its own true Prefix/Suffix side (e.g. local `+ES` stays Prefix!).
            synthesize_unveil_candidate(
                &stripped_info.stripped,
                &parsed_base,
                txt,
                stripped_info.side,
                is_forgemark_reveal,
                ctx.pdb,
                cat_kind.as_deref(),
            )
        })
        .collect();
    let base_proj = project_unfinished_defences_for_poe2price(&stripped_info.stripped, &parsed_base)
        .unwrap_or_else(|| stripped_info.stripped.clone());

    let mut batch_inputs: Vec<&str> = Vec::with_capacity(synth_pairs.len() + 1);
    for (_, proj) in &synth_pairs {
        batch_inputs.push(proj.as_str());
    }
    batch_inputs.push(base_proj.as_str());
    let vals = batch_eval(&batch_inputs);

    let opt_sell_raw: Vec<Option<f64>> = (0..real_opts.len())
        .map(|i| {
            vals.get(i)
                .copied()
                .flatten()
                .filter(|v| v.is_finite() && *v >= 0.0)
        })
        .collect();
    let priced_count = opt_sell_raw.iter().filter(|v| v.is_some()).count();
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

    let local_model = load_local_factor_model_cached_arc(ctx.league_dir, ctx.league);
    let overrides = load_model_overrides_cached_arc(ctx.league_dir);

    // Exact data-driven `poe2db_1_0.json` pool reroll expectation for Well of Souls ONLY.
    // Forgemark / Bloodmark reveals at the Reforging Bench NEVER allow `Omen of Abyssal Echoes`.
    struct RerollOutcomeItem {
        prob: f64,
        unproj_text: String,
        proj_text: String,
    }
    let mut pool_local_ev_fallback: f64 = 0.0;
    let mut reroll_items: Vec<RerollOutcomeItem> = Vec::new();
    if !is_forgemark_reveal
        && !ctx.pdb.is_empty()
        && let Some(side) = unveil_side_opt
        && let Some(pool_ev) = evaluate_normal_pool_move(
            &parsed_base,
            &stripped_info.stripped,
            side,
            0,
            WELL_CHOICES,
            true,
            None,
            1.0,
            false,
            true,
            "Echoes Reroll",
            ctx.pdb,
            &local_model,
            &overrides,
            base_value_div.max(0.01),
        )
    {
        pool_local_ev_fallback = round_4dp(pool_ev.local_ev_div);
        for out in pool_ev.outcomes {
            if out.prob.is_finite()
                && out.prob > 0.0
                && let Some(raw_txt) = out.synthesized_text
            {
                let (unproj, proj) = if cat_kind.is_some()
                    && parsed_base.quality > 0
                    && let Ok(re_parsed) = parse_poe2_item(&raw_txt, ctx.pdb)
                    && let Some(new_mod) = re_parsed.mods.last()
                    && re_parsed.mods.len() > parsed_base.mods.len()
                {
                    synthesize_unveil_candidate(
                        &stripped_info.stripped,
                        &parsed_base,
                        &new_mod.text,
                        Some(side),
                        false,
                        ctx.pdb,
                        cat_kind.as_deref(),
                    )
                } else {
                    project_candidate_defences(raw_txt, ctx.pdb)
                };
                reroll_items.push(RerollOutcomeItem {
                    prob: out.prob,
                    unproj_text: unproj,
                    proj_text: proj,
                });
            }
        }
    }

    let reroll_sell_raw: Vec<Option<f64>> = if reroll_items.is_empty() {
        Vec::new()
    } else {
        let refs: Vec<&str> = reroll_items.iter().map(|r| r.proj_text.as_str()).collect();
        batch_eval(&refs)
            .into_iter()
            .map(|v| v.filter(|x| x.is_finite() && *x >= 0.0))
            .collect()
    };

    // Fast Depth-1 post-unveil continuation lookahead on the 2–3 offered options AND up to 3
    // representative Well of Souls reroll outcomes (apples-to-apples sell vs continuation EV).
    let mut cont_inputs: Vec<(String, Option<f64>)> =
        Vec::with_capacity(real_opts.len() + reroll_items.len());
    for (pos, (unproj, _)) in synth_pairs.iter().enumerate() {
        cont_inputs.push((unproj.clone(), opt_sell_raw[pos]));
    }
    for (pos, ritem) in reroll_items.iter().enumerate() {
        cont_inputs.push((ritem.unproj_text.clone(), reroll_sell_raw.get(pos).copied().flatten()));
    }
    let cont_results = evaluate_post_unveil_continuations(
        &cont_inputs,
        parsed_base.corrupted,
        ctx,
        &local_model,
        &overrides,
        &mut batch_eval,
    );

    let reroll_ev_div = if is_forgemark_reveal {
        0.0
    } else if !reroll_items.is_empty() {
        let mut w_sum = 0.0_f64;
        let mut p_sum = 0.0_f64;
        let mut all_priced = true;
        for (pos, ritem) in reroll_items.iter().enumerate() {
            if let Some(sell_v) = reroll_sell_raw.get(pos).copied().flatten() {
                let cont_v = cont_results
                    .get(real_opts.len() + pos)
                    .map(|(v, _)| *v)
                    .unwrap_or(sell_v);
                w_sum += ritem.prob * sell_v.max(cont_v);
                p_sum += ritem.prob;
            } else {
                all_priced = false;
                break;
            }
        }
        if all_priced && p_sum > 1e-6 {
            round_4dp(w_sum / p_sum)
        } else {
            pool_local_ev_fallback
        }
    } else {
        pool_local_ev_fallback
    };

    let mut ranked: Vec<(V3UnveilOption, bool)> = real_opts
        .iter()
        .enumerate()
        .map(|(pos, (orig_idx, txt))| {
            let sell_opt = opt_sell_raw[pos];
            let sell_div = round_4dp(sell_opt.unwrap_or(0.0));
            let (cont_raw, cont_move) = cont_results
                .get(pos)
                .cloned()
                .unwrap_or((sell_div, None));
            let continuation_ev_div = round_4dp(cont_raw.max(sell_div));
            let effective_val = round_4dp(sell_div.max(continuation_ev_div));
            (
                V3UnveilOption {
                    index: *orig_idx,
                    rank: 0,
                    option_text: txt.clone(),
                    value_div: effective_val,
                    sell_div,
                    continuation_ev_div,
                    continuation_move: (continuation_ev_div > sell_div + 0.05)
                        .then_some(cont_move)
                        .flatten(),
                    delta_vs_second_div: 0.0,
                    synthesized_text: synth_pairs[pos].1.clone(),
                },
                sell_opt.is_some(),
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

    // PoE2 1.0 verified rule: `Omen of Abyssal Echoes` must be activated BEFORE opening the Well
    // of Souls and is ALWAYS consumed on reveal (marginal cost to click Reroll once viewing the 3
    // options is 0; strictly illegal on Reforging Bench Forgemark/Bloodmark reveals).
    let echoes_cost_div = if is_forgemark_reveal {
        0.0
    } else {
        round_4dp(
            ctx.prices
                .price_div("Omen of Abyssal Echoes")
                .unwrap_or(0.0),
        )
    };
    let recommend_echoes_reroll =
        !is_forgemark_reveal && !any_missing && reroll_ev_div > best_val + 1e-4;

    let best_pick_num = ranked_opts[0].index + 1;
    let verdict_banner = if any_missing {
        format!(
            "CHECK — partial unveil pricing ({priced_count}/{} priced; best priced Box#{best_pick_num}: {best_val:.2}d)",
            real_opts.len()
        )
    } else if recommend_echoes_reroll {
        format!("REROLL w/ Echoes (avg {reroll_ev_div:.2}d > best {best_val:.2}d)")
    } else if !is_forgemark_reveal && reroll_ev_div > 0.0 {
        format!(
            "PICK Box#{best_pick_num} ({best_val:.2}d, +{margin:.2}d) — Beats Reroll (avg {reroll_ev_div:.2}d)"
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
        reroll_ev_div,
        is_forgemark_reveal,
        unveil_side: unveil_side_opt.unwrap_or("").to_string(),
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
