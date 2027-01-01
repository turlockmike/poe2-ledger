//! One Forgemark on the weakest mod, or two stacked on the two weakest ones before a single reveal. Each mark
//! becomes one random mod of the same side (`FORGEMARK_REVEAL`).

use super::finish::eval_one_pending_mark;
use super::prices::{require_price_div, round_4dp};
use super::rules::{
    PendingMarkKind, classify_pending_mark, detect_jewellery_catalyst_plan, has_max_quality_mod,
    is_merged_es_prefix_mod, is_unrevealed_mod, slot_base_forgemark_name, slot_forgemark_name,
    slot_num_label, slot_perfect_forgemark_name,
};
use super::{
    CandidateMove, CandidateOutcome, MoveContext, MoveGenMode, OutcomeAlgebra, format_top_odds_line,
    short_mod_snippet,
};
use crate::craft_advisor::eval::price_outcome_texts_with_loaded_model_and_cpd;
use crate::craft_advisor::pool_eval::{ExactPoolEval, evaluate_bloodmark_pool_move};
use crate::craft_advisor::synth::{
    BREACH_MAX_QUALITY_MOD_TEXT, catalyst_name_for_quality_kind, detect_existing_catalyst_kind,
    fracture_mod_and_reveal_two_forgemarks, remove_mod_and_add_with_side, remove_two_mods_and_add,
    remove_two_mods_and_add_with_flags, set_catalyst_quality_with_db,
};
use poe2_craft_solver::estimates::{FORGEMARK_REVEAL, expected_catalysts_for_quality};
use poe2_craft_solver::state::{
    CAT_ARMOUR, CAT_JEWEL, CAT_JEWELLERY, CAT_WEAPON, SLOT_AMULET, SLOT_BELT, SLOT_RING,
};

/// A mod to mark, and what its reveal can bring.
struct Mark {
    idx: usize,
    factor: f64,
    slot: String,
    snippet: String,
    reveal: ExactPoolEval,
}

impl Mark {
    fn new(ctx: &MoveContext, (idx, factor): (usize, f64)) -> Option<Self> {
        // PoE2 1.0 rule: Jewel modifiers are ilvl 1 (`Raw Bloodstone` has no ilvl 35 floor);
        // Greater Forgemarks on gear enforce min_ilvl 35.
        let min_ilvl = if ctx.category == CAT_JEWEL { 1 } else { 35 };
        Self::with_min_ilvl(ctx, (idx, factor), min_ilvl)
    }

    fn with_min_ilvl(ctx: &MoveContext, (idx, factor): (usize, f64), min_ilvl: u8) -> Option<Self> {
        let target = &ctx.parsed.mods[idx];
        Some(Self {
            idx,
            factor,
            slot: slot_num_label(ctx.parsed, idx),
            snippet: short_mod_snippet(&target.text),
            reveal: ctx.draw_one_min_ilvl(&target.side, min_ilvl, Some((idx, factor)), true, "Reveal")?,
        })
    }

    fn bloodvial(
        ctx: &MoveContext,
        (idx, factor): (usize, f64),
        bloodmark_tag: &str,
    ) -> Option<Self> {
        let target = &ctx.parsed.mods[idx];
        Some(Self {
            idx,
            factor,
            slot: slot_num_label(ctx.parsed, idx),
            snippet: short_mod_snippet(&target.text),
            reveal: evaluate_bloodmark_pool_move(
                ctx.parsed,
                ctx.item_text,
                &target.side,
                bloodmark_tag,
                idx,
                factor,
                "Reveal",
                ctx.pdb,
                ctx.model,
                ctx.overrides,
                ctx.root_div,
            )?,
        })
    }

    /// Exact `(top_prob, mid_prob, miss_prob)` partition from the single-mark `ExactPoolEval`,
    /// ensuring stacked 2x reveals NEVER inflate the `Top` jackpot exemplar across `Mid` mass.
    fn bucket_probs(&self) -> (f64, f64, f64) {
        let top = self.reveal.top_prob.clamp(0.0, 1.0);
        let mid = self.reveal.mid_prob.clamp(0.0, (1.0 - top).max(0.0));
        let miss = (1.0 - top - mid).max(0.0);
        (top, mid, miss)
    }

    fn top_mod(&self) -> Option<&str> {
        self.reveal
            .top_mod_text
            .as_deref()
            .or_else(|| self.reveal.top_mod_odds.first().map(|o| o.mod_text.as_str()))
            .filter(|t| !t.is_empty())
    }

    fn mid_mod(&self) -> &str {
        self.reveal
            .mid_mod_text
            .as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| self.missed_mod())
    }

    /// The full, untruncated text of the representative miss modifier (never a 42-char truncated label).
    fn missed_mod(&self) -> &str {
        self.reveal.miss_mod_text.as_deref().unwrap_or("")
    }
}

fn slot_bloodvials(ctx: &MoveContext) -> Vec<(&'static str, &'static str)> {
    // Derived strictly from PoE2 1.0.1 ConquerorsCurrencyTypes.datc64 + poe2db_1_0.json tags.
    let Some(slot_db) = ctx.pdb.slot_db(&ctx.parsed.slot_key) else {
        return Vec::new();
    };
    if slot_db.bloodmark.is_empty() {
        return Vec::new();
    }
    let has_tag = |tag: &str| {
        slot_db
            .bloodmark
            .iter()
            .any(|b| b.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)))
    };
    let mut out: Vec<(&'static str, &'static str)> = Vec::new();
    match ctx.category {
        CAT_ARMOUR => out.push(("Bloodvial of Eldra", "conquerors_ezomyte_mod")),
        CAT_JEWELLERY => {
            if ctx.slot_id == SLOT_BELT {
                out.push(("Bloodvial of Sevira", "conquerors_vampire_mod"));
            } else {
                if has_tag("conquerors_maraketh_mod") {
                    out.push(("Bloodvial of Rithva", "conquerors_maraketh_mod"));
                }
                if has_tag("conquerors_vampire_mod") {
                    out.push(("Bloodvial of Sevira", "conquerors_vampire_mod"));
                }
            }
        }
        CAT_WEAPON => {
            if !ctx.parsed.slot_key.eq_ignore_ascii_case("Claw") {
                out.push(("Bloodvial of Komaki", "conquerors_karui_mod"));
            }
        }
        CAT_JEWEL => out.push(("Bloodstone of Sevira", "conquerors_vampire_jewel_mod")),
        _ => {}
    }
    out
}

/// Score a candidate [`Mark`]'s concrete synthesized outcomes directly with the loaded
/// `LocalFactorModel` (skipping cleanly to `mark.reveal.local_ev_div` when the slot has no
/// learned model yet), so Forgemark/Bloodvial target selection ranks removable modifiers by
/// exact counterfactual post-reveal expected value rather than a crude first-match heuristic.
fn score_mark_ev_div(ctx: &MoveContext, mark: &Mark) -> f64 {
    if ctx.model.slots.contains_key(&ctx.parsed.slot_key) {
        let synth_texts: Vec<(f64, &str)> = mark
            .reveal
            .outcomes
            .iter()
            .filter_map(|o| {
                if o.fixed_value_div.is_some() || o.prob <= 0.0 {
                    return None;
                }
                o.synthesized_text.as_deref().map(|t| (o.prob, t))
            })
            .collect();
        if synth_texts.len() == mark.reveal.outcomes.len() && !synth_texts.is_empty() {
            let refs: Vec<&str> = synth_texts.iter().map(|&(_, t)| t).collect();
            let priced = price_outcome_texts_with_loaded_model_and_cpd(
                &refs,
                ctx.model,
                ctx.overrides,
                ctx.prices.effective_epd(), ctx.prices.effective_cpd(),
                ctx.pdb,
            );
            let mut prob_sum = 0.0_f64;
            let mut ev_sum = 0.0_f64;
            let mut all_ok = true;
            for ((p, _), v_opt) in synth_texts.iter().zip(priced) {
                match v_opt {
                    Some(v) if v.is_finite() && v >= 0.0 => {
                        prob_sum += *p;
                        ev_sum += *p * v;
                    }
                    _ => {
                        all_ok = false;
                        break;
                    }
                }
            }
            if all_ok && prob_sum > 1e-9 {
                return ev_sum / prob_sum;
            }
        }
    }
    mark.reveal.local_ev_div
}

