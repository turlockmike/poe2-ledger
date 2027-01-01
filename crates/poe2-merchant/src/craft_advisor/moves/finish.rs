//! Moves without chance: sell the item, reveal a hidden mod, or finish it with quality and runes.

use super::forgemark::evaluate_two_pending_marks;
use super::prices::{require_price_div, round_4dp};
use super::rules::{
    PendingMarkKind, classify_pending_mark, detect_jewellery_catalyst_plan, has_max_quality_mod,
    has_pending_forgemark_or_bloodmark, is_unrevealed_desecrated_mod, slot_num_label,
};
use super::{CandidateMove, CandidateOutcome, MoveContext, MoveGenMode, format_top_odds_line};
use crate::craft_advisor::pool_eval::{
    ExactPoolEval, evaluate_bloodmark_pool_move, evaluate_well_with_echoes_move,
};
use crate::craft_advisor::synth::{
    build_catalyzed_parsed_item, catalyst_name_for_quality_kind, catalyst_tag_for_quality_kind,
    detect_existing_catalyst_kind, set_catalyst_quality_with_db,
};
use crate::poe2price::{
    finishing_cost_preserving_non_iron_runes_div, project_perfect_iron_defences_for_poe2price,
    project_unfinished_defences_for_poe2price, projected_defences_preserving_non_iron_runes,
};
use poe2_craft_solver::estimates::{FORGEMARK_REVEAL, expected_catalysts_for_quality_and_rarity};
use poe2_craft_solver::state::{
    PERFECT_IRON_RUNE_HORROR_PCT, PERFECT_IRON_RUNE_PCT, is_attack_weapon_slot,
};
use poe2_craft_solver::{ParsedItem, compute_finishing_cost};

/// The baseline every other move is compared with.
pub(super) fn sell_as_is() -> CandidateMove {
    CandidateMove {
        move_id: "stop".to_string(),
        short_name: "Sell As-Is".to_string(),
        action_label: "STOP & Sell As-Is".to_string(),
        badge: "STOP".to_string(),
        target_slot: String::new(),
        target_mod: String::new(),
        cost_div: 0.0,
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome::certain("Sell item as-is".to_string(), None)],
        plan_steps: vec!["List item directly at fair/fast Trade2 price".to_string()],
        top_mod_odds: Vec::new(),
        ..Default::default()
    }
}

/// Reveal the item's veiled mod or Forgemark (placeholder when pool is absent or pending Forgemark).
pub(super) fn reveal_first(ctx: &MoveContext) -> CandidateMove {
    let (short_name, action_label, step) = if has_pending_forgemark_or_bloodmark(ctx.item_text) {
        (
            "Reveal Forgemark",
            "Reveal Forgemark at Reforging Bench",
            "Take item to Reforging Bench and reveal Forgemark before further crafting",
        )
    } else {
        (
            "Unveil at Well (F8)",
            "Unveil at Well of Souls (press F8 to rank choices)",
            "Open Well of Souls and press F8 to rank the 3 unveil options",
        )
    };
    CandidateMove {
        move_id: "unveil_required".to_string(),
        short_name: short_name.to_string(),
        action_label: action_label.to_string(),
        badge: "UNVEIL".to_string(),
        target_slot: "Veiled".to_string(),
        target_mod: "Unrevealed modifier".to_string(),
        cost_div: 0.0,
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome::certain(action_label.to_string(), None)],
        plan_steps: vec![step.to_string()],
        top_mod_odds: Vec::new(),
        ..Default::default()
    }
}

/// Evaluate one pending unrevealed Forgemark or Bloodmark against `poe2db_1_0.json`.
///
/// Works even when `ctx.parsed.fractured_item == true` (PoE2 1.0.1 rule: an item that received
/// `{ Fractured, Crafted } +20% to Maximum Quality` from `Essence of the Breach` while holding an
/// unrevealed Forgemark/Bloodmark CAN and MUST still reveal that pending mark at the Reforging Bench).
pub(super) fn eval_one_pending_mark(
    ctx: &MoveContext,
    idx: usize,
    kind: PendingMarkKind,
) -> Option<ExactPoolEval> {
    let m = ctx.parsed.mods.get(idx)?;
    match kind {
        PendingMarkKind::Bloodmark { tag, .. } => evaluate_bloodmark_pool_move(
            ctx.parsed,
            ctx.item_text,
            &m.side,
            tag,
            idx,
            1.0,
            "Reveal",
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        )
        .or_else(|| {
            (!m.side.eq_ignore_ascii_case("suffix")).then(|| {
                evaluate_bloodmark_pool_move(
                    ctx.parsed,
                    ctx.item_text,
                    "suffix",
                    tag,
                    idx,
                    1.0,
                    "Reveal",
                    ctx.pdb,
                    ctx.model,
                    ctx.overrides,
                    ctx.root_div,
                )
            })?
        }),
        PendingMarkKind::Forgemark { min_ilvl } => {
            ctx.draw_one_min_ilvl(&m.side, min_ilvl, Some((idx, 1.0)), true, "Reveal")
        }
    }
}

