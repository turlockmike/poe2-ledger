//! Essence of the Breach and Essence of Horror: remove a random mod of one side and add a fixed one.

use super::prices::{require_price_div, round_4dp};
use super::rules::{detect_jewellery_catalyst_plan, has_horror_mod, has_max_quality_mod, slot_num_label};
use super::{CandidateMove, CandidateOutcome, MoveContext, OutcomeAlgebra, Side, short_mod_snippet};
use crate::craft_advisor::synth::{
    BREACH_MAX_QUALITY_MOD_TEXT, add_horror_and_project_runes, remove_mod_and_add, set_catalyst_quality,
};
use poe2_craft_solver::compute_finishing_cost;
use poe2_craft_solver::state::{SLOT_AMULET, SLOT_BOOTS, SLOT_GLOVES, SLOT_HELMET, SLOT_RING};

/// One outcome for each mod of `side` the essence can remove, all equally likely, and whether the move is
/// free of risk: it can only remove one mod, and that mod adds next to nothing.
///
/// `label` gets the removed mod and the mods that stay, `text` the index of the removed mod.
fn removals(
    ctx: &MoveContext,
    side: &Side,
    extra_cost_div: f64,
    label: impl Fn(&str, &str) -> String,
    text: impl Fn(usize) -> String,
) -> (Vec<CandidateOutcome>, bool) {
    let targets = &side.unfractured;
    let snippet = |i: usize| short_mod_snippet(&ctx.parsed.mods[i].text);
    let factors: Vec<f64> = targets.iter().map(|&i| ctx.mod_factor(i)).collect();
    // Only the removal of the weakest mod is priced, the others follow from its price and their factors.
    let weakest = (0..factors.len()).min_by(|&a, &b| factors[a].total_cmp(&factors[b])).unwrap_or(0);
    let use_anchor = !ctx.mod_factors.is_empty() && targets.len() >= 2;
    let outcomes = targets
        .iter()
        .zip(&factors)
        .enumerate()
        .map(|(pos, (&removed, &factor))| {
            let kept: Vec<String> = side.held.iter().filter(|&&j| j != removed).map(|&j| snippet(j)).collect();
            CandidateOutcome {
                label: label(&snippet(removed), &kept.join(" + ")),
                prob: 1.0 / targets.len() as f64,
                is_hit: factor <= 1.25,
                synthesized_text: Some(text(removed)),
                extra_cost_div,
                fixed_value_div: None,
                algebra: (use_anchor && pos != weakest).then(|| OutcomeAlgebra::RelativeToAnchor {
                    anchor_outcome_idx: weakest,
                    anchor_removed_factor: factors[weakest],
                    this_removed_factor: factor,
                }),
            }
        })
        .collect();
    (outcomes, targets.len() == 1 && factors[0] <= 1.15)
}

/// The slot an essence removes from, or `RAND_P` / `RAND_S` when it picks one of several mods.
fn removal_slot(ctx: &MoveContext, side: &Side) -> String {
    match side.unfractured[..] {
        [only] => slot_num_label(ctx.parsed, only),
        _ => format!("RAND_{}", side.letter),
    }
}

/// Such as `Removes 1 of 2 unfractured Prefixes`.
fn removes_one_of(side: &Side) -> String {
    let n = side.unfractured.len();
    format!("Removes 1 of {n} unfractured {}{}", side.title, if n == 1 { "" } else { "es" })
}

