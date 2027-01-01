//! Chaos, Whittling (+ Sinistral/Dextral Erasure), Side Annulment, and Fracturing Orb moves.

use super::prices::{require_price_div, round_4dp};
use super::rules::{
    is_unrevealed_desecrated_mod, is_unrevealed_mod, slot_num_label, whittling_effective_ilvl,
    whittling_targets_on_side,
};
use super::{
    CandidateMove, CandidateOutcome, MoveContext, MoveGenMode, OutcomeAlgebra, Side,
    format_top_odds_line, short_mod_snippet,
};
use crate::craft_advisor::pool_eval::evaluate_replacement_move;
use crate::craft_advisor::synth::{fracture_existing_mod, remove_mod_and_add};
use poe2_craft_solver::state::CAT_JEWEL;

/// Emit `Omen of Whittling` (+ `Greater Chaos Orb` i35 / `Perfect Chaos Orb` i50) AND non-redundant
/// stacked `Omen of Whittling + Omen of Sinistral / Dextral Erasure` (+ Greater / Perfect Chaos).
///
/// Only offered when every eligible unfractured mod on the filtered side has a known effective
/// item level (matching `poe2-craft-solver/src/orbs/removal.rs:21-65`) and no possible target is
/// worth keeping.
pub(super) fn whittle_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
    warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let mods = &ctx.parsed.mods;
    if ctx.pricing.fair_div < 2.0 {
        return Vec::new();
    }
    let mut moves = Vec::new();

    // 1. Plain `Omen of Whittling` (lowest effective ilvl across both sides)
    let plain_targets: Vec<(usize, f64)> = whittling_targets_on_side(ctx.parsed, None)
        .into_iter()
        .map(|i| (i, ctx.mod_factor(i)))
        .collect();
    if let Some(&(first, _)) = plain_targets.first()
        && !plain_targets
            .iter()
            .any(|&(i, factor)| mods[i].crafted || factor > 1.25)
    {
        // Ask for both primary prices before giving up, so that every missing one is reported.
        let omen_div = require_price_div(ctx.prices, "Omen of Whittling", warnings);
        let greater_div = require_price_div(ctx.prices, "Greater Chaos Orb", warnings);
        let ilvl = whittling_effective_ilvl(&mods[first]).unwrap_or(mods[first].ilvl);
        let each = |f: &dyn Fn(usize) -> String| {
            plain_targets
                .iter()
                .map(|&(i, _)| f(i))
                .collect::<Vec<_>>()
                .join(" or ")
        };
        let slot = each(&|i| slot_num_label(ctx.parsed, i));
        let target = each(&|i| short_mod_snippet(&mods[i].text));

        if let (Some(omen_div), Some(orb_div)) = (omen_div, greater_div)
            && let Some(ev) = evaluate_replacement_move(
                ctx.parsed,
                ctx.item_text,
                &plain_targets,
                35,
                "Whittle hit",
                ctx.pdb,
                ctx.model,
                ctx.overrides,
                ctx.root_div,
            )
        {
            let mut plan_steps = vec![
                format!("Verify in-game Whittling highlight targets {slot} (ilvl {ilvl} {target})"),
                "Apply Omen of Whittling + Greater Chaos Orb (min ilvl 35)".to_string(),
            ];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: "whittle_greater_chaos".to_string(),
                short_name: "Whittle + Gr. Chaos".to_string(),
                action_label: format!(
                    "Omen of Whittling + Greater Chaos on {slot} (ilvl {ilvl}: {target})"
                ),
                badge: "WHITTLE".to_string(),
                target_slot: slot.clone(),
                target_mod: target.clone(),
                cost_div: round_4dp(omen_div + orb_div),
                is_zero_risk: false,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
                ..Default::default()
            });
        }

        if mode == MoveGenMode::Full
            && ctx.parsed.ilvl >= 50
            && let (Some(omen_div), Some(perf_div)) =
                (omen_div, ctx.prices.price_div("Perfect Chaos Orb"))
            && let Some(ev) = evaluate_replacement_move(
                ctx.parsed,
                ctx.item_text,
                &plain_targets,
                50,
                "Perf Whittle hit",
                ctx.pdb,
                ctx.model,
                ctx.overrides,
                ctx.root_div,
            )
        {
            let mut plan_steps = vec![
                format!("Verify in-game Whittling highlight targets {slot} (ilvl {ilvl} {target})"),
                "Apply Omen of Whittling + Perfect Chaos Orb (min ilvl 50)".to_string(),
            ];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: "whittle_perfect_chaos".to_string(),
                short_name: "Whittle + Perf. Chaos".to_string(),
                action_label: format!(
                    "Omen of Whittling + Perfect Chaos on {slot} (ilvl {ilvl}: {target}, min ilvl 50)"
                ),
                badge: "WHITTLE".to_string(),
                target_slot: slot,
                target_mod: target,
                cost_div: round_4dp(omen_div + perf_div),
                is_zero_risk: false,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
                ..Default::default()
            });
        }
    }

    // 2. Stacked `Omen of Whittling + Sinistral / Dextral Erasure` (`Full` only, non-Jewel).
    //    Emit ONLY when the opposite side has an equal-or-lower effective ilvl (`opp_ilvl <= side_ilvl`)
    //    so Erasure genuinely changes the Whittling target (strictly non-redundant!).
    if mode == MoveGenMode::Full
        && ctx.category != CAT_JEWEL
        && let Some(wh_div) = ctx.prices.price_div("Omen of Whittling")
    {
        for (side_key, opp_key, er_omen, er_short, id_pfx) in [
            (
                "prefix",
                "suffix",
                "Omen of Sinistral Erasure",
                "Sinistral",
                "whittle_sinistral",
            ),
            (
                "suffix",
                "prefix",
                "Omen of Dextral Erasure",
                "Dextral",
                "whittle_dextral",
            ),
        ] {
            let side_targets: Vec<(usize, f64)> =
                whittling_targets_on_side(ctx.parsed, Some(side_key))
                    .into_iter()
                    .map(|i| (i, ctx.mod_factor(i)))
                    .collect();
            let opp_targets = whittling_targets_on_side(ctx.parsed, Some(opp_key));
            let (Some(&(first_s, _)), Some(&first_opp)) =
                (side_targets.first(), opp_targets.first())
            else {
                continue;
            };
            let Some(side_ilvl) = whittling_effective_ilvl(&mods[first_s]) else {
                continue;
            };
            let Some(opp_ilvl) = whittling_effective_ilvl(&mods[first_opp]) else {
                continue;
            };
            if opp_ilvl > side_ilvl {
                continue;
            }
            if side_targets
                .iter()
                .any(|&(i, factor)| mods[i].crafted || factor > 1.25)
            {
                continue;
            }
            let Some(er_div) = ctx.prices.price_div(er_omen) else {
                continue;
            };

            let each = |f: &dyn Fn(usize) -> String| {
                side_targets
                    .iter()
                    .map(|&(i, _)| f(i))
                    .collect::<Vec<_>>()
                    .join(" or ")
            };
            let slot = each(&|i| slot_num_label(ctx.parsed, i));
            let target = each(&|i| short_mod_snippet(&mods[i].text));

            for (orb_name, min_ilvl, orb_short, id_sfx, verb) in [
                ("Greater Chaos Orb", 35u8, "Gr. Chaos", "greater_chaos", "Whittle hit"),
                ("Perfect Chaos Orb", 50u8, "Perf. Chaos", "perfect_chaos", "Perf Whittle hit"),
            ] {
                if ctx.parsed.ilvl < min_ilvl {
                    continue;
                }
                let Some(orb_div) = ctx.prices.price_div(orb_name) else {
                    continue;
                };
                let Some(ev) = evaluate_replacement_move(
                    ctx.parsed,
                    ctx.item_text,
                    &side_targets,
                    min_ilvl,
                    verb,
                    ctx.pdb,
                    ctx.model,
                    ctx.overrides,
                    ctx.root_div,
                ) else {
                    continue;
                };
                let mut plan_steps = vec![
                    format!(
                        "Activate Omen of Whittling + {er_omen} (targets {slot}: ilvl {side_ilvl} {target}, skipping opposite ilvl {opp_ilvl})"
                    ),
                    format!("Apply {orb_name} (min ilvl {min_ilvl})"),
                ];
                plan_steps.extend(format_top_odds_line(&ev));
                moves.push(CandidateMove {
                    move_id: format!("{id_pfx}_{id_sfx}"),
                    short_name: format!("Whittle + {er_short} + {orb_short}"),
                    action_label: format!(
                        "Omen of Whittling + {er_omen} + {orb_name} on {slot} (ilvl {side_ilvl}: {target})"
                    ),
                    badge: "WHITTLE".to_string(),
                    target_slot: slot.clone(),
                    target_mod: target.clone(),
                    cost_div: round_4dp(wh_div + er_div + orb_div),
                    is_zero_risk: false,
                    outcomes: ev.outcomes,
                    plan_steps,
                    top_mod_odds: ev.top_mod_odds,
                    ..Default::default()
                });
            }
        }
    }

    moves
}