/// Direct learned additive curve multiplier for `parsed.mods[idx]` (product across hybrid parts,
/// neutral `1.0` when unseen). Used as a secondary tie-breaker when Stage A / GBDT LOO factors
/// are flat at `1.000` on a low-value item while the slot's additive curve still distinguishes a
/// real positive-lift mod (e.g. `20% Cast Speed`) from dead filler (`reduced Attribute Requirements`).
fn learned_curve_mult_for_idx(ctx: &MoveContext, idx: usize) -> f64 {
    let Some(m) = ctx.parsed.mods.get(idx) else {
        return 1.0;
    };
    let mut prod = 1.0_f64;
    for part in m.text.split(" + ") {
        let (mk, roll) = crate::local_model::normalize_mod_key_and_roll(part);
        if mk.is_empty() {
            continue;
        }
        if let Some(mult) =
            ctx.model
                .lookup_learned_mod_mult(ctx.overrides, &ctx.parsed.slot_key, &mk, roll)
        {
            prod *= mult;
        }
    }
    prod.clamp(0.5, 25.0)
}

/// Compare two candidate [`Mark`]s targeting different removable modifiers: prefer strictly higher
/// counterfactual post-reveal EV (`> 2%` relative separation), breaking near-ties by overwriting
/// the lowest-value modifier FIRST (lower learned `factor`, then lower additive curve multiplier,
/// then higher exact post-reveal EV) BEFORE falling back to raw tier number (`T4 > T2`) and `ilvl`.
fn pick_best_mark(ctx: &MoveContext, mode: MoveGenMode, cands: Vec<Mark>) -> Option<Mark> {
    if cands.len() <= 1 {
        return cands.into_iter().next();
    }
    let mods = &ctx.parsed.mods;
    let mut scored: Vec<(Mark, f64, f64)> = cands
        .into_iter()
        .map(|m| {
            let ev = if mode == MoveGenMode::Full {
                score_mark_ev_div(ctx, &m)
            } else {
                m.reveal.local_ev_div
            };
            let curve_mult = learned_curve_mult_for_idx(ctx, m.idx);
            (m, ev, curve_mult)
        })
        .collect();
    scored.sort_by(|(ma, eva, ca), (mb, evb, cb)| {
        let scale = eva.max(*evb).max(1e-6);
        let rel_diff = (*eva - *evb).abs() / scale;
        if rel_diff > 0.02 {
            return evb.total_cmp(eva);
        }
        // Near-tie in EV (`<= 2%`): prefer replacing the mod with strictly lower positive learned
        // value (`factor.max(1.0)` then additive curve lift `curve_mult.max(1.0)`) BEFORE falling
        // back to raw tier number (`T7 > T2`). Clamping sub-1.0 residuals to `1.0` ensures noisy
        // sub-1.0 factors (e.g. `T2 Res 0.82` vs `T7 Light Radius 0.88`) still break by tier,
        // while a T1/T2 dead filler (`1.00x`) is always overwritten ahead of a T3 positive-lift mod
        // (e.g. `20% Cast Speed`, `1.009x`).
        let lift_a = ma.factor.max(1.0);
        let lift_b = mb.factor.max(1.0);
        if (lift_a - lift_b).abs() > 1e-4 {
            return lift_a.total_cmp(&lift_b);
        }
        let clift_a = ca.max(1.0);
        let clift_b = cb.max(1.0);
        if (clift_a - clift_b).abs() > 1e-4 {
            return clift_a.total_cmp(&clift_b);
        }
        if (*eva - *evb).abs() > 1e-6 {
            return evb.total_cmp(eva);
        }
        mods[mb.idx]
            .tier
            .cmp(&mods[ma.idx].tier)
            .then_with(|| mods[ma.idx].ilvl.cmp(&mods[mb.idx].ilvl))
            .then_with(|| ma.factor.total_cmp(&mb.factor))
            .then_with(|| evb.total_cmp(eva))
    });
    scored.into_iter().next().map(|(m, _, _)| m)
}

/// Evaluate ALL eligible removable targets for Bloodvial `bv_tag` (`weak` targets first, falling
/// back to all unfractured revealed suffixes when `weak` has no eligible suffix) and return the
/// target maximizing exact post-reveal expected value.
fn best_bloodvial_mark(
    ctx: &MoveContext,
    mode: MoveGenMode,
    weak: &[(usize, f64)],
    bv_tag: &str,
) -> Option<Mark> {
    let weak_cands: Vec<Mark> = weak
        .iter()
        .copied()
        .filter_map(|target| Mark::bloodvial(ctx, target, bv_tag))
        .collect();
    if !weak_cands.is_empty() {
        return pick_best_mark(ctx, mode, weak_cands);
    }
    let mods = &ctx.parsed.mods;
    let mut non_crafted: Vec<Mark> = Vec::new();
    let mut crafted: Vec<Mark> = Vec::new();
    for i in 0..mods.len() {
        if mods[i].side.eq_ignore_ascii_case("suffix")
            && !mods[i].fractured
            && !is_unrevealed_mod(&mods[i])
            && let Some(m) = Mark::bloodvial(ctx, (i, ctx.mod_factor(i)), bv_tag)
        {
            if mods[i].crafted {
                crafted.push(m);
            } else {
                non_crafted.push(m);
            }
        }
    }
    let fallback = if !non_crafted.is_empty() {
        non_crafted
    } else {
        crafted
    };
    pick_best_mark(ctx, mode, fallback)
}