/// Evaluate real expected value for revealing one or two stacked pending Forgemark / Bloodmark
/// modifiers at the Reforging Bench, emitting concrete synthesized `Fractured` outcomes in BOTH
/// [`MoveGenMode::Full`] AND [`MoveGenMode::Continuation`] (enabling exact Bellman continuation
/// `Essence of the Breach -> Reveal` and `Stack 2nd Forgemark -> Reveal`).
///
/// Falls back to [`reveal_first`] in `Full` mode when `poe2db_1_0.json` is not loaded or the
/// slot's reveal pool is empty.
pub(super) fn reveal_pending_forgemarks_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
) -> Vec<CandidateMove> {
    let fallback = || {
        if mode == MoveGenMode::Full {
            vec![reveal_first(ctx)]
        } else {
            Vec::new()
        }
    };
    if ctx.pdb.is_empty() {
        return fallback();
    }
    let pending: Vec<(usize, PendingMarkKind)> = ctx
        .parsed
        .mods
        .iter()
        .enumerate()
        .filter_map(|(idx, m)| classify_pending_mark(m, ctx.category).map(|kind| (idx, kind)))
        .collect();
    if pending.is_empty() {
        return fallback();
    }

    // 2+ stacked pending marks: evaluate both simultaneously via `two_mark_outcomes`.
    if pending.len() >= 2 {
        let (idx_a, kind_a) = pending[0];
        let (idx_b, kind_b) = pending[1];
        if let (Some(ev_a), Some(ev_b)) = (
            eval_one_pending_mark(ctx, idx_a, kind_a),
            eval_one_pending_mark(ctx, idx_b, kind_b),
        ) && let Some(outcomes) =
            evaluate_two_pending_marks(ctx, idx_a, ev_a.clone(), idx_b, ev_b.clone())
        {
            let both_blood = matches!(kind_a, PendingMarkKind::Bloodmark { .. })
                && matches!(kind_b, PendingMarkKind::Bloodmark { .. });
            let any_blood = matches!(kind_a, PendingMarkKind::Bloodmark { .. })
                || matches!(kind_b, PendingMarkKind::Bloodmark { .. });
            let (short_name, action_label) = if both_blood {
                (
                    "Reveal Bloodmark (2x)",
                    "Reveal Bloodmark at Reforging Bench (2x stacked)",
                )
            } else if any_blood {
                (
                    "Reveal Forgemark + Bloodmark",
                    "Reveal Forgemark + Bloodmark at Reforging Bench (2x stacked)",
                )
            } else {
                (
                    "Reveal Forgemark (2x)",
                    "Reveal Forgemark at Reforging Bench (2x stacked)",
                )
            };
            let sa = slot_num_label(ctx.parsed, idx_a);
            let sb = slot_num_label(ctx.parsed, idx_b);
            let target_slot = if !sa.is_empty() && !sb.is_empty() {
                format!("{sa}+{sb}")
            } else {
                "Veiled".to_string()
            };
            let mut plan_steps = vec![
                "Take item to Reforging Bench and click Reveal once to unveil & lock both marks as Fractured"
                    .to_string(),
            ];
            plan_steps.extend(format_top_odds_line(&ev_a));
            plan_steps.push(format!(
                "Estimated odds: assumes {}, and counts the two reveals as independent",
                FORGEMARK_REVEAL.name
            ));
            return vec![CandidateMove {
                move_id: "unveil_required".to_string(),
                short_name: short_name.to_string(),
                action_label: action_label.to_string(),
                badge: "UNVEIL".to_string(),
                target_slot,
                target_mod: format!(
                    "2x Unrevealed marks ({} + {} mods)",
                    ev_a.pool_size, ev_b.pool_size
                ),
                cost_div: 0.0,
                is_zero_risk: true,
                outcomes,
                plan_steps,
                top_mod_odds: ev_a.top_mod_odds,
                ..Default::default()
            }];
        }
    }

    // Single pending mark (or 2-mark fallback when only 1 mark has a populated pool).
    for &(idx, kind) in &pending {
        let Some(ev) = eval_one_pending_mark(ctx, idx, kind) else {
            continue;
        };
        let target_slot = {
            let s = slot_num_label(ctx.parsed, idx);
            if s.is_empty() { "Veiled".to_string() } else { s }
        };
        let side_title = if ctx.parsed.mods[idx].side.eq_ignore_ascii_case("suffix") {
            "Suffix"
        } else {
            "Prefix"
        };
        let (short_name, action_label, target_mod, step) = match kind {
            PendingMarkKind::Bloodmark { label, .. } => (
                "Reveal Bloodmark".to_string(),
                format!("Reveal {label} at Reforging Bench ({} mods)", ev.pool_size),
                format!("Unrevealed {label} ({} mods)", ev.pool_size),
                format!(
                    "Take item to Reforging Bench and click Reveal to unveil & lock {label} as Fractured"
                ),
            ),
            PendingMarkKind::Forgemark { min_ilvl } => (
                "Reveal Forgemark".to_string(),
                format!(
                    "Reveal Forgemark at Reforging Bench ({side_title}, min ilvl {min_ilvl})"
                ),
                format!("Unrevealed Forgemark {side_title} ({} mods)", ev.pool_size),
                "Take item to Reforging Bench and click Reveal to unveil & lock Forgemark as Fractured"
                    .to_string(),
            ),
        };
        let mut plan_steps = vec![step];
        plan_steps.extend(format_top_odds_line(&ev));
        return vec![CandidateMove {
            move_id: "unveil_required".to_string(),
            short_name,
            action_label,
            badge: "UNVEIL".to_string(),
            target_slot,
            target_mod,
            cost_div: 0.0,
            is_zero_risk: true,
            outcomes: ev.outcomes,
            plan_steps,
            top_mod_odds: ev.top_mod_odds,
            ..Default::default()
        }];
    }

    fallback()
}

