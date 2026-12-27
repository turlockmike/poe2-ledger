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