pub(super) fn one_or_two_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
    warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let parsed = ctx.parsed;
    let is_fractured = parsed.fractured_item || parsed.mods.iter().any(|m| m.fractured);
    if is_fractured || parsed.mods.is_empty() {
        return Vec::new();
    }
    let (weak, has_keeper) = weak_mods(ctx);
    let mut moves: Vec<CandidateMove> = Vec::new();

    let pending_marks: Vec<(usize, PendingMarkKind)> = parsed
        .mods
        .iter()
        .enumerate()
        .filter_map(|(i, m)| classify_pending_mark(m, ctx.category).map(|k| (i, k)))
        .collect();
    if pending_marks.len() >= 2 {
        return Vec::new();
    }

    let currency = slot_forgemark_name(ctx.slot_id, ctx.prices);
    let greater_eligible = ctx.category == CAT_JEWEL || parsed.ilvl >= 35;
    let unit_div = if greater_eligible {
        if !weak.is_empty()
            && has_keeper
            && ctx.is_rare
            && (ctx.category == CAT_JEWEL || parsed.ilvl >= 65)
        {
            require_price_div(ctx.prices, currency, warnings)
        } else {
            ctx.prices.price_div(currency)
        }
    } else {
        None
    };

    // PoE2 1.0 simultaneous single-Reveal law: when the item already holds 1 pending unrevealed
    // Forgemark or Bloodmark, stacking a 2nd Forgemark (or Bloodvial if the existing mark is not
    // already a Bloodmark) onto a distinct revealed non-fractured mod MUST evaluate the joint
    // simultaneous 2-mark fractured reveal — NEVER a sequential reveal that leaves the existing
    // pending mark unrevealed!
    if let &[(pending_idx, pending_kind)] = pending_marks.as_slice() {
        let Some(existing_eval) = eval_one_pending_mark(ctx, pending_idx, pending_kind) else {
            return Vec::new();
        };
        let existing_mark = Mark {
            idx: pending_idx,
            factor: 1.0,
            slot: slot_num_label(parsed, pending_idx),
            snippet: short_mod_snippet(&parsed.mods[pending_idx].text),
            reveal: existing_eval,
        };
        let existing_label = match pending_kind {
            PendingMarkKind::Bloodmark { label, .. } => label,
            PendingMarkKind::Forgemark { .. } => "Forgemark",
        };
        if let Some(&weakest) = weak.first().filter(|_| has_keeper) {
            if ctx.category != CAT_JEWEL
                && parsed.ilvl <= 64
                && let Some(base_name) = slot_base_forgemark_name(ctx.slot_id, ctx.prices)
                && let Some(base_div) = ctx.prices.price_div(base_name)
                && let Some(base_mark) = Mark::with_min_ilvl(ctx, weakest, 1)
                && let Some(mv) = stack_onto_pending_mark(
                    ctx,
                    "forgemark_base_1x",
                    "HIDE",
                    base_name,
                    base_div,
                    &existing_mark,
                    existing_label,
                    &base_mark,
                )
            {
                moves.push(mv);
            }
            if let Some(unit_div) = unit_div
                && let Some(first) = Mark::new(ctx, weakest)
                && let Some(mv) = stack_onto_pending_mark(
                    ctx,
                    "forgemark_1x",
                    "HIDE",
                    currency,
                    unit_div,
                    &existing_mark,
                    existing_label,
                    &first,
                )
            {
                moves.push(mv);
            }
            if mode == MoveGenMode::Full
                && parsed.ilvl >= 50
                && let Some(perf_name) = slot_perfect_forgemark_name(ctx.slot_id, ctx.prices)
                && let Some(perf_div) = ctx.prices.price_div(perf_name)
                && let Some(perf_mark) = Mark::with_min_ilvl(ctx, weakest, 50)
                && let Some(mv) = stack_onto_pending_mark(
                    ctx,
                    "forgemark_perfect_1x",
                    "HIDE",
                    perf_name,
                    perf_div,
                    &existing_mark,
                    existing_label,
                    &perf_mark,
                )
            {
                moves.push(mv);
            }
        }
        // PoE2 1.0.1 enforces max 1 Bloodmark per item: allow stacking a Bloodvial onto a pending
        // ordinary Forgemark, never onto an existing pending Bloodmark.
        if ctx.is_rare
            && (ctx.category == CAT_JEWEL || parsed.ilvl >= 65)
            && !matches!(pending_kind, PendingMarkKind::Bloodmark { .. })
        {
            let bloodvials = slot_bloodvials(ctx);
            let multi_vial = bloodvials.len() > 1;
            for &(bv_name, bv_tag) in &bloodvials {
                let Some(bv_div) = ctx.prices.price_div(bv_name) else {
                    continue;
                };
                let Some(bv_mark) = best_bloodvial_mark(ctx, mode, &weak, bv_tag) else {
                    continue;
                };
                let move_id = if multi_vial {
                    match bv_tag {
                        "conquerors_maraketh_mod" => "bloodvial_rithva_1x",
                        "conquerors_vampire_mod" => "bloodvial_sevira_1x",
                        _ => "bloodvial_1x",
                    }
                } else {
                    "bloodvial_1x"
                };
                if let Some(mv) = stack_onto_pending_mark(
                    ctx,
                    move_id,
                    "BLOOD",
                    bv_name,
                    bv_div,
                    &existing_mark,
                    existing_label,
                    &bv_mark,
                ) {
                    moves.push(mv);
                }
            }
        }
        return moves;
    }

    let mut cached_first: Option<Mark> = None;
    if let Some(&weakest) = weak.first().filter(|_| has_keeper) {
        // 1. Base Forgemarks (`Scarlet Hide` / `Vermilion Gold` / `Crimson Iron`): strictly `ilvl <= 64`,
        //    `min_ilvl = 1`, non-Jewel, single-target `1x`.
        if ctx.category != CAT_JEWEL
            && parsed.ilvl <= 64
            && let Some(base_name) = slot_base_forgemark_name(ctx.slot_id, ctx.prices)
            && let Some(base_div) = ctx.prices.price_div(base_name)
            && let Some(base_mark) = Mark::with_min_ilvl(ctx, weakest, 1)
        {
            let mut mv = one_mark(base_name, base_div, base_mark);
            mv.move_id = "forgemark_base_1x".to_string();
            moves.push(mv);
        }

        // 2. Greater Forgemarks (`Incurable Hide` / `Auric Gold` / `Sanguine Iron` / `Raw Bloodstone`):
        //    `ilvl >= 35` or Jewel (`min_ilvl = 1` on Jewel, `35` on gear).
        if let Some(unit_div) = unit_div
            && let Some(first) = Mark::new(ctx, weakest)
        {
            if !ctx.is_rare {
                moves.push(one_mark(currency, unit_div, first));
            } else {
                moves.push(one_mark(
                    currency,
                    unit_div,
                    Mark {
                        idx: first.idx,
                        factor: first.factor,
                        slot: first.slot.clone(),
                        snippet: first.snippet.clone(),
                        reveal: first.reveal.clone(),
                    },
                ));

                // `2x` ordinary Forgemark, same-side `2x`, and `Hide Fracture Tech` are `Full`-only
                // so Depth-2 Continuation stays fast (`p95 <= 100ms`) and reserves grandchild budget
                // for `1x Forgemark`, `Bloodvial`, and `Forgemark + Bloodvial` stacks.
                if mode == MoveGenMode::Full {
                    let primary_pair = weak.get(1).map(|&(idx1, _)| (weakest.0, idx1));
                    let second = weak.get(1).and_then(|&target| Mark::new(ctx, target));
                    let two = second.and_then(|second| two_marks(ctx, currency, unit_div, &first, &second));
                    moves.extend(two);

                    // Also emit same-side `2x` Forgemark (`forgemark_2x_p` / `forgemark_2x_s`) whenever
                    // `weak` has >= 2 weak mods on one side that weren't already paired as `(weak[0], weak[1])`,
                    // so Bellman Continuation naturally discovers same-side Double-Fracture setup!
                    for &(side_key, side_letter, move_id) in &[
                        ("prefix", "P", "forgemark_2x_p"),
                        ("suffix", "S", "forgemark_2x_s"),
                    ] {
                        let mut same_iter = weak
                            .iter()
                            .copied()
                            .filter(|&(i, _)| parsed.mods[i].side.eq_ignore_ascii_case(side_key));
                        let (Some(t0), Some(t1)) = (same_iter.next(), same_iter.next()) else {
                            continue;
                        };
                        if primary_pair.is_some_and(|(p0, p1)| {
                            (p0 == t0.0 && p1 == t1.0) || (p0 == t1.0 && p1 == t0.0)
                        }) {
                            continue;
                        }
                        if let (Some(ma), Some(mb)) = (Mark::new(ctx, t0), Mark::new(ctx, t1))
                            && let Some(mut mv) = two_marks(ctx, currency, unit_div, &ma, &mb)
                        {
                            mv.move_id = move_id.to_string();
                            mv.short_name = format!("2x {currency} ({side_letter})");
                            moves.push(mv);
                        }
                    }

                    // "Hide Fracture Tech" / "Nobel Prize Tech" (PoE2 1.0): unrevealed Forgemark veils are
                    // NOT fractured yet, so on an unfractured Rare non-Jewel with >= 4 fracturable mods
                    // you can stack 2x Greater Forgemarks on a same-side weak pair WITHOUT revealing, then
                    // apply `Fracturing Orb` (1/N uniform across all N mods): hitting a non-veiled keeper
                    // + clicking Reveal locks all 3 mods as Fractured simultaneously!
                    if !ctx.has_veiled
                        && ctx.category != CAT_JEWEL
                        && parsed.ilvl >= 35
                        && let Some(frac_div) = ctx.prices.price_div("Fracturing Orb")
                    {
                        let fracturable: Vec<usize> = parsed
                            .mods
                            .iter()
                            .enumerate()
                            .filter(|(_, m)| {
                                !m.fractured
                                    && !m.desecrated
                                    && !is_unrevealed_mod(m)
                                    && !poe2_craft_solver::is_mark_of_the_abyssal_lord(&m.text)
                            })
                            .map(|(i, _)| i)
                            .collect();
                        if fracturable.len() >= 4 {
                            for &(side_key, side_letter, move_id) in &[
                                ("prefix", "P", "forgemark_2x_pre_fracture_p"),
                                ("suffix", "S", "forgemark_2x_pre_fracture_s"),
                            ] {
                                let mut same_iter = weak.iter().copied().filter(|&(i, _)| {
                                    fracturable.contains(&i)
                                        && parsed.mods[i].side.eq_ignore_ascii_case(side_key)
                                });
                                let (Some(t0), Some(t1)) = (same_iter.next(), same_iter.next()) else {
                                    continue;
                                };
                                let has_other_keeper = fracturable.iter().copied().any(|i| {
                                    i != t0.0
                                        && i != t1.0
                                        && (parsed.mods[i].tier == 1 || ctx.mod_factor(i) >= 1.25)
                                });
                                if !has_other_keeper {
                                    continue;
                                }
                                if let (Some(ma), Some(mb)) = (Mark::new(ctx, t0), Mark::new(ctx, t1))
                                    && let Some(mv) = two_marks_pre_fracture(
                                        ctx,
                                        currency,
                                        unit_div,
                                        frac_div,
                                        side_key,
                                        side_letter,
                                        move_id,
                                        &fracturable,
                                        &ma,
                                        &mb,
                                    )
                                {
                                    moves.push(mv);
                                }
                            }
                        }
                    }
                }
                cached_first = Some(first);
            }
        }

        // 3. Perfect Forgemark (`min_ilvl 50`: Undying Hide / Eternal Gold / Sovereign Iron),
        //    `Full` mode only, `ilvl >= 50` (works on both Rare and Magic items!).
        if mode == MoveGenMode::Full
            && parsed.ilvl >= 50
            && let Some(perf_name) = slot_perfect_forgemark_name(ctx.slot_id, ctx.prices)
            && let Some(perf_div) = ctx.prices.price_div(perf_name)
            && let Some(perf_mark) = Mark::with_min_ilvl(ctx, weakest, 50)
        {
            let mut mv = one_mark(perf_name, perf_div, perf_mark);
            mv.move_id = "forgemark_perfect_1x".to_string();
            moves.push(mv);
        }
    }

    // Magic items only receive single-target `1x` Forgemarks (no Bloodvials or 2x stacking).
    // PoE2 1.0.1 enforces at most 1 Bloodmark per item: if a pending Bloodmark is already present,
    // allow ordinary Forgemark stacking above but block emitting a 2nd Bloodvial.
    // On clean Rare `ilvl >= 65` (or Jewel) items, evaluate Bloodvials + `Forgemark + Bloodvial` in
    // BOTH `Full` and `Continuation` modes so Bellman Policy Iteration naturally discovers
    // `Open-Slot Exalt -> Stack Forgemark + Bloodvial` on every slot!
    if !ctx.is_rare
        || (ctx.category != CAT_JEWEL && parsed.ilvl < 65)
        || super::rules::has_pending_bloodmark(parsed, ctx.category)
    {
        return moves;
    }

    // 4. Data-driven Bloodvial candidates (`poe2db_1_0.json` bloodmark table, Rare-only `ilvl >= 65`
    //    or Jewel). Evaluates EVERY eligible Bloodvial independently and evaluates ALL candidate
    //    removable targets via `best_bloodvial_mark` (counterfactual post-reveal EV).
    let bloodvials = slot_bloodvials(ctx);
    let mut best_blood_for_combo: Option<(&'static str, f64, Mark, f64)> = None;
    let mut blood_moves: Vec<CandidateMove> = Vec::new();
    let multi_vial = bloodvials.len() > 1;

    for &(bv_name, bv_tag) in &bloodvials {
        let Some(bv_div) = ctx.prices.price_div(bv_name) else {
            continue;
        };
        let Some(bv_mark) = best_bloodvial_mark(ctx, mode, &weak, bv_tag) else {
            continue;
        };
        let move_id = if multi_vial {
            match bv_tag {
                "conquerors_maraketh_mod" => "bloodvial_rithva_1x".to_string(),
                "conquerors_vampire_mod" => "bloodvial_sevira_1x".to_string(),
                _ => "bloodvial_1x".to_string(),
            }
        } else {
            "bloodvial_1x".to_string()
        };
        let net = if multi_vial {
            if mode == MoveGenMode::Full {
                score_mark_ev_div(ctx, &bv_mark) - bv_div
            } else {
                bv_mark.reveal.local_ev_div - bv_div
            }
        } else {
            0.0
        };
        let is_better_combo = best_blood_for_combo
            .as_ref()
            .is_none_or(|(_, _, _, best_net)| net > *best_net);
        if is_better_combo {
            let mut mv = one_mark(bv_name, bv_div, Mark {
                idx: bv_mark.idx,
                factor: bv_mark.factor,
                slot: bv_mark.slot.clone(),
                snippet: bv_mark.snippet.clone(),
                reveal: bv_mark.reveal.clone(),
            });
            mv.move_id = move_id;
            mv.badge = "BLOOD".to_string();
            blood_moves.push(mv);
            best_blood_for_combo = Some((bv_name, bv_div, bv_mark, net));
        } else {
            let mut mv = one_mark(bv_name, bv_div, bv_mark);
            mv.move_id = move_id;
            mv.badge = "BLOOD".to_string();
            blood_moves.push(mv);
        }
    }
    if let Some((bv_name, bv_div, bv_mark, _)) = best_blood_for_combo {
        if let Some(unit_div) = unit_div
            && let Some(other_target) = weak.iter().copied().find(|&(i, _)| i != bv_mark.idx)
        {
            let other_mark_opt = match cached_first {
                Some(ref fm) if fm.idx == other_target.0 => Some(fm),
                _ => None,
            };
            let owned_other = if other_mark_opt.is_none() {
                Mark::new(ctx, other_target)
            } else {
                None
            };
            if let Some(other_mark) = other_mark_opt.or(owned_other.as_ref())
                && let Some(combo) =
                    mixed_two_marks(ctx, currency, unit_div, other_mark, bv_name, bv_div, &bv_mark)
            {
                if mode.is_continuation() {
                    moves.insert(0, combo);
                } else {
                    moves.push(combo);
                }
            }
        }
        // Pure PoE2 1.0.1 Pre-Breach Bloodvial Tech (exact 3-step sibling of `Hide Fracture Tech`):
        // An unrevealed Bloodmark on a weak Suffix is NOT fractured yet, so `Essence of the Breach`
        // (same-side Prefix removal) remains 100% legal with 0% erase risk to the pending Suffix
        // Bloodmark (0 Omen when 3/3 Prefixes full; `Sinistral Crystallisation` when Prefix open),
        // followed by Reveal -> locks BOTH `{ Fractured, Crafted } +20% Max Quality` AND the
        // revealed `{ Fractured }` Bloodmark on the same Ring/Amulet!
        if mode == MoveGenMode::Full
            && !ctx.has_veiled
            && !ctx.is_crafted_full
            && !has_max_quality_mod(parsed)
            && matches!(ctx.slot_id, SLOT_RING | SLOT_AMULET)
            && !ctx.prefixes.unfractured.is_empty()
            && parsed
                .mods
                .get(bv_mark.idx)
                .is_some_and(|m| m.side.eq_ignore_ascii_case("suffix"))
            && let Some(mv) = bloodvial_pre_breach(ctx, bv_name, bv_div, &bv_mark)
        {
            moves.push(mv);
        }
    }
    moves.extend(blood_moves);

    moves
}