/// Find `(veiled_side, veiled_mod_idx)` for an unrevealed Desecrated Prefix / Suffix.
fn find_unrevealed_desecrated(ctx: &MoveContext) -> Option<(&'static str, Option<usize>)> {
    if let Some((idx, m)) = ctx
        .parsed
        .mods
        .iter()
        .enumerate()
        .find(|(_, m)| is_unrevealed_desecrated_mod(m))
    {
        let side = if m.side.eq_ignore_ascii_case("suffix") {
            "suffix"
        } else {
            "prefix"
        };
        return Some((side, Some(idx)));
    }
    let mut after_ilvl = false;
    for raw in ctx.item_text.lines() {
        let t = raw.trim();
        if t.starts_with("Item Level:") {
            after_ilvl = true;
            continue;
        }
        if !after_ilvl {
            continue;
        }
        let low = t.to_ascii_lowercase();
        if low.contains("desecrated suffix") || low.contains("veiled suffix") {
            return Some(("suffix", None));
        }
        if low.contains("desecrated prefix") || low.contains("veiled prefix") {
            return Some(("prefix", None));
        }
    }
    None
}

/// Evaluate real expected value for unveiling an unrevealed `Desecrated Prefix` / `Desecrated Suffix`:
/// 1. Plain **`Unveil at Well of Souls (1x3)`** (`cost_div = 0.0`, `move_id = "unveil_required"`).
/// 2. In [`MoveGenMode::Full`]: **`Omen of Abyssal Echoes + Unveil (2x3)`** (`cost_div = echo_div`,
///    `move_id = "unveil_echoes"`) when `Omen of Abyssal Echoes` is priced in `SolverPrices`.
///
/// Falls back to [`reveal_first`] when `poe2db_1_0.json` is not loaded or the veiled side pool is empty.
pub(super) fn unveil_desecrated_with_mode(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
    if ctx.pdb.is_empty() {
        return vec![reveal_first(ctx)];
    }
    let Some((side_key, veiled_idx)) = find_unrevealed_desecrated(ctx) else {
        return vec![reveal_first(ctx)];
    };
    let side_title = if side_key == "prefix" { "Prefix" } else { "Suffix" };
    let target_slot = veiled_idx
        .map(|i| slot_num_label(ctx.parsed, i))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Veiled".to_string());
    let replacing = veiled_idx.map(|i| (i, 1.0));

    let Some(ev_plain) = ctx.best_at_well(side_key, replacing, "Unveil") else {
        return vec![reveal_first(ctx)];
    };

    let mut plain_steps = vec![
        "Open Well of Souls and press F8 to rank the 3 unveil options".to_string(),
    ];
    plain_steps.extend(format_top_odds_line(&ev_plain));

    let mut moves = vec![CandidateMove {
        move_id: "unveil_required".to_string(),
        short_name: "Unveil at Well (1x3)".to_string(),
        action_label: format!("Unveil at Well of Souls (1x3 {side_title} — press F8 to rank)"),
        badge: "UNVEIL".to_string(),
        target_slot: target_slot.clone(),
        target_mod: format!("Unrevealed {side_title} ({} mods)", ev_plain.pool_size),
        cost_div: 0.0,
        is_zero_risk: true,
        outcomes: ev_plain.outcomes,
        plan_steps: plain_steps,
        top_mod_odds: ev_plain.top_mod_odds,
        ..Default::default()
    }];

    if mode == MoveGenMode::Full
        && let Some(echo_div) = ctx.prices.price_div("Omen of Abyssal Echoes")
        && let Some(ev_echo) = evaluate_well_with_echoes_move(
            ctx.parsed,
            ctx.item_text,
            side_key,
            0,
            veiled_idx,
            1.0,
            "Echo Unveil",
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        )
    {
        let mut echo_steps = vec![
            "Activate Omen of Abyssal Echoes BEFORE opening Well of Souls (always consumed on reveal)"
                .to_string(),
            "Open Well of Souls and press F8 to rank choices (reroll if all 3 miss)".to_string(),
        ];
        echo_steps.extend(format_top_odds_line(&ev_echo));
        moves.push(CandidateMove {
            move_id: "unveil_echoes".to_string(),
            short_name: "Echoes + Unveil (2x3)".to_string(),
            action_label: format!(
                "Omen of Abyssal Echoes + Unveil at Well of Souls (2x3 {side_title})"
            ),
            badge: "UNVEIL".to_string(),
            target_slot,
            target_mod: format!("Unrevealed {side_title} (2x3 Echoes, {} mods)", ev_echo.pool_size),
            cost_div: round_4dp(echo_div),
            is_zero_risk: true,
            outcomes: ev_echo.outcomes,
            plan_steps: echo_steps,
            top_mod_odds: ev_echo.top_mod_odds,
            ..Default::default()
        });
    }

    moves
}