/// On a Fractured Rare with exactly ONE unfractured mod (e.g., 2-mod Fractured base:
/// `[Fractured] T1 Flat Lightning` + `1 junk mod`), Chaos Orb / Greater Chaos Orb / Perfect Chaos
/// Orb (`Full` only, `ilvl >= 50`) 100% deterministically rerolls ONLY that single unfractured mod
/// at 0% risk to Fractured mod(s).
pub(super) fn fractured_lone_mod_chaos_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
    _warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let mods = &ctx.parsed.mods;
    let has_fractured = mods.iter().any(|m| m.fractured);
    if !has_fractured {
        return Vec::new();
    }
    let unfrac: Vec<usize> = (0..mods.len()).filter(|&i| !mods[i].fractured).collect();
    let &[lone] = &unfrac[..] else {
        return Vec::new();
    };
    let factor = ctx.mod_factor(lone);
    if mods[lone].tier == 1 && factor >= 1.35 {
        return Vec::new();
    }

    let slot = slot_num_label(ctx.parsed, lone);
    let target = short_mod_snippet(&mods[lone].text);
    let mut moves = Vec::new();

    for (move_id, short_name, orb_name, min_ilvl, full_only) in [
        ("chaos_frac_lone", "Chaos Spam (0% risk)", "Chaos Orb", 0u8, false),
        ("greater_chaos_frac_lone", "Gr. Chaos (0% risk)", "Greater Chaos Orb", 35u8, false),
        ("perfect_chaos_frac_lone", "Perf. Chaos (0% risk)", "Perfect Chaos Orb", 50u8, true),
    ] {
        if full_only && (mode != MoveGenMode::Full || ctx.parsed.ilvl < min_ilvl) {
            continue;
        }
        let Some(cost_div) = ctx.prices.price_div(orb_name) else {
            continue;
        };
        let Some(ev) = evaluate_replacement_move(
            ctx.parsed,
            ctx.item_text,
            &[(lone, factor)],
            min_ilvl,
            "Chaos hit",
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        ) else {
            continue;
        };
        let mut plan_steps = vec![format!(
            "Apply {orb_name} — 100% rerolls {slot} ({target}) with 0% risk to Fractured mod(s)"
        )];
        plan_steps.extend(format_top_odds_line(&ev));
        moves.push(CandidateMove {
            move_id: move_id.to_string(),
            short_name: short_name.to_string(),
            action_label: format!("{orb_name} on lone unfractured {slot} ({target})"),
            badge: "CHAOS".to_string(),
            target_slot: slot.clone(),
            target_mod: target.clone(),
            cost_div: round_4dp(cost_div),
            is_zero_risk: factor <= 1.15,
            outcomes: ev.outcomes,
            plan_steps,
            top_mod_odds: ev.top_mod_odds,
            ..Default::default()
        });
    }
    moves
}