/// The mods worth replacing with their value factors, weakest first, and whether any mod is worth keeping.
/// A merged energy shield line can hold two mods, so marking it could lose both; it is never a target.
fn weak_mods(ctx: &MoveContext) -> (Vec<(usize, f64)>, bool) {
    let mods = &ctx.parsed.mods;
    let may_be_two_mods = |i: usize| is_merged_es_prefix_mod(&mods[i], ctx.slot_id);
    let has_protected_es = (0..mods.len()).any(may_be_two_mods);
    let mut ranked: Vec<(usize, f64, f64, bool)> = (0..mods.len())
        .filter(|&i| {
            !mods[i].fractured
                && !mods[i].crafted
                && !is_unrevealed_mod(&mods[i])
                && !may_be_two_mods(i)
        })
        .map(|i| {
            let (f, seen) = ctx.mod_factor_with_seen(i);
            let curve_mult = learned_curve_mult_for_idx(ctx, i);
            (i, f, curve_mult, seen)
        })
        .collect();
    // Rank replaceable mods by lowest positive learned lift FIRST (`factor.max(1.0)`, then
    // learned additive curve multiplier `curve_mult.max(1.0)`), falling back to weaker raw tier
    // (`T7 > T2`) and lower `ilvl` when positive lifts tie (`<= 1e-4`). Clamping sub-1.0 residuals
    // to `1.0` preserves tier ordering across noisy sub-1.0 factors (`T2 Res 0.82` vs `T7 Light
    // Radius 0.88`) while guaranteeing T1/T2 dead filler (`1.00x`) ranks weaker than a T3
    // positive-lift mod (`> 1.00x`).
    ranked.sort_by(|&(a, fa, ca, _), &(b, fb, cb, _)| {
        let lift_a = fa.max(1.0);
        let lift_b = fb.max(1.0);
        if (lift_a - lift_b).abs() > 1e-4 {
            return lift_a.total_cmp(&lift_b);
        }
        let clift_a = ca.max(1.0);
        let clift_b = cb.max(1.0);
        if (clift_a - clift_b).abs() > 1e-4 {
            return clift_a.total_cmp(&clift_b);
        }
        mods[b]
            .tier
            .cmp(&mods[a].tier)
            .then_with(|| fa.total_cmp(&fb))
            .then_with(|| mods[a].ilvl.cmp(&mods[b].ilvl))
    });
    let replaceable = ranked.len();
    // Never treat an *unseen* Tier 1 mod (`!seen`, neutral 1.0 by ignorance) as weak; once learned
    // market data has observed a Tier 1 mod (`seen`), apply the same `<= 1.25` weak-mod ceiling so
    // real observed T1 filler (e.g. `35% reduced Attribute Requirements` or `T1 Light Radius`) is
    // evaluated honestly against the replacement pool.
    ranked.retain(|&(i, f, _, seen)| MoveContext::is_weak_mod_factor(mods[i].tier, f, seen));
    let has_keeper = replaceable > ranked.len() || has_protected_es || mods.iter().any(|m| m.crafted);
    (ranked.into_iter().map(|(i, f, _, _)| (i, f)).collect(), has_keeper)
}