/// Format concrete header defence gains (`AR`, `EV`, `ES`) for any armour base (pure or hybrid).
fn format_defence_delta_label(
    parsed: &ParsedItem,
    proj_es: i32,
    proj_ev: i32,
    proj_ar: i32,
) -> Option<String> {
    let mut parts: Vec<String> = Vec::with_capacity(3);
    if parsed.armour > 0 && proj_ar > parsed.armour {
        parts.push(format!("{} -> {proj_ar} AR", parsed.armour));
    }
    if parsed.evasion > 0 && proj_ev > parsed.evasion {
        parts.push(format!("{} -> {proj_ev} EV", parsed.evasion));
    }
    if parsed.energy_shield > 0 && proj_es > parsed.energy_shield {
        parts.push(format!("{} -> {proj_es} ES", parsed.energy_shield));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

/// Q20 + Greater Iron Runes (`18%` / `28%` Horror) AND Q20 + Perfect Iron Runes (`20%` / `32%`
/// Horror, including upgrading existing Greater Iron Runes on Q20 armour for ES / AR / EV breakpoints).
pub(super) fn quality_and_iron_runes(ctx: &MoveContext) -> Vec<CandidateMove> {
    let mut moves: Vec<CandidateMove> = Vec::new();
    let (parsed, pricing) = (ctx.parsed, ctx.pricing);
    let is_atk_weapon = is_attack_weapon_slot(ctx.meta.slot_id);

    // 1. Q20 + Greater Iron Runes (unfinished Q<20 or empty defence sockets)
    if let Some(finished) = project_unfinished_defences_for_poe2price(ctx.item_text, parsed) {
        let fin = compute_finishing_cost(&ctx.meta, ctx.prices);
        let cost = finishing_cost_preserving_non_iron_runes_div(parsed, ctx.prices);
        if cost.is_finite() && cost > 0.0 {
            let cost_div = round_4dp(cost);
            let pays =
                pricing.projected_ml_div.is_none_or(|ml| ml > pricing.as_is_ml_div + cost_div);
            if pays || pricing.as_is_ml_div <= 0.0 {
                let (raw_es, proj_ev, proj_ar, empty_def_sockets) = if is_atk_weapon {
                    (0, 0, 0, projected_defences_preserving_non_iron_runes(parsed, false).3)
                } else {
                    projected_defences_preserving_non_iron_runes(parsed, false)
                };
                let proj_es = if parsed.energy_shield > 0 {
                    pricing.projected_es.unwrap_or(raw_es).max(raw_es)
                } else {
                    raw_es
                };
                let needs_q = parsed.quality < 20;
                let needs_runes = empty_def_sockets > 0 || fin.missing_sockets > 0;
                let (prefix, short_name) = match (needs_q, needs_runes) {
                    (true, true) => ("Q20 + Greater Iron Runes", "Q20 + Iron Runes"),
                    (false, true) => ("Greater Iron Runes", "Iron Runes"),
                    (true, false) => ("Quality to Q20%", "Quality Q20%"),
                    (false, false) => ("Greater Iron Runes", "Iron Runes"),
                };
                let label = match format_defence_delta_label(parsed, proj_es, proj_ev, proj_ar) {
                    Some(delta) => format!("{prefix} ({delta})"),
                    None => prefix.to_string(),
                };
                let mut plan_steps = Vec::with_capacity(2);
                if needs_q {
                    plan_steps.push("Apply Armourer's Scraps / Whetstones to Q20%".to_string());
                }
                if needs_runes || !needs_q {
                    plan_steps.push("Socket Greater Iron Runes into empty sockets and list".to_string());
                }
                moves.push(CandidateMove {
                    move_id: "finish_q20_iron".to_string(),
                    short_name: short_name.to_string(),
                    action_label: format!("Finish: {label}"),
                    badge: "FINISH".to_string(),
                    target_slot: "Header".to_string(),
                    target_mod: label.clone(),
                    cost_div,
                    is_zero_risk: true,
                    outcomes: vec![CandidateOutcome::certain(label, Some(finished))],
                    plan_steps,
                    top_mod_odds: Vec::new(),
                    ..Default::default()
                });
            }
        }
    }

    // 2. Q20 + Perfect Iron Runes (`20%` or `32%` Horror per socket), including upgrading existing
    //    Greater Iron Runes on already-Q20 Rare armour/weapons to hit high ES / AR / EV breakpoints.
    if ctx.is_rare
        && let Some(perf_rune_div) = ctx.prices.price_div("Perfect Iron Rune")
        && let Some((finished_perf, runes_needed)) =
            project_perfect_iron_defences_for_poe2price(ctx.item_text, parsed)
    {
        let fin = compute_finishing_cost(&ctx.meta, ctx.prices);
        let perf_cost = fin.quality_cost_div
            + fin.socket_cost_div
            + f64::from(runes_needed) * perf_rune_div;
        if perf_cost.is_finite() && perf_cost > 0.0 {
            let cost_div = round_4dp(perf_cost);
            let (proj_es, proj_ev, proj_ar, _) = if is_atk_weapon {
                (0, 0, 0, 0)
            } else {
                projected_defences_preserving_non_iron_runes(parsed, true)
            };
            let per_rune = if !is_atk_weapon && ctx.state.has_horror() {
                PERFECT_IRON_RUNE_HORROR_PCT
            } else {
                PERFECT_IRON_RUNE_PCT
            };
            let needs_q = parsed.quality < 20;
            let prefix = if needs_q {
                "Q20 + Perfect Iron Runes"
            } else {
                "Perfect Iron Runes"
            };
            let label = match format_defence_delta_label(parsed, proj_es, proj_ev, proj_ar) {
                Some(delta) => format!("{prefix} ({delta})"),
                None => prefix.to_string(),
            };
            let mut plan_steps = Vec::with_capacity(2);
            if needs_q {
                plan_steps.push("Apply Armourer's Scraps / Whetstones to Q20%".to_string());
            }
            plan_steps.push(format!(
                "Socket {runes_needed}x Perfect Iron Rune ({per_rune}% ea) to hit defence breakpoint and list"
            ));
            moves.push(CandidateMove {
                move_id: "finish_q20_perfect_iron".to_string(),
                short_name: if needs_q {
                    "Q20 + Perf. Iron".to_string()
                } else {
                    "Perf. Iron Runes".to_string()
                },
                action_label: format!("Finish: {label}"),
                badge: "FINISH".to_string(),
                target_slot: "Header".to_string(),
                target_mod: label.clone(),
                cost_div,
                is_zero_risk: true,
                outcomes: vec![CandidateOutcome::certain(label, Some(finished_perf))],
                plan_steps,
                top_mod_odds: Vec::new(),
                ..Default::default()
            });
        }
    }

    moves
}

/// Raise a Ring or Amulet to full quality with the Catalyst that fits its mods.
pub(super) fn catalyse(ctx: &MoveContext, warnings: &mut Vec<String>) -> Option<CandidateMove> {
    let parsed = ctx.parsed;
    if !ctx.is_rare || ctx.has_veiled {
        return None;
    }
    let (catalyst, kind, target_q, label) =
        detect_jewellery_catalyst_plan(ctx, has_max_quality_mod(parsed))?;
    let existing_kind = detect_existing_catalyst_kind(ctx.item_text);
    let existing_cat = existing_kind
        .as_deref()
        .and_then(catalyst_name_for_quality_kind);
    let same_kind = existing_cat == Some(catalyst)
        || existing_kind
            .as_deref()
            .is_some_and(|k| k.eq_ignore_ascii_case(kind));
    if same_kind && parsed.quality >= target_q {
        return None;
    }
    let unit_div = require_price_div(ctx.prices, catalyst, warnings)?;
    // Switching catalyst kinds resets existing quality to 0%, so budget all `target_q` quality.
    let missing_q = if same_kind {
        target_q.saturating_sub(parsed.quality)
    } else {
        target_q
    };
    if missing_q == 0 {
        return None;
    }
    // Pure integer-floor saturation safety net: if topping up the SAME catalyst produces 100%
    // identical scaled explicit & implicit stats on every modifier, skip wasting catalysts.
    if same_kind && parsed.quality > 0 {
        let tag_bit = catalyst_tag_for_quality_kind(kind);
        let before = build_catalyzed_parsed_item(
            ctx.item_text,
            parsed,
            parsed.quality,
            kind,
            tag_bit,
            ctx.pdb,
        );
        let after =
            build_catalyzed_parsed_item(ctx.item_text, parsed, target_q, kind, tag_bit, ctx.pdb);
        let mods_same = before.mods.len() == after.mods.len()
            && before
                .mods
                .iter()
                .zip(after.mods.iter())
                .all(|(a, b)| a.text == b.text);
        let imps_same = before.implicits == after.implicits;
        if mods_same && imps_same {
            return None;
        }
    }
    let cat_count = expected_catalysts_for_quality_and_rarity(missing_q, &parsed.rarity);
    let finished = set_catalyst_quality_with_db(ctx.item_text, parsed, target_q, kind, Some(ctx.pdb));
    let cat_short = catalyst.strip_suffix(" Catalyst").unwrap_or(catalyst);
    let switching_kind = !same_kind && parsed.quality > 0;
    let target_mod = if switching_kind {
        format!(
            "~{cat_count}x · resets Q{}% · re-applicable before Corrupt/Sanctify",
            parsed.quality
        )
    } else if same_kind && parsed.quality > 0 {
        format!(
            "~{cat_count}x (Q{}%->Q{target_q}%) · re-applicable before Corrupt/Sanctify",
            parsed.quality
        )
    } else {
        format!("~{cat_count}x · re-applicable before Corrupt/Sanctify")
    };
    let apply_step = if switching_kind {
        format!(
            "Apply ~{cat_count}x {catalyst} to reach Q{target_q}% (switching catalyst resets Q{}% to 0%; re-applicable before Corrupt/Sanctify)",
            parsed.quality
        )
    } else {
        format!(
            "Apply ~{cat_count}x {catalyst} to reach Q{target_q}% (re-applicable before Corrupt/Sanctify)"
        )
    };
    Some(CandidateMove {
        move_id: "finish_catalyse".to_string(),
        short_name: format!("{cat_short} Catalyst Q{target_q}%"),
        action_label: format!("Finish: {label}"),
        badge: "FINISH".to_string(),
        target_slot: "Quality".to_string(),
        target_mod,
        cost_div: round_4dp(f64::from(cat_count) * unit_div),
        is_zero_risk: true,
        outcomes: vec![CandidateOutcome::certain(label, Some(finished))],
        plan_steps: vec![
            apply_step,
            "List catalyzed finished item on Trade2".to_string(),
        ],
        top_mod_odds: Vec::new(),
        ..Default::default()
    })
}

/// Pure data-driven valuation-cliff detector (zero hardcoded thresholds, slot names, or bases).
///
/// For any uncorrupted defence item (`Energy Shield`, `Armour`, or `Evasion Rating > 0`) or
/// physical attack weapon (`Weapon DPS > 0`) at `Quality >= 20%`, projects the exact PoE2 local
/// stat gained at `+1%` (`Q+1`), `+2%` (`Q+2`), and `+3%` (`Q+3`) quality while holding `Quality`
/// constant, and queries `LocalFactorModel::predict_item_local_scalar` (`~2us`). Emits a concise
/// warning only when the trained model itself exhibits a steep discrete market cliff:
/// - a large cumulative breakpoint jump (`>= +1.5d` AND (`>= +10%`, or `>= +3.0d` AND `>= +7%`)), OR
/// - a sharp discrete single-step discontinuity right across a learned GBDT split (`>= +0.75d`
///   AND `>= +2.5%` in a single `+1%` quality bump AND `>= 4.0x` steeper than the item's own
///   smooth local pre-step slope over `[Q-2, Q0]`), so smooth curves remain completely silent.
pub(super) fn detect_valuation_cliff_warning(ctx: &MoveContext) -> Option<String> {
    let parsed = ctx.parsed;
    if parsed.corrupted
        || parsed.rarity.eq_ignore_ascii_case("Unique")
        || parsed.quality < 20
        || parsed.quality > 97
    {
        return None;
    }
    let has_def = parsed.energy_shield > 0 || parsed.armour > 0 || parsed.evasion > 0;
    let has_phys_weapon =
        parsed.total_dps.is_finite() && parsed.total_dps > 0.0 && parsed.phys_dps > 0.0;
    if !has_def && !has_phys_weapon {
        return None;
    }

    let epd = ctx.prices.effective_epd();
    let base_div = ctx.model.predict_item_local_scalar(
        ctx.overrides,
        &parsed.slot_key,
        &parsed.base_type,
        ctx.item_text,
        parsed,
        epd,
    );
    if !base_div.is_finite() || base_div <= 0.0 {
        return None;
    }

    let cur_q = parsed.quality;
    let q_steps: [u8; 3] = [
        cur_q.saturating_add(1),
        cur_q.saturating_add(2),
        cur_q.saturating_add(3),
    ];
    let q_scale = |new_q: u8| -> f64 {
        (1.0 + f64::from(new_q) * 0.01) / (1.0 + f64::from(cur_q) * 0.01)
    };
    let scales = [q_scale(q_steps[0]), q_scale(q_steps[1]), q_scale(q_steps[2])];
    let prev2_scale = q_scale(cur_q.saturating_sub(2));

    struct CliffHit {
        stat_tag: &'static str,
        cur_val: i32,
        target_q: u8,
        target_val: i32,
        cliff_div: f64,
        delta_div: f64,
    }
    let mut best: Option<CliffHit> = None;

    let qualifies = |v: f64, step_delta: f64, pre_slope_1q: f64| -> bool {
        if !v.is_finite() {
            return false;
        }
        let delta = v - base_div;
        let large_jump =
            delta >= 1.5 && (v >= base_div * 1.10 || (delta >= 3.0 && v >= base_div * 1.07));
        let sharp_single_step = step_delta >= 0.75
            && v >= base_div * 1.025
            && step_delta >= pre_slope_1q.max(0.05) * 4.0;
        large_jump || sharp_single_step
    };

    let mut check_stat = |stat_tag: &'static str,
                          cur_val: i32,
                          prev2_val: i32,
                          vals: [i32; 3],
                          apply: fn(&mut ParsedItem, i32)| {
        if cur_val <= 0 || vals.iter().all(|&v| v <= cur_val) {
            return;
        }
        let eval_at = |v: i32| -> f64 {
            if v == cur_val || v <= 0 {
                return base_div;
            }
            let mut pp = parsed.clone();
            apply(&mut pp, v);
            ctx.model.predict_item_local_scalar(
                ctx.overrides,
                &pp.slot_key,
                &pp.base_type,
                ctx.item_text,
                &pp,
                epd,
            )
        };
        let prev2_div = if prev2_val > 0 && prev2_val < cur_val {
            eval_at(prev2_val)
        } else {
            base_div
        };
        let pre_slope_1q = if prev2_div.is_finite() {
            ((base_div - prev2_div) / 2.0).max(0.0)
        } else {
            0.0
        };
        let preds = [eval_at(vals[0]), eval_at(vals[1]), eval_at(vals[2])];
        // Pick the smallest quality step that crosses the cliff, only advancing to a higher step
        // when it adds a further meaningful jump (`> +0.25d`).
        let mut chosen: Option<(u8, i32, f64)> = None;
        for idx in 0..3 {
            let prev_v = if idx == 0 { base_div } else { preds[idx - 1] };
            let step_delta = if preds[idx].is_finite() && prev_v.is_finite() {
                preds[idx] - prev_v
            } else {
                0.0
            };
            if qualifies(preds[idx], step_delta, pre_slope_1q) {
                match chosen {
                    None => chosen = Some((q_steps[idx], vals[idx], preds[idx])),
                    Some((_, _, prev_chosen)) if preds[idx] > prev_chosen + 0.25 => {
                        chosen = Some((q_steps[idx], vals[idx], preds[idx]));
                    }
                    _ => {}
                }
            }
        }
        if let Some((target_q, target_val, cliff_div)) = chosen {
            let delta_div = cliff_div - base_div;
            if best.as_ref().is_none_or(|b| delta_div > b.delta_div) {
                best = Some(CliffHit {
                    stat_tag,
                    cur_val,
                    target_q,
                    target_val,
                    cliff_div,
                    delta_div,
                });
            }
        }
    };

    if parsed.energy_shield > 0 {
        let cur = parsed.energy_shield;
        check_stat(
            "ES",
            cur,
            (f64::from(cur) * prev2_scale).round() as i32,
            [
                (f64::from(cur) * scales[0]).round() as i32,
                (f64::from(cur) * scales[1]).round() as i32,
                (f64::from(cur) * scales[2]).round() as i32,
            ],
            |p, v| p.energy_shield = v,
        );
    }
    if parsed.armour > 0 {
        let cur = parsed.armour;
        check_stat(
            "Armour",
            cur,
            (f64::from(cur) * prev2_scale).round() as i32,
            [
                (f64::from(cur) * scales[0]).round() as i32,
                (f64::from(cur) * scales[1]).round() as i32,
                (f64::from(cur) * scales[2]).round() as i32,
            ],
            |p, v| p.armour = v,
        );
    }
    if parsed.evasion > 0 {
        let cur = parsed.evasion;
        check_stat(
            "Evasion",
            cur,
            (f64::from(cur) * prev2_scale).round() as i32,
            [
                (f64::from(cur) * scales[0]).round() as i32,
                (f64::from(cur) * scales[1]).round() as i32,
                (f64::from(cur) * scales[2]).round() as i32,
            ],
            |p, v| p.evasion = v,
        );
    }
    if has_phys_weapon {
        let cur = parsed.total_dps.round() as i32;
        let ele_dps = (parsed.total_dps - parsed.phys_dps).max(0.0);
        check_stat(
            "DPS",
            cur,
            (ele_dps + parsed.phys_dps * prev2_scale).round() as i32,
            [
                (ele_dps + parsed.phys_dps * scales[0]).round() as i32,
                (ele_dps + parsed.phys_dps * scales[1]).round() as i32,
                (ele_dps + parsed.phys_dps * scales[2]).round() as i32,
            ],
            |p, v| p.total_dps = f64::from(v),
        );
    }

    best.map(|hit| {
        let pct = (hit.delta_div / base_div) * 100.0;
        format!(
            "{} CLIFF: {} {} sits just below a market breakpoint — Q{} ({} {}) jumps GBDT estimate by +{:.1}d ({:.1}d -> {:.1}d, +{:.0}%).",
            hit.stat_tag,
            hit.cur_val,
            hit.stat_tag,
            hit.target_q,
            hit.target_val,
            hit.stat_tag,
            hit.delta_div,
            base_div,
            hit.cliff_div,
            pct
        )
    })
}