/// Essence of the Breach, and an Omen of Sinistral Crystallisation only if there is a free prefix slot.
///
/// Verified PoE2 1.0 game rule: legal on Rings & Amulets even when already Fractured as long as the
/// crafted cap is open and at least one unfractured prefix exists.
pub(super) fn breach(ctx: &MoveContext, warnings: &mut Vec<String>) -> Option<CandidateMove> {
    let (parsed, side) = (ctx.parsed, &ctx.prefixes);
    if ctx.is_crafted_full
        || has_max_quality_mod(parsed)
        || !matches!(ctx.slot_id, SLOT_RING | SLOT_AMULET)
        || side.unfractured.is_empty()
    {
        return None;
    }
    let (catalyst, kind, target_q, target_label) = detect_jewellery_catalyst_plan(parsed, ctx.slot_id, true)?;
    let needs_omen = side.open_slots() > 0 && !ctx.suffixes.unfractured.is_empty();
    // Ask for every price before giving up, so that every missing one is reported.
    let breach_div = require_price_div(ctx.prices, "Essence of the Breach", warnings);
    let omen_div = if needs_omen {
        require_price_div(ctx.prices, "Omen of Sinistral Crystallisation", warnings)
    } else {
        Some(0.0)
    };
    let catalyst_div = require_price_div(ctx.prices, catalyst, warnings);
    let (breach_div, omen_div, catalyst_div) = (breach_div?, omen_div?, catalyst_div?);

    let missing_q = target_q.saturating_sub(parsed.quality);
    let (outcomes, is_zero_risk) = removals(
        ctx,
        side,
        round_4dp(f64::from(missing_q) * catalyst_div),
        |removed, kept| {
            if kept.is_empty() {
                format!("Breach deletes {removed} -> {target_label}")
            } else {
                format!("Breach deletes {removed} (keeps {kept} -> Q{target_q})")
            }
        },
        |removed| {
            let added = remove_mod_and_add(
                ctx.item_text,
                parsed,
                Some(removed),
                Some(BREACH_MAX_QUALITY_MOD_TEXT),
                true,
                true,
                false,
            );
            match poe2_craft_solver::parse_poe2_item(&added, ctx.pdb) {
                Ok(item) => set_catalyst_quality(&added, &item, target_q, kind),
                Err(_) => added,
            }
        },
    );
    let (short_name, action_label, step) = if needs_omen {
        (
            "Sinistral Cryst + Breach",
            "Omen of Sinistral Crystallisation + Essence of the Breach",
            "Activate Omen of Sinistral Crystallisation so Breach removes a Prefix (protects Suffixes)",
        )
    } else {
        (
            "Essence of the Breach",
            "Essence of the Breach (0 Omen — 3/3 Prefixes full)",
            "Apply Essence of the Breach directly (3/3 Prefixes full -> 0 Omen needed)",
        )
    };
    Some(CandidateMove {
        move_id: "essence_breach".to_string(),
        short_name: short_name.to_string(),
        action_label: action_label.to_string(),
        badge: "BREACH".to_string(),
        target_slot: removal_slot(ctx, side),
        target_mod: format!("{} -> +20% Max Quality", removes_one_of(side)),
        cost_div: round_4dp(breach_div + omen_div),
        is_zero_risk,
        outcomes,
        plan_steps: vec![
            step.to_string(),
            format!("Apply ~{missing_q}x {catalyst} to reach Q{target_q}% ({target_label})"),
        ],
        top_mod_odds: Vec::new(),
    })
}

/// Essence of Horror, and an Omen of Dextral Crystallisation only if there is a free suffix slot.
pub(super) fn horror(ctx: &MoveContext, warnings: &mut Vec<String>) -> Option<CandidateMove> {
    let (parsed, side) = (ctx.parsed, &ctx.suffixes);
    if ctx.is_crafted_full
        || has_horror_mod(parsed)
        || parsed.sockets < 2
        || !matches!(ctx.slot_id, SLOT_GLOVES | SLOT_BOOTS | SLOT_HELMET)
        || side.unfractured.is_empty()
    {
        return None;
    }
    let needs_omen = side.open_slots() > 0 && !ctx.prefixes.unfractured.is_empty();
    // Ask for every price before giving up, so that every missing one is reported.
    let horror_div = require_price_div(ctx.prices, "Essence of Horror", warnings);
    let omen_div = if needs_omen {
        require_price_div(ctx.prices, "Omen of Dextral Crystallisation", warnings)
    } else {
        Some(0.0)
    };
    let (horror_div, omen_div) = (horror_div?, omen_div?);

    let (outcomes, is_zero_risk) = removals(
        ctx,
        side,
        round_4dp(compute_finishing_cost(&ctx.meta, ctx.prices).total_div),
        |removed, kept| {
            if kept.is_empty() {
                format!("Horror deletes {removed} (Q20 + 2x Iron)")
            } else {
                format!("Horror deletes {removed} (keeps {kept})")
            }
        },
        |removed| add_horror_and_project_runes(ctx.item_text, parsed, Some(removed)),
    );
    let (short_name, action_label, step) = if needs_omen {
        (
            "Dextral Cryst + Horror",
            "Omen of Dextral Crystallisation + Essence of Horror",
            "Activate Omen of Dextral Crystallisation so Horror removes a Suffix (protects Prefixes)",
        )
    } else {
        (
            "Essence of Horror",
            "Essence of Horror (0 Omen — 3/3 Suffixes full)",
            "Apply Essence of Horror directly (3/3 Suffixes full -> 0 Omen needed)",
        )
    };
    Some(CandidateMove {
        move_id: "essence_horror".to_string(),
        short_name: short_name.to_string(),
        action_label: action_label.to_string(),
        badge: "HORROR".to_string(),
        target_slot: removal_slot(ctx, side),
        target_mod: format!("{} -> 60% Augment Effect", removes_one_of(side)),
        cost_div: round_4dp(horror_div + omen_div),
        is_zero_risk,
        outcomes,
        plan_steps: vec![
            step.to_string(),
            "Quality to Q20% and socket 2x Greater Iron Runes (58% ES/AR/EV)".to_string(),
        ],
        top_mod_odds: Vec::new(),
    })
}