/// `Omen of Sinistral / Dextral Annulment` (or zero-Omen `Orb of Annulment` when the opposite
/// side has no unfractured mods) on a Rare item to clear a full side or scrub a bad Crafted /
/// Desecrated mod. Every branch carries concrete `synthesized_text` so Policy Iteration expands
/// post-annul Exalt / Desecrate / Essence follow-ups automatically!
pub(super) fn annul_rare_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
    _warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    if !ctx.is_rare || ctx.parsed.corrupted || ctx.has_veiled {
        return Vec::new();
    }
    let Some(annul_div) = ctx.prices.price_div("Orb of Annulment") else {
        return Vec::new();
    };
    let mut moves = Vec::new();

    for (side, other) in ctx.sides() {
        if side.unfractured.is_empty() {
            continue;
        }
        if mode.is_continuation() && side.unfractured.len() != 1 {
            continue;
        }
        let has_crafted_or_desec = side
            .unfractured
            .iter()
            .any(|&i| ctx.parsed.mods[i].crafted || ctx.parsed.mods[i].desecrated);
        if side.open_slots() > 0 && !has_crafted_or_desec {
            continue;
        }
        // PoE2 1.0: `Orb of Annulment` (with `Omen of Sinistral/Dextral Annulment` when the
        // opposite side has unfractured mods) CAN remove revealed `Desecrated` and `{ Crafted }`
        // mods. When ONLY 1 unfractured mod exists on this side (e.g. 2 Fractured Prefixes + 1
        // Desecrated Prefix), removal is 100% deterministic — emit it unconditionally (just like
        // `omen_of_light_annul`) so a strictly cheaper Sinistral/Dextral Annulment is never hidden
        // behind a tier/factor gate when `Omen of Light` (~20d) is offered!
        let deterministic_desec_or_crafted_scrub = side.unfractured.len() == 1
            && (ctx.parsed.mods[side.unfractured[0]].desecrated
                || ctx.parsed.mods[side.unfractured[0]].crafted);
        let has_weak = side.unfractured.iter().any(|&i| {
            let (f, seen) = ctx.mod_factor_with_seen(i);
            MoveContext::is_weak_mod_factor(ctx.parsed.mods[i].tier, f, seen)
        });
        if !has_weak && !deterministic_desec_or_crafted_scrub {
            continue;
        }

        let needs_omen = !other.unfractured.is_empty();
        let (omen_name, omen_div) = if needs_omen {
            let nm = if side.is_prefix() {
                "Omen of Sinistral Annulment"
            } else {
                "Omen of Dextral Annulment"
            };
            let Some(od) = ctx.prices.price_div(nm) else {
                continue;
            };
            (Some(nm), od)
        } else {
            (None, 0.0)
        };

        let targets = &side.unfractured;
        let factors: Vec<f64> = targets.iter().map(|&i| ctx.mod_factor(i)).collect();
        let weakest = (0..factors.len())
            .min_by(|&a, &b| factors[a].total_cmp(&factors[b]))
            .unwrap_or(0);
        let use_anchor = !ctx.mod_factors.is_empty() && targets.len() >= 2;
        let snippet = |i: usize| short_mod_snippet(&ctx.parsed.mods[i].text);

        let outcomes: Vec<CandidateOutcome> = targets
            .iter()
            .zip(&factors)
            .enumerate()
            .map(|(pos, (&removed, &factor))| {
                let rem_snip = snippet(removed);
                let kept: Vec<String> = side
                    .held
                    .iter()
                    .filter(|&&j| j != removed)
                    .map(|&j| snippet(j))
                    .collect();
                let label = if kept.is_empty() {
                    format!("Annul removes {rem_snip}")
                } else {
                    format!("Annul removes {rem_snip} (keeps {})", kept.join(" + "))
                };
                CandidateOutcome {
                    label,
                    prob: 1.0 / (targets.len() as f64),
                    is_hit: targets.len() == 1 || factor <= 1.25,
                    synthesized_text: Some(remove_mod_and_add(
                        ctx.item_text,
                        ctx.parsed,
                        Some(removed),
                        None,
                        false,
                        false,
                        false,
                    )),
                    extra_cost_div: 0.0,
                    fixed_value_div: None,
                    algebra: (use_anchor && pos != weakest).then(|| {
                        OutcomeAlgebra::RelativeToAnchor {
                            anchor_outcome_idx: weakest,
                            anchor_removed_factor: factors[weakest],
                            this_removed_factor: factor,
                        }
                    }),
                }
            })
            .collect();

        let is_zero_risk = targets.len() == 1 && factors[0] <= 1.15;
        let move_id = if side.is_prefix() {
            "annul_sinistral"
        } else {
            "annul_dextral"
        };
        let target_slot = match targets[..] {
            [only] => slot_num_label(ctx.parsed, only),
            _ => format!("RAND_{}", side.letter),
        };
        let (short_name, action_label, step) = match omen_name {
            Some(omen) => {
                let short_side = if side.is_prefix() {
                    "Sinistral"
                } else {
                    "Dextral"
                };
                (
                    format!("{short_side} Annul"),
                    format!("{omen} + Orb of Annulment ({})", side.title),
                    format!(
                        "Activate {omen} + apply Orb of Annulment (removes 1 of {} unfractured {}{})",
                        targets.len(),
                        side.title,
                        if targets.len() == 1 { "" } else { "es" }
                    ),
                )
            }
            None => (
                format!("Annul ({}, 0 Omen)", side.letter),
                format!(
                    "Orb of Annulment (0 Omen — only {} side has unfractured mod{})",
                    side.title,
                    if targets.len() == 1 { "" } else { "s" }
                ),
                format!(
                    "Apply Orb of Annulment directly (no unfractured {}s -> 0 Omen needed)",
                    other.title
                ),
            ),
        };
        moves.push(CandidateMove {
            move_id: move_id.to_string(),
            short_name,
            action_label,
            badge: "ANNUL".to_string(),
            target_slot,
            target_mod: format!(
                "Removes 1 of {} unfractured {}{}",
                targets.len(),
                side.title,
                if targets.len() == 1 { "" } else { "es" }
            ),
            cost_div: round_4dp(annul_div + omen_div),
            is_zero_risk,
            outcomes,
            plan_steps: vec![step],
            top_mod_odds: Vec::new(),
            ..Default::default()
        });
    }

    moves
}