fn one_mark(currency: &str, unit_div: f64, mark: Mark) -> CandidateMove {
    let Mark { slot, snippet, reveal, .. } = mark;
    let mut plan_steps = vec![
        format!("Apply {currency} targeting {slot} ({snippet}) — 0% risk to kept mods"),
        "Click Reveal at Reforging Bench (locks revealed mod as Fractured)".to_string(),
    ];
    plan_steps.extend(format_top_odds_line(&reveal));
    CandidateMove {
        move_id: "forgemark_1x".to_string(),
        short_name: format!("1x {currency}"),
        action_label: format!("{currency} on {slot} ({snippet})"),
        badge: "HIDE".to_string(),
        target_slot: slot,
        target_mod: snippet,
        cost_div: unit_div,
        is_zero_risk: false,
        outcomes: reveal.outcomes,
        plan_steps,
        top_mod_odds: reveal.top_mod_odds,
        ..Default::default()
    }
}

/// Choose a representative `Top` mod for `b` that never duplicates `top_a` on the same side.
fn distinct_top_for_b<'a>(same_side: bool, top_a: &str, b: &'a Mark) -> Option<&'a str> {
    if let Some(tb) = b.top_mod()
        && (!same_side || !tb.eq_ignore_ascii_case(top_a))
    {
        return Some(tb);
    }
    b.reveal
        .top_mod_odds
        .iter()
        .map(|o| o.mod_text.as_str())
        .find(|t| !t.is_empty() && (!same_side || !t.eq_ignore_ascii_case(top_a)))
}

/// Choose a representative `Miss` mod for `b` that never duplicates `miss_a` on the same side.
fn distinct_miss_for_b<'a>(same_side: bool, miss_a: &str, b: &'a Mark) -> &'a str {
    let mb = b.missed_mod();
    if !mb.is_empty() && (!same_side || !mb.eq_ignore_ascii_case(miss_a)) {
        return mb;
    }
    if let Some(alt) = b.reveal.alt_miss_mod_text.as_deref()
        && !alt.is_empty()
        && (!same_side || !alt.eq_ignore_ascii_case(miss_a))
    {
        return alt;
    }
    let mid = b.mid_mod();
    if !mid.is_empty() && (!same_side || !mid.eq_ignore_ascii_case(miss_a)) {
        return mid;
    }
    if let Some(last) = b
        .reveal
        .top_mod_odds
        .iter()
        .rev()
        .map(|o| o.mod_text.as_str())
        .find(|t| !t.is_empty() && (!same_side || !t.eq_ignore_ascii_case(miss_a)))
    {
        return last;
    }
    mb
}

