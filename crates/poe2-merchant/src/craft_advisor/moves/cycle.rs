//! The "free Omen of Light" loop: with a full side and all but one mod on it Fractured, a Perfect Essence
//! can only replace the last mod, and a bone can only replace the essence's mod, as often as it takes.

use super::prices::{cheapest_perfect_essence_div, require_price_div, round_4dp};
use super::rules::{slot_bone_name, slot_num_label};
use super::{CandidateMove, CandidateOutcome, MoveContext, Side, format_top_odds_line, short_mod_snippet};

pub(super) fn two_fractured_sides(ctx: &MoveContext, warnings: &mut Vec<String>) -> Vec<CandidateMove> {
    ctx.sides().into_iter().filter_map(|(side, _)| cycle(ctx, side, warnings)).collect()
}

fn cycle(ctx: &MoveContext, side: &Side, warnings: &mut Vec<String>) -> Option<CandidateMove> {
    let parsed = ctx.parsed;
    let &[lone] = &side.unfractured[..] else {
        return None;
    };
    if side.count() != side.max {
        return None;
    }
    let other_mod_crafted = parsed.mods.iter().enumerate().any(|(i, m)| i != lone && m.crafted);
    if other_mod_crafted && ctx.crafted_cap <= 1 {
        return None;
    }
    let factor = ctx.mod_factor(lone);
    if parsed.mods[lone].tier == 1 && factor >= 1.5 {
        return None;
    }

    let ev = ctx.best_at_well(side.key, Some((lone, factor)), "Cycle hit")?;
    // Strictly an actual hit, never a miss, and never one so unlikely that the loop would not end.
    let hit = ev.outcomes.iter().find(|o| o.is_hit && o.prob >= 0.005)?;
    let hit_prob = hit.prob.min(1.0);
    let cycles = 1.0 / hit_prob;

    let (bone, omen) = (slot_bone_name(ctx.category), side.necromancy_omen());
    let bone_div = require_price_div(ctx.prices, bone, warnings)?;
    let omen_div = require_price_div(ctx.prices, omen, warnings)?;
    let (essence, essence_div) = cheapest_perfect_essence_div(ctx.prices, warnings)?;
    let cycle_div = round_4dp(essence_div + omen_div + bone_div);

    let slot = slot_num_label(parsed, lone);
    let mut plan_steps = vec![
        format!("Apply {essence} to clear {slot} (2 Fractured mods 100% locked)"),
        format!(
            "Apply {omen} + {bone} -> unveil 3 choices ({:.1}% hit/cycle, ~{cycles:.1} avg cycles)",
            hit_prob * 100.0
        ),
        "Repeat cycle on miss without needing Omen of Light!".to_string(),
    ];
    plan_steps.extend(format_top_odds_line(&ev));
    let label = format!("{} (~{cycles:.1} cycles @ {cycle_div:.2}d/cyc)", hit.label);
    Some(CandidateMove {
        move_id: format!("cycle_2frac_{}", side.letter.to_ascii_lowercase()),
        short_name: format!("2-Frac {slot} Cycle"),
        action_label: format!("2-Fractured Side Cycle on {slot} ({essence} -> {omen} + {bone})"),
        badge: "CYCLE".to_string(),
        target_slot: slot,
        target_mod: short_mod_snippet(&parsed.mods[lone].text),
        cost_div: round_4dp(cycle_div * cycles),
        is_zero_risk: false,
        outcomes: vec![CandidateOutcome::certain(label, hit.synthesized_text.clone())],
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
    })
}