/// `Fracturing Orb` on an unfractured Rare non-Jewel item holding `>= 4` fracturable
/// (non-fractured, non-desecrated, non-unrevealed, non-`Mark of the Abyssal Lord`) explicit
/// modifiers, with at least 1 keeper and at least 1 weak mod. Emits exact `1/N` uniform outcomes
/// via [`fracture_existing_mod`] so Policy Iteration automatically captures post-fracture Chaos /
/// Essence / Cycle continuation value!
///
/// Allowed in `MoveGenMode::Continuation` specifically when the item carries
/// `Mark of the Abyssal Lord` so Depth-2 Bellman Continuation discovers `5-mod -> Essence of the
/// Abyss -> 1/4 Fracturing Orb` automatically.
pub(super) fn fracturing_orb(
    ctx: &MoveContext,
    mode: MoveGenMode,
    _warnings: &mut Vec<String>,
) -> Option<CandidateMove> {
    let has_abyssal_mark = ctx
        .parsed
        .mods
        .iter()
        .any(|m| poe2_craft_solver::is_mark_of_the_abyssal_lord(&m.text));
    let has_unrevealed_desecrated = ctx.parsed.mods.iter().any(is_unrevealed_desecrated_mod);
    if (mode.is_continuation() && !has_abyssal_mark)
        || !ctx.is_rare
        || ctx.parsed.corrupted
        || has_unrevealed_desecrated
        || ctx.category == CAT_JEWEL
    {
        return None;
    }
    let is_fractured =
        ctx.parsed.fractured_item || ctx.parsed.mods.iter().any(|m| m.fractured);
    if is_fractured {
        return None;
    }
    let fracturable: Vec<usize> = ctx
        .parsed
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
    if fracturable.len() < 4 {
        return None;
    }
    let pending_mark_cnt = ctx
        .parsed
        .mods
        .iter()
        .filter(|m| is_unrevealed_mod(m) && !is_unrevealed_desecrated_mod(m))
        .count();
    let frac_div = ctx.prices.price_div("Fracturing Orb")?;

    let is_keeper = |idx: usize| -> bool {
        let m = &ctx.parsed.mods[idx];
        m.tier == 1 || ctx.mod_factor(idx) >= 1.25
    };
    let is_weak = |idx: usize| -> bool {
        let (f, seen) = ctx.mod_factor_with_seen(idx);
        MoveContext::is_weak_mod_factor(ctx.parsed.mods[idx].tier, f, seen)
    };
    if !fracturable.iter().copied().any(is_keeper) || !fracturable.iter().copied().any(is_weak) {
        return None;
    }

    let n = fracturable.len();
    let prob = 1.0 / (n as f64);
    let outcomes: Vec<CandidateOutcome> = fracturable
        .iter()
        .map(|&idx| {
            let slot = slot_num_label(ctx.parsed, idx);
            let snip = short_mod_snippet(&ctx.parsed.mods[idx].text);
            CandidateOutcome {
                label: format!("Fracture {slot}: {snip}"),
                prob,
                is_hit: is_keeper(idx),
                synthesized_text: Some(fracture_existing_mod(ctx.item_text, ctx.parsed, idx)),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            }
        })
        .collect();

    let keeper_cnt = fracturable.iter().copied().filter(|&i| is_keeper(i)).count();
    Some(CandidateMove {
        move_id: "fracturing_orb".to_string(),
        short_name: "Fracturing Orb".to_string(),
        action_label: format!(
            "Fracturing Orb (1/{n} locks a modifier permanently — {keeper_cnt}/{n} keeper odds)"
        ),
        badge: "FRACTURE".to_string(),
        target_slot: format!("1/{n} MOD"),
        target_mod: format!("{keeper_cnt}/{n} keepers across {n} fracturable mods"),
        cost_div: round_4dp(frac_div),
        is_zero_risk: false,
        outcomes,
        plan_steps: if pending_mark_cnt > 0 {
            vec![
                format!(
                    "Apply Fracturing Orb (uniform 1/{n} across {n} fracturable explicit mods; excludes {pending_mark_cnt} unrevealed Forgemark/Bloodmark mod(s))"
                ),
                format!(
                    "Locks 1 mod permanently as Fractured, then clicking Reveal at Reforging Bench fractures the {pending_mark_cnt} pending Forgemark/Bloodmark mod(s) too (total {} Fractured mods)",
                    1 + pending_mark_cnt
                ),
            ]
        } else {
            vec![
                format!(
                    "Apply Fracturing Orb (uniform 1/{n} across {n} non-Desecrated explicit mods)"
                ),
                "Locks the chosen modifier permanently as Fractured (blocks future Forgemarks/Bloodvials)"
                    .to_string(),
            ]
        },
        top_mod_odds: Vec::new(),
        ..Default::default()
    })
}

/// Keep a convenience helper on `Side` unused warnings at bay if ever needed.
#[allow(dead_code)]
fn _side_ref(_s: &Side) {}