/// "Hide Fracture Tech" (`forgemark_2x_pre_fracture_{p|s}`): apply 2x Greater Forgemarks onto
/// same-side weak mods `(a, b)` WITHOUT revealing, then apply `Fracturing Orb` (`1/N` uniform
/// across `fracturable`):
/// - For each non-veiled mod `k` (`1/N` each): fractures `k` AND clicking Reveal unveils &
///   fractures BOTH Forgemarks simultaneously -> concrete 3-Fractured item text!
/// - Combined `2/N` outcome when `Fracturing Orb` hits either Forgemark veil -> single-fractured
///   miss/salvage item text.
#[allow(clippy::too_many_arguments)]
fn two_marks_pre_fracture(
    ctx: &MoveContext,
    currency: &str,
    unit_div: f64,
    frac_div: f64,
    side_key: &str,
    side_letter: &str,
    move_id: &str,
    fracturable: &[usize],
    a: &Mark,
    b: &Mark,
) -> Option<CandidateMove> {
    let n = fracturable.len();
    if n < 4 {
        return None;
    }
    let rep_a = if !a.missed_mod().is_empty() {
        a.missed_mod()
    } else {
        a.mid_mod()
    };
    let rep_b = distinct_miss_for_b(true, rep_a, b);
    let rep_a_opt = Some(rep_a).filter(|s| !s.is_empty());
    let rep_b_opt = Some(rep_b).filter(|s| !s.is_empty());

    let prob_one = 1.0 / (n as f64);
    let is_keeper = |idx: usize| -> bool {
        let m = &ctx.parsed.mods[idx];
        m.tier == 1 || ctx.mod_factor(idx) >= 1.25
    };

    let mut outcomes: Vec<CandidateOutcome> = Vec::with_capacity(n - 1);
    let mut keeper_cnt = 0usize;
    for &k in fracturable {
        if k == a.idx || k == b.idx {
            continue;
        }
        let hit = is_keeper(k);
        if hit {
            keeper_cnt += 1;
        }
        let k_slot = slot_num_label(ctx.parsed, k);
        let k_snip = short_mod_snippet(&ctx.parsed.mods[k].text);
        let synth_3frac = fracture_mod_and_reveal_two_forgemarks(
            ctx.item_text,
            ctx.parsed,
            k,
            a.idx,
            rep_a_opt,
            b.idx,
            rep_b_opt,
        );
        outcomes.push(CandidateOutcome {
            label: format!(
                "Fracture {k_slot} ({k_snip}) + Reveal {}+{} (3-Frac)",
                a.slot, b.slot
            ),
            prob: prob_one,
            is_hit: hit,
            synthesized_text: Some(synth_3frac),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        });
    }
    if keeper_cnt == 0 {
        return None;
    }

    // Combined 2/N outcome: Fracturing Orb hits one of the two unrevealed Forgemark veils.
    let miss_synth = remove_mod_and_add_with_side(
        ctx.item_text,
        ctx.parsed,
        Some(a.idx),
        rep_a_opt,
        Some(side_key),
        false,
        true,
        false,
    );
    outcomes.push(CandidateOutcome {
        label: format!("Miss: Fracture hits {} or {} Forgemark veil (1-Frac)", a.slot, b.slot),
        prob: 2.0 * prob_one,
        is_hit: false,
        synthesized_text: Some(miss_synth),
        extra_cost_div: 0.0,
        fixed_value_div: None,
        algebra: None,
    });

    let (slot_a, slot_b) = (&a.slot, &b.slot);
    Some(CandidateMove {
        move_id: move_id.to_string(),
        short_name: format!("Hide + Fracture (3-Frac {side_letter})"),
        action_label: format!(
            "2x {currency} ({slot_a}+{slot_b}) + Fracturing Orb BEFORE Reveal -> 3-Fractured ({keeper_cnt}/{n} keeper odds)"
        ),
        badge: "FRACTURE".to_string(),
        target_slot: format!("{slot_a}+{slot_b}"),
        target_mod: format!("{} + {} -> 3-Frac ({keeper_cnt}/{n} keepers)", a.snippet, b.snippet),
        cost_div: round_4dp(2.0 * unit_div + frac_div),
        is_zero_risk: false,
        outcomes,
        plan_steps: vec![
            format!("Apply 1st {currency} onto {slot_a} ({}) — DO NOT reveal yet!", a.snippet),
            format!("Apply 2nd {currency} onto {slot_b} ({}) — DO NOT reveal yet!", b.snippet),
            format!(
                "Apply Fracturing Orb BEFORE Reveal (1/{n} uniform across {n} mods; {keeper_cnt}/{n} hits a keeper, 2/{n} hits a Forgemark veil)"
            ),
            "If Fracturing Orb hits a keeper, click Reveal at Reforging Bench to lock all 3 mods as Fractured simultaneously!".to_string(),
        ],
        top_mod_odds: Vec::new(),
        ..Default::default()
    })
}

/// Pure PoE2 1.0.1 Pre-Breach Bloodvial sequence on unfractured Rings & Amulets:
/// `Bloodvial (weak Suffix, unrevealed) -> Essence of the Breach (Prefix, 0% Suffix risk) -> Reveal -> Catalyst`.
fn bloodvial_pre_breach(
    ctx: &MoveContext,
    bv_name: &str,
    bv_div: f64,
    bv_mark: &Mark,
) -> Option<CandidateMove> {
    let parsed = ctx.parsed;
    let prefixes = &ctx.prefixes;
    if prefixes.unfractured.is_empty() {
        return None;
    }
    let (catalyst, kind, target_q, target_label) = detect_jewellery_catalyst_plan(ctx, true)?;
    let breach_div = ctx.prices.price_div("Essence of the Breach")?;
    let catalyst_div = ctx.prices.price_div(catalyst)?;
    let needs_omen = prefixes.open_slots() > 0;
    let omen_div = if needs_omen {
        ctx.prices.price_div("Omen of Sinistral Crystallisation")?
    } else {
        0.0
    };

    let existing_kind = detect_existing_catalyst_kind(ctx.item_text);
    let existing_cat = existing_kind
        .as_deref()
        .and_then(catalyst_name_for_quality_kind);
    let same_kind = existing_cat == Some(catalyst)
        || existing_kind
            .as_deref()
            .is_some_and(|k| k.eq_ignore_ascii_case(kind));
    let missing_q = if same_kind {
        target_q.saturating_sub(parsed.quality)
    } else {
        target_q
    };
    let cat_count = expected_catalysts_for_quality(missing_q, parsed.ilvl);
    let extra_cat_cost = round_4dp(f64::from(cat_count) * catalyst_div);

    let (p_top, p_mid, p_miss) = bv_mark.bucket_probs();
    let mut bv_cells: Vec<(f64, &str, bool)> = Vec::with_capacity(3);
    if p_top > 1e-4
        && let Some(top_m) = bv_mark.top_mod()
    {
        bv_cells.push((p_top, top_m, true));
    }
    if p_mid > 1e-4 {
        bv_cells.push((p_mid, bv_mark.mid_mod(), true));
    }
    if p_miss > 1e-4 {
        bv_cells.push((p_miss, bv_mark.missed_mod(), false));
    }
    let bv_sum: f64 = bv_cells.iter().map(|c| c.0).sum();
    if bv_sum <= 1e-9 {
        return None;
    }

    let k_p = prefixes.unfractured.len() as f64;
    let mut outcomes: Vec<CandidateOutcome> =
        Vec::with_capacity(prefixes.unfractured.len() * bv_cells.len());
    for &removed_p in &prefixes.unfractured {
        let p_snip = short_mod_snippet(&parsed.mods[removed_p].text);
        let p_factor = ctx.mod_factor(removed_p);
        for &(raw_pb, new_bm, bm_hit) in &bv_cells {
            let prob = (1.0 / k_p) * (raw_pb / bv_sum);
            let added = remove_two_mods_and_add_with_flags(
                ctx.item_text,
                parsed,
                removed_p,
                Some(BREACH_MAX_QUALITY_MOD_TEXT),
                true,
                true,
                bv_mark.idx,
                Some(new_bm).filter(|s| !s.is_empty()),
                false,
                true,
            );
            let catalyzed = match poe2_craft_solver::parse_poe2_item(&added, ctx.pdb) {
                Ok(item) => {
                    set_catalyst_quality_with_db(&added, &item, target_q, kind, Some(ctx.pdb))
                }
                Err(_) => added,
            };
            let bm_label = if new_bm.is_empty() {
                "miss Bloodmark".to_string()
            } else {
                short_mod_snippet(new_bm)
            };
            outcomes.push(CandidateOutcome {
                label: format!("Breach deletes {p_snip} + Reveal {bm_label} -> Q{target_q}"),
                prob,
                is_hit: p_factor <= 1.25 && bm_hit,
                synthesized_text: Some(catalyzed),
                extra_cost_div: extra_cat_cost,
                fixed_value_div: None,
                algebra: None,
            });
        }
    }
    if outcomes.is_empty() {
        return None;
    }

    let mp = prefixes.max;
    let breach_step = if needs_omen {
        "Activate Omen of Sinistral Crystallisation + Essence of the Breach (removes Prefix -> 0% risk to unrevealed Suffix Bloodmark)".to_string()
    } else {
        format!(
            "Apply Essence of the Breach directly ({mp}/{mp} Prefixes full -> 0 Omen needed, 0% risk to unrevealed Suffix Bloodmark)"
        )
    };
    let mut plan_steps = vec![
        format!(
            "Apply {bv_name} onto {} ({}) — DO NOT reveal yet! (unrevealed mark stays unfractured so Breach remains legal)",
            bv_mark.slot, bv_mark.snippet
        ),
        breach_step,
        "Click Reveal at Reforging Bench to unveil & fracture Bloodmark alongside Fractured +20% Max Quality".to_string(),
        format!("Apply ~{cat_count}x {catalyst} to reach Q{target_q}% ({target_label})"),
    ];
    plan_steps.extend(format_top_odds_line(&bv_mark.reveal));

    let short_name = if needs_omen {
        format!("{bv_name} + Sinistral Breach")
    } else {
        format!("{bv_name} + Breach (Pre-Reveal)")
    };
    let action_label = if needs_omen {
        format!(
            "{bv_name} on {} ({}) -> Sinistral Cryst + Essence of the Breach -> Reveal",
            bv_mark.slot, bv_mark.snippet
        )
    } else {
        format!(
            "{bv_name} on {} ({}) -> Essence of the Breach (0 Omen, {mp}/{mp} P) -> Reveal",
            bv_mark.slot, bv_mark.snippet
        )
    };
    Some(CandidateMove {
        move_id: "bloodvial_pre_breach".to_string(),
        short_name,
        action_label,
        badge: "BREACH".to_string(),
        target_slot: format!("{}+RAND_P", bv_mark.slot),
        target_mod: format!(
            "{} -> Bloodmark + +20% Max Quality",
            bv_mark.snippet
        ),
        cost_div: round_4dp(bv_div + breach_div + omen_div),
        is_zero_risk: false,
        outcomes,
        plan_steps,
        top_mod_odds: bv_mark.reveal.top_mod_odds.clone(),
        ..Default::default()
    })
}

