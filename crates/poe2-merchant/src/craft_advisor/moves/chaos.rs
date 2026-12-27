//! Omen of Whittling + Greater Chaos Orb: replace the mod with the lowest item level.

use super::prices::{require_price_div, round_4dp};
use super::rules::{slot_num_label, whittling_targets};
use super::{CandidateMove, MoveContext, format_top_odds_line, short_mod_snippet};
use crate::craft_advisor::pool_eval::evaluate_replacement_move;

/// Only offered when every unfractured mod has a known item level, so that the target is certain, and only
/// if no possible target is worth keeping. Equally low mods are removed at random.
pub(super) fn whittle(ctx: &MoveContext, warnings: &mut Vec<String>) -> Option<CandidateMove> {
    let mods = &ctx.parsed.mods;
    if ctx.pricing.fair_div < 2.0 {
        return None;
    }
    let targets: Vec<(usize, f64)> =
        whittling_targets(ctx.parsed).into_iter().map(|i| (i, ctx.mod_factor(i))).collect();
    let &(first, _) = targets.first()?;
    if targets.iter().any(|&(i, factor)| mods[i].crafted || factor > 1.25) {
        return None;
    }
    // Ask for both prices before giving up, so that every missing one is reported.
    let omen_div = require_price_div(ctx.prices, "Omen of Whittling", warnings);
    let orb_div = require_price_div(ctx.prices, "Greater Chaos Orb", warnings);
    let cost_div = round_4dp(omen_div? + orb_div?);
    let ev = evaluate_replacement_move(
        ctx.parsed,
        ctx.item_text,
        &targets,
        35,
        "Whittle hit",
        ctx.pdb,
        ctx.model,
        ctx.overrides,
        ctx.root_div,
    )?;
    let ilvl = mods[first].ilvl;
    let each = |f: &dyn Fn(usize) -> String| {
        targets.iter().map(|&(i, _)| f(i)).collect::<Vec<_>>().join(" or ")
    };
    let slot = each(&|i| slot_num_label(ctx.parsed, i));
    let target = each(&|i| short_mod_snippet(&mods[i].text));
    let mut plan_steps = vec![
        format!("Verify in-game Whittling highlight targets {slot} (ilvl {ilvl} {target})"),
        "Apply Omen of Whittling + Greater Chaos Orb (min ilvl 35)".to_string(),
    ];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: "whittle_greater_chaos".to_string(),
        short_name: "Whittle + Gr. Chaos".to_string(),
        action_label: format!("Omen of Whittling + Greater Chaos on {slot} (ilvl {ilvl}: {target})"),
        badge: "WHITTLE".to_string(),
        target_slot: slot,
        target_mod: target,
        cost_div,
        is_zero_risk: false,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
    })
}

/// On a Fractured Rare with exactly ONE unfractured mod (e.g., 2-mod Fractured base:
/// `[Fractured] T1 Flat Lightning` + `1 junk mod`), Chaos Orb / Greater Chaos Orb 100%
/// deterministically rerolls ONLY that single unfractured mod at 0% risk to Fractured mod(s).
pub(super) fn fractured_lone_mod_chaos(
    ctx: &MoveContext,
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

    for (move_id, short_name, orb_name, min_ilvl) in [
        ("chaos_frac_lone", "Chaos Spam (0% risk)", "Chaos Orb", 0u8),
        ("greater_chaos_frac_lone", "Gr. Chaos (0% risk)", "Greater Chaos Orb", 35u8),
    ] {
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
        });
    }
    moves
}
