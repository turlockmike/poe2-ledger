//! The "free Omen of Light" loop: with `max - 1` mods on a side Fractured (either full with 1
//! unfractured mod, OR with the final slot open!), a Perfect Essence can only replace the lone
//! unfractured mod once filled, and a bone can only replace the essence's mod, as often as it takes.

use super::prices::{require_price_div, round_4dp};
use super::rules::{slot_bone_name, slot_num_label};
use super::{CandidateMove, CandidateOutcome, MoveContext, Side, format_top_odds_line, short_mod_snippet};
use poe2_craft_solver::orbs::cheapest_cycle_essence;
use poe2_craft_solver::state::{FLG_FRAC, mod_flags, mod_side};

pub(super) fn two_fractured_sides(ctx: &MoveContext, warnings: &mut Vec<String>) -> Vec<CandidateMove> {
    ctx.sides()
        .into_iter()
        .filter_map(|(side, other)| cycle(ctx, side, other, warnings))
        .collect()
}

fn cycle(
    ctx: &MoveContext,
    side: &Side,
    other: &Side,
    warnings: &mut Vec<String>,
) -> Option<CandidateMove> {
    let parsed = ctx.parsed;
    let (lone_opt, desecrated, ev, slot, target_mod) =
        if side.count() == side.max && side.unfractured.len() == 1 {
            let lone = side.unfractured[0];
            let other_crafted = parsed
                .mods
                .iter()
                .enumerate()
                .filter(|&(i, m)| i != lone && m.crafted)
                .count() as u8;
            if other_crafted >= ctx.crafted_cap {
                return None;
            }
            // An item holds one Desecrated mod, so one elsewhere rules out the bone.
            if parsed.mods.iter().enumerate().any(|(i, m)| i != lone && m.desecrated) {
                return None;
            }
            let factor = ctx.mod_factor(lone);
            if parsed.mods[lone].tier == 1 && factor >= 1.5 {
                return None;
            }
            let ev = ctx.best_at_well(side.key, Some((lone, factor)), "Cycle hit")?;
            let slot = slot_num_label(parsed, lone);
            let target_mod = short_mod_snippet(&parsed.mods[lone].text);
            (Some(lone), parsed.mods[lone].desecrated, ev, slot, target_mod)
        } else if side.open_slots() == 1 && side.unfractured.is_empty() && !side.held.is_empty() {
            // `max - 1` Fractured mods on `side` + 1 Open slot: first bone fills the open slot,
            // and any miss turns `side` into a full `max - 1` Fractured + 1 Desecrated side ready
            // for free Essence <-> Bone cycling!
            if ctx.is_crafted_full {
                return None;
            }
            if parsed.mods.iter().any(|m| m.desecrated) {
                return None;
            }
            let ev = ctx.best_at_well(side.key, None, "Cycle hit")?;
            let slot = side.next_slot();
            let target_mod = format!("Open {}", side.title);
            (None, false, ev, slot, target_mod)
        } else {
            return None;
        };

    // Strictly an actual hit, never a miss, and never one so unlikely that the loop would not end.
    let hit = ev.outcomes.iter().find(|o| o.is_hit && o.prob >= 0.005)?;
    let hit_prob = hit.prob.min(1.0);
    let cycles = 1.0 / hit_prob;

    let (bone, omen) = (slot_bone_name(ctx.category), side.necromancy_omen());
    let bone_div = require_price_div(ctx.prices, bone, warnings)?;
    let omen_div = require_price_div(ctx.prices, omen, warnings)?;
    let (essence, essence_div) = scrubber(ctx, side, lone_opt.is_none(), desecrated, warnings)?;
    let repeat_cycle_div = round_4dp(essence_div + omen_div + bone_div);

    let (cost_div, craft, mut plan_steps) = if lone_opt.is_none() {
        let first_omen_div = if other.open_slots() > 0 { omen_div } else { 0.0 };
        let first_shot_div = round_4dp(first_omen_div + bone_div);
        let total_cost = first_shot_div + (cycles - 1.0).max(0.0) * repeat_cycle_div;
        let odds = format!("unveil 3 choices ({:.1}% hit/cycle, ~{cycles:.1} avg cycles)", hit_prob * 100.0);
        if other.open_slots() > 0 {
            (
                total_cost,
                format!("{omen} + {bone}, repeat with {essence}"),
                vec![
                    format!(
                        "Apply {omen} + {bone} into open {slot} (2 Fractured mods 100% locked) -> {odds}"
                    ),
                    format!(
                        "On a miss, apply {essence} to clear {slot}, then repeat {omen} + {bone} without needing Omen of Light!"
                    ),
                ],
            )
        } else {
            (
                total_cost,
                format!("{bone} (0 Omen 1st shot), repeat with {essence} + {omen} + {bone}"),
                vec![
                    format!(
                        "Apply {bone} into open {slot} (0 Omen — other side full; 2 Fractured mods 100% locked) -> {odds}"
                    ),
                    format!(
                        "On a miss, apply {essence} to clear {slot}, then repeat {omen} + {bone} without needing Omen of Light!"
                    ),
                ],
            )
        }
    } else {
        // The first bone replaces the mod by itself unless it is Desecrated already; the essence clears a miss.
        let total_cost = repeat_cycle_div * cycles - if desecrated { 0.0 } else { essence_div };
        let odds = format!("unveil 3 choices ({:.1}% hit/cycle, ~{cycles:.1} avg cycles)", hit_prob * 100.0);
        if desecrated {
            (
                total_cost,
                format!("{essence} -> {omen} + {bone}"),
                vec![
                    format!("Apply {essence} to clear {slot} (2 Fractured mods 100% locked)"),
                    format!("Apply {omen} + {bone} -> {odds}"),
                    "Repeat cycle on miss without needing Omen of Light!".to_string(),
                ],
            )
        } else {
            (
                total_cost,
                format!("{omen} + {bone}, repeat with {essence}"),
                vec![
                    format!("Apply {omen} + {bone} to replace {slot} (2 Fractured mods 100% locked) -> {odds}"),
                    format!("On a miss, apply {essence} to clear {slot}, then repeat without needing Omen of Light!"),
                ],
            )
        }
    };
    plan_steps.extend(format_top_odds_line(&ev));
    let label = format!("{} (~{cycles:.1} cycles @ {repeat_cycle_div:.2}d/cyc)", hit.label);
    Some(CandidateMove {
        move_id: format!("cycle_2frac_{}", side.letter.to_ascii_lowercase()),
        short_name: format!("2-Frac {slot} Cycle"),
        action_label: format!("2-Fractured Side Cycle on {slot} ({craft})"),
        badge: "CYCLE".to_string(),
        target_slot: slot,
        target_mod,
        cost_div: round_4dp(cost_div),
        is_zero_risk: false,
        outcomes: vec![CandidateOutcome::certain(label, hit.synthesized_text.clone())],
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
    })
}

/// The cheapest Perfect Essence or Alloy that adds a mod to this side of this item, and its price in Divines.
///
/// Once the side is full (immediately, or after the first open-slot bone misses), it must remove the
/// lone unfractured mod. One that adds to the other side could remove a mod there instead, and one
/// whose mod family collides with any locked mod on this side cannot be used.
fn scrubber(
    ctx: &MoveContext,
    side: &Side,
    is_open_slot: bool,
    desecrated: bool,
    warnings: &mut Vec<String>,
) -> Option<(String, f64)> {
    let key = u8::from(!side.is_prefix());
    let state = &ctx.state;
    let (lone_idx, check_all_on_side) = if is_open_slot {
        // Every mod currently on `side` is Fractured — check collisions against ALL of them!
        (usize::MAX, true)
    } else {
        let lone = (0..usize::from(state.len))
            .find(|&i| mod_side(state.mods[i]) == key && mod_flags(state.mods[i]) & FLG_FRAC == 0)?;
        (lone, desecrated)
    };
    let caps = ctx.pdb.build_slot_capabilities(&ctx.parsed.slot_key);
    let Some((essence, chaos)) =
        cheapest_cycle_essence(state, &ctx.meta, key, lone_idx, check_all_on_side, &caps, ctx.prices)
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