/// Both marks at once, with the two reveals counted as independent.
fn two_marks(ctx: &MoveContext, currency: &str, unit_div: f64, a: &Mark, b: &Mark) -> Option<CandidateMove> {
    let mods = &ctx.parsed.mods;
    let top_a = a.top_mod()?;
    let same_side = mods[a.idx].side.eq_ignore_ascii_case(&mods[b.idx].side);
    let top_b = distinct_top_for_b(same_side, top_a, b)?;
    let outcomes = two_mark_outcomes(ctx, a, b, top_a, top_b);
    if outcomes.is_empty() {
        return None;
    }
    let (slot_a, slot_b) = (&a.slot, &b.slot);
    Some(CandidateMove {
        move_id: "forgemark_2x".to_string(),
        short_name: format!("2x {currency}"),
        action_label: format!("2x Stacked {currency} on {slot_a} + {slot_b} before Single Reveal"),
        badge: "HIDE".to_string(),
        target_slot: format!("{slot_a}+{slot_b}"),
        target_mod: format!("{} + {}", a.snippet, b.snippet),
        cost_div: round_4dp(2.0 * unit_div),
        is_zero_risk: false,
        outcomes,
        plan_steps: vec![
            format!("Apply 1st {currency} onto {slot_a} (DO NOT reveal yet!)"),
            format!("Apply 2nd {currency} onto {slot_b} before clicking Reveal"),
            "Click Reveal once to unveil & fracture both simultaneously".to_string(),
            format!(
                "Estimated odds: assumes {}, and counts the two reveals as independent",
                FORGEMARK_REVEAL.name
            ),
        ],
        top_mod_odds: a.reveal.top_mod_odds.clone(),
        ..Default::default()
    })
}

/// Stack a Forgemark on `a` and a Bloodvial on `b` before clicking Reveal once.
fn mixed_two_marks(
    ctx: &MoveContext,
    cur_a: &str,
    cost_a: f64,
    a: &Mark,
    cur_b: &str,
    cost_b: f64,
    b: &Mark,
) -> Option<CandidateMove> {
    let mods = &ctx.parsed.mods;
    let top_a = a.top_mod()?;
    let same_side = mods[a.idx].side.eq_ignore_ascii_case(&mods[b.idx].side);
    let top_b = distinct_top_for_b(same_side, top_a, b)?;
    let outcomes = two_mark_outcomes(ctx, a, b, top_a, top_b);
    if outcomes.is_empty() {
        return None;
    }
    let (slot_a, slot_b) = (&a.slot, &b.slot);
    let mut est_names: Vec<&'static str> = vec![FORGEMARK_REVEAL.name];
    for e in a.reveal.estimates.iter().chain(b.reveal.estimates.iter()) {
        if !est_names.contains(&e.name) {
            est_names.push(e.name);
        }
    }
    Some(CandidateMove {
        move_id: "forgemark_plus_bloodvial".to_string(),
        short_name: format!("{cur_a} + {cur_b}"),
        action_label: format!("Stack {cur_a} ({slot_a}) + {cur_b} ({slot_b}) before Single Reveal"),
        badge: "HIDE".to_string(),
        target_slot: format!("{slot_a}+{slot_b}"),
        target_mod: format!("{} + {}", a.snippet, b.snippet),
        cost_div: round_4dp(cost_a + cost_b),
        is_zero_risk: false,
        outcomes,
        plan_steps: vec![
            format!("Apply {cur_a} onto {slot_a} ({}) — DO NOT reveal yet!", a.snippet),
            format!("Stack {cur_b} onto {slot_b} ({}) before clicking Reveal", b.snippet),
            "Click Reveal once to unveil & fracture both simultaneously".to_string(),
            format!(
                "Estimated odds: assumes {}, and counts the two reveals as independent",
                est_names.join(", ")
            ),
        ],
        top_mod_odds: a.reveal.top_mod_odds.clone(),
        ..Default::default()
    })
}

/// Stack one additional Forgemark or Bloodvial (`added`, costing `unit_div`) onto an item that
/// already holds 1 pending unrevealed Forgemark/Bloodmark (`existing`), evaluating the **joint
/// simultaneous 2-mark fractured reveal** (`two_mark_outcomes`) as enforced by PoE2 1.0's single
/// Reforging Bench Reveal rule.
#[allow(clippy::too_many_arguments)]
fn stack_onto_pending_mark(
    ctx: &MoveContext,
    move_id: &str,
    badge: &str,
    currency: &str,
    unit_div: f64,
    existing: &Mark,
    existing_label: &str,
    added: &Mark,
) -> Option<CandidateMove> {
    let mods = &ctx.parsed.mods;
    let top_a = existing.top_mod()?;
    let same_side = mods[existing.idx]
        .side
        .eq_ignore_ascii_case(&mods[added.idx].side);
    let top_b = distinct_top_for_b(same_side, top_a, added)?;
    let outcomes = two_mark_outcomes(ctx, existing, added, top_a, top_b);
    if outcomes.is_empty() {
        return None;
    }
    let mut est_names: Vec<&'static str> = vec![FORGEMARK_REVEAL.name];
    for e in existing
        .reveal
        .estimates
        .iter()
        .chain(added.reveal.estimates.iter())
    {
        if !est_names.contains(&e.name) {
            est_names.push(e.name);
        }
    }
    let top_odds = if !existing.reveal.top_mod_odds.is_empty() {
        existing.reveal.top_mod_odds.clone()
    } else {
        added.reveal.top_mod_odds.clone()
    };
    Some(CandidateMove {
        move_id: move_id.to_string(),
        short_name: format!("Stack {currency} + Reveal"),
        action_label: format!(
            "Stack {currency} on {} ({}) + Reveal {existing_label} ({}) simultaneously",
            added.slot, added.snippet, existing.slot
        ),
        badge: badge.to_string(),
        target_slot: format!("{}+{}", existing.slot, added.slot),
        target_mod: format!("{} + {}", existing.snippet, added.snippet),
        cost_div: round_4dp(unit_div),
        is_zero_risk: false,
        outcomes,
        plan_steps: vec![
            format!(
                "Apply {currency} onto {} ({}) BEFORE clicking Reveal (stacks with pending {existing_label} on {})",
                added.slot, added.snippet, existing.slot
            ),
            "Click Reveal once at Reforging Bench to unveil & lock BOTH marks as Fractured simultaneously"
                .to_string(),
            format!(
                "Estimated odds: assumes {}, and counts the two reveals as independent",
                est_names.join(", ")
            ),
        ],
        top_mod_odds: top_odds,
        ..Default::default()
    })
}

