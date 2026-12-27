//! The "free Omen of Light" loop: with a full side and all but one mod on it Fractured, a Perfect Essence
//! can only replace the last mod, and a bone can only replace the essence's mod, as often as it takes.

use super::prices::{require_price_div, round_4dp};
use super::rules::{slot_bone_name, slot_num_label};
use super::{CandidateMove, CandidateOutcome, MoveContext, Side, format_top_odds_line, short_mod_snippet};
use poe2_craft_solver::orbs::cheapest_cycle_essence;
use poe2_craft_solver::state::{FLG_FRAC, mod_flags, mod_side};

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
    // An item holds one Desecrated mod, so one elsewhere rules out the bone.
    if parsed.mods.iter().enumerate().any(|(i, m)| i != lone && m.desecrated) {
        return None;
    }
    let desecrated = parsed.mods[lone].desecrated;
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
    let (essence, essence_div) = scrubber(ctx, side, desecrated, warnings)?;
    let cycle_div = round_4dp(essence_div + omen_div + bone_div);

    // The first bone replaces the mod by itself unless it is Desecrated already; the essence clears a miss.
    let cost_div = cycle_div * cycles - if desecrated { 0.0 } else { essence_div };

    let slot = slot_num_label(parsed, lone);
    let odds = format!("unveil 3 choices ({:.1}% hit/cycle, ~{cycles:.1} avg cycles)", hit_prob * 100.0);
    let (craft, mut plan_steps) = if desecrated {
        (
            format!("{essence} -> {omen} + {bone}"),
            vec![
                format!("Apply {essence} to clear {slot} (2 Fractured mods 100% locked)"),
                format!("Apply {omen} + {bone} -> {odds}"),
                "Repeat cycle on miss without needing Omen of Light!".to_string(),
            ],
        )
    } else {
        (
            format!("{omen} + {bone}, repeat with {essence}"),
            vec![
                format!("Apply {omen} + {bone} to replace {slot} (2 Fractured mods 100% locked) -> {odds}"),
                format!("On a miss, apply {essence} to clear {slot}, then repeat without needing Omen of Light!"),
            ],
        )
    };
    plan_steps.extend(format_top_odds_line(&ev));
    let label = format!("{} (~{cycles:.1} cycles @ {cycle_div:.2}d/cyc)", hit.label);
    Some(CandidateMove {
        move_id: format!("cycle_2frac_{}", side.letter.to_ascii_lowercase()),
        short_name: format!("2-Frac {slot} Cycle"),
        action_label: format!("2-Fractured Side Cycle on {slot} ({craft})"),
        badge: "CYCLE".to_string(),
        target_slot: slot,
        target_mod: short_mod_snippet(&parsed.mods[lone].text),
        cost_div: round_4dp(cost_div),
        is_zero_risk: false,
        outcomes: vec![CandidateOutcome::certain(label, hit.synthesized_text.clone())],
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
    })
}

/// The cheapest Perfect Essence or Alloy that adds a mod to this side of this item, and its price in Divines.
///
/// The side is full, so it must remove the one mod that is not Fractured. One that adds to the other side could
/// remove a mod there instead, and one whose mod the item already has a version of cannot be used. A mod that is not `desecrated` is gone by then,
/// because the first bone replaced it.
fn scrubber(
    ctx: &MoveContext,
    side: &Side,
    desecrated: bool,
    warnings: &mut Vec<String>,
) -> Option<(String, f64)> {
    let key = u8::from(!side.is_prefix());
    let state = &ctx.state;
    let lone = (0..usize::from(state.len))
        .find(|&i| mod_side(state.mods[i]) == key && mod_flags(state.mods[i]) & FLG_FRAC == 0)?;
    let caps = ctx.pdb.build_slot_capabilities(&ctx.parsed.slot_key);
    let Some((essence, chaos)) =
        cheapest_cycle_essence(state, &ctx.meta, key, lone, desecrated, &caps, ctx.prices)
    else {
        let msg = format!(
            "No priced Perfect Essence or Alloy adds a {} to this item — 2-Frac Cycle skipped",
            side.title
        );
        if !warnings.contains(&msg) {
            warnings.push(msg);
        }
        return None;
    };
    let cpd = ctx.prices.effective_cpd();
    (cpd.is_finite() && cpd > 0.0).then(|| (essence.name.clone(), round_4dp(chaos / cpd)))
}