/// Choose a representative non-Top mod for `other` that never duplicates `chosen` on the same side.
fn distinct_non_top<'a>(
    same_side: bool,
    chosen: &str,
    preferred: &'a str,
    other: &'a Mark,
) -> &'a str {
    if !preferred.is_empty() && (!same_side || !preferred.eq_ignore_ascii_case(chosen)) {
        return preferred;
    }
    distinct_miss_for_b(same_side, chosen, other)
}

/// Evaluate two stacked pending Forgemark / Bloodmark reveals simultaneously by reusing
/// `two_mark_outcomes` (exact 3×3 `(Top, Mid, Miss) × (Top, Mid, Miss)` independent product,
/// synthesizing concrete 2-Fractured outcomes via `remove_two_mods_and_add(..., true)`).
pub(super) fn evaluate_two_pending_marks(
    ctx: &MoveContext,
    idx_a: usize,
    eval_a: ExactPoolEval,
    idx_b: usize,
    eval_b: ExactPoolEval,
) -> Option<Vec<CandidateOutcome>> {
    let mod_a = ctx.parsed.mods.get(idx_a)?;
    let mod_b = ctx.parsed.mods.get(idx_b)?;
    let a = Mark {
        idx: idx_a,
        factor: 1.0,
        slot: slot_num_label(ctx.parsed, idx_a),
        snippet: short_mod_snippet(&mod_a.text),
        reveal: eval_a,
    };
    let b = Mark {
        idx: idx_b,
        factor: 1.0,
        slot: slot_num_label(ctx.parsed, idx_b),
        snippet: short_mod_snippet(&mod_b.text),
        reveal: eval_b,
    };
    let top_a = a.top_mod()?;
    let same_side = mod_a.side.eq_ignore_ascii_case(&mod_b.side);
    let top_b = distinct_top_for_b(same_side, top_a, &b)?;
    let outcomes = two_mark_outcomes(ctx, &a, &b, top_a, top_b);
    if outcomes.is_empty() {
        None
    } else {
        Some(outcomes)
    }
}

/// Exact independent 3×3 product over `(Top, Mid, Miss) × (Top, Mid, Miss)` emitting every
/// non-negligible joint cell (`<= 9` concrete outcomes). Preserving all 9 joint cells ensures
/// high-value `Mid` outcomes on a high-leverage side (e.g. Hybrid ES prefixes projecting `> 900 ES`
/// on Body Armour) are NEVER erased into `Miss` when the opposite side has larger `Miss`/`Mid` mass.
fn two_mark_outcomes(ctx: &MoveContext, a: &Mark, b: &Mark, top_a: &str, top_b: &str) -> Vec<CandidateOutcome> {
    let same_side = ctx.parsed.mods[a.idx]
        .side
        .eq_ignore_ascii_case(&ctx.parsed.mods[b.idx].side);
    let (pa_top, pa_mid, pa_miss) = a.bucket_probs();
    let (pb_top, pb_mid, pb_miss) = b.bucket_probs();

    let p_tt = pa_top * pb_top;
    let p_tm = pa_top * pb_mid;
    let p_tx = pa_top * pb_miss;
    let p_mt = pa_mid * pb_top;
    let p_mm = pa_mid * pb_mid;
    let p_mx = pa_mid * pb_miss;
    let p_xt = pa_miss * pb_top;
    let p_xm = pa_miss * pb_mid;
    let p_xx = (pa_miss * pb_miss).max(0.0);

    let sum = (p_tt + p_tm + p_tx + p_mt + p_mm + p_mx + p_xt + p_xm + p_xx).max(1e-9);
    let norm = |p: f64| p / sum;

    let with_mods = |new_a: &str, new_b: &str| {
        Some(remove_two_mods_and_add(
            ctx.item_text,
            ctx.parsed,
            a.idx,
            Some(new_a).filter(|t| !t.is_empty()),
            b.idx,
            Some(new_b).filter(|t| !t.is_empty()),
            true,
        ))
    };

    let mut outcomes = Vec::with_capacity(9);
    if norm(p_tt) > 1e-4 {
        let label = format!("Both hit ({} + {})", short_mod_snippet(top_a), short_mod_snippet(top_b));
        outcomes.push(CandidateOutcome {
            prob: norm(p_tt),
            ..CandidateOutcome::certain(label, with_mods(top_a, top_b))
        });
    }
    if norm(p_tm) > 1e-4 {
        let mb = distinct_non_top(same_side, top_a, b.mid_mod(), b);
        let label = format!("1 of 2 hit ({} + {})", short_mod_snippet(top_a), short_mod_snippet(mb));
        outcomes.push(CandidateOutcome {
            prob: norm(p_tm),
            ..CandidateOutcome::certain(label, with_mods(top_a, mb))
        });
    }
    if norm(p_tx) > 1e-4 {
        let mb = distinct_miss_for_b(same_side, top_a, b);
        let label = format!("1 of 2 hit ({} + miss {})", short_mod_snippet(top_a), b.slot);
        outcomes.push(CandidateOutcome {
            prob: norm(p_tx),
            ..CandidateOutcome::certain(label, with_mods(top_a, mb))
        });
    }
    if norm(p_mt) > 1e-4 {
        let ma = distinct_non_top(same_side, top_b, a.mid_mod(), a);
        let label = format!("1 of 2 hit ({} + {})", short_mod_snippet(ma), short_mod_snippet(top_b));
        outcomes.push(CandidateOutcome {
            prob: norm(p_mt),
            ..CandidateOutcome::certain(label, with_mods(ma, top_b))
        });
    }
    if norm(p_mm) > 1e-4 {
        let ma = a.mid_mod();
        let mb = distinct_non_top(same_side, ma, b.mid_mod(), b);
        let label = format!("Mid ({} + {})", short_mod_snippet(ma), short_mod_snippet(mb));
        outcomes.push(CandidateOutcome {
            prob: norm(p_mm),
            ..CandidateOutcome::certain(label, with_mods(ma, mb))
        });
    }
    if norm(p_mx) > 1e-4 {
        let ma = a.mid_mod();
        let mb = distinct_miss_for_b(same_side, ma, b);
        let label = format!("Mid ({} + miss {})", short_mod_snippet(ma), b.slot);
        outcomes.push(CandidateOutcome {
            prob: norm(p_mx),
            ..CandidateOutcome::certain(label, with_mods(ma, mb))
        });
    }
    if norm(p_xt) > 1e-4 {
        let ma = distinct_miss_for_b(same_side, top_b, a);
        let label = format!("1 of 2 hit (miss {} + {})", a.slot, short_mod_snippet(top_b));
        outcomes.push(CandidateOutcome {
            prob: norm(p_xt),
            ..CandidateOutcome::certain(label, with_mods(ma, top_b))
        });
    }
    if norm(p_xm) > 1e-4 {
        let mb = b.mid_mod();
        let ma = distinct_miss_for_b(same_side, mb, a);
        let label = format!("Mid (miss {} + {})", a.slot, short_mod_snippet(mb));
        outcomes.push(CandidateOutcome {
            prob: norm(p_xm),
            ..CandidateOutcome::certain(label, with_mods(ma, mb))
        });
    }
    if norm(p_xx) > 1e-4 {
        let miss_a = a.missed_mod();
        let miss_b = distinct_miss_for_b(same_side, miss_a, b);
        let (synth_miss, algebra) = if !miss_a.is_empty() && !miss_b.is_empty() {
            (with_mods(miss_a, miss_b), None)
        } else {
            (
                None,
                Some(OutcomeAlgebra::RemoveModFactor {
                    removed_factor: (a.factor * b.factor).clamp(0.5, 25.0),
                }),
            )
        };
        outcomes.push(CandidateOutcome {
            prob: norm(p_xx),
            is_hit: false,
            algebra,
            ..CandidateOutcome::certain("Miss both reveals".to_string(), synth_miss)
        });
    }
    outcomes
}
