//! Moves that fill a free slot and cannot touch the mods the item has: bones and Greater Exalted Orbs.

use super::prices::{require_price_div, round_4dp};
use super::rules::{slot_ancient_bone_name, slot_bone_name};
use super::{CandidateMove, MoveContext, Side, format_top_odds_line, short_mod_snippet};
use crate::craft_advisor::pool_eval::{ExactPoolEval, evaluate_lord_pool_move};
use poe2_craft_solver::WELL_CHOICES;
use poe2_craft_solver::state::{CAT_JEWELLERY, CAT_QUIVER, CAT_WEAPON};

/// An Abyssal Lord and the omen that makes the Well of Souls offer that Lord's mods.
struct Lord {
    key: &'static str,
    name: &'static str,
    omen: &'static str,
    short_omen: &'static str,
}

const LORDS: [Lord; 3] = [
    Lord { key: "amanamu", name: "Amanamu", omen: "Omen of the Liege", short_omen: "Liege" },
    Lord { key: "kurgal", name: "Kurgal", omen: "Omen of the Blackblooded", short_omen: "Blackblooded" },
    Lord { key: "ulaman", name: "Ulaman", omen: "Omen of the Sovereign", short_omen: "Sovereign" },
];

/// A bone for one side of the item. The omen that picks the side is only needed if the other one is open too.
struct BoneSlot<'a> {
    side: &'a Side,
    /// `P3` for the third prefix.
    slot: String,
    bone: &'static str,
    omen: Option<&'static str>,
    /// The bone and that omen.
    cost_div: f64,
}

/// For each open side, the best of the three Lords and the plain bone.
pub(super) fn desecrate(ctx: &MoveContext, warnings: &mut Vec<String>) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let no_room = ctx.sides().iter().all(|(side, _)| side.open_slots() == 0);
    if no_room || ctx.parsed.mods.iter().any(|m| m.desecrated) {
        return moves;
    }
    let bone = slot_bone_name(ctx.category);
    let Some(bone_div) = require_price_div(ctx.prices, bone, warnings) else {
        return moves;
    };
    // PoE2 1.0 game rule: Lord Omens apply strictly to Weapons, Quivers & Jewellery (NEVER Armour/Focus/Shield/Buckler).
    let allows_lord_omens = matches!(ctx.category, CAT_JEWELLERY | CAT_WEAPON | CAT_QUIVER);

    for (side, other) in ctx.sides() {
        if side.open_slots() == 0 {
            continue;
        }
        let omen = (other.open_slots() > 0).then(|| side.necromancy_omen());
        let omen_div = match omen {
            None => 0.0,
            Some(name) => match require_price_div(ctx.prices, name, warnings) {
                Some(div) => div,
                None => continue,
            },
        };
        let slot = BoneSlot { side, slot: side.next_slot(), bone, omen, cost_div: bone_div + omen_div };
        if allows_lord_omens {
            moves.extend(best_lord(ctx, &slot, bone_div, omen_div, warnings));
        }
        moves.extend(plain_bone(ctx, &slot));
        // Also evaluate Ancient bone (`min_ilvl 40`, Family Retention) when item ilvl >= 40 and priced.
        if ctx.parsed.ilvl >= 40
            && let Some(anc_bone) = slot_ancient_bone_name(ctx.category)
            && let Some(anc_div) = ctx.prices.price_div(anc_bone)
        {
            let anc_slot = BoneSlot {
                side,
                slot: side.next_slot(),
                bone: anc_bone,
                omen,
                cost_div: anc_div + omen_div,
            };
            moves.extend(ancient_bone(ctx, &anc_slot));
        }
    }
    moves
}

/// The Lord whose mods are worth the most after costs.
fn best_lord(
    ctx: &MoveContext,
    slot: &BoneSlot,
    bone_div: f64,
    side_omen_div: f64,
    warnings: &mut Vec<String>,
) -> Option<CandidateMove> {
    let mut best: Option<(f64, CandidateMove)> = None;
    for lord in &LORDS {
        let Some(omen_div) = require_price_div(ctx.prices, lord.omen, warnings) else {
            continue;
        };
        let cost_div = round_4dp(omen_div + bone_div + side_omen_div);
        let Some(ev) = evaluate_lord_pool_move(
            ctx.parsed,
            ctx.item_text,
            slot.side.key,
            lord.key,
            lord.name,
            None,
            1.0,
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        ) else {
            continue;
        };
        let net_div = ev.local_ev_div - cost_div;
        if best.as_ref().is_none_or(|(best_net, _)| net_div > *best_net) {
            best = Some((net_div, lord_bone(slot, lord, cost_div, ev)));
        }
    }
    best.map(|(_, mv)| mv)
}

fn lord_bone(slot: &BoneSlot, lord: &Lord, cost_div: f64, ev: ExactPoolEval) -> CandidateMove {
    let omens = match slot.omen {
        Some(side_omen) => format!("{side_omen} + {} + ", lord.omen),
        None => format!("{} + ", lord.omen),
    };
    let mut plan_steps = vec![
        format!("Activate {omens}apply {} into open {}", slot.bone, slot.slot),
        lord_options(lord, &ev),
    ];
    plan_steps.extend(format_top_odds_line(&ev));
    let target_mod = match ev.top_mod_odds.first() {
        Some(o) => format!(
            "{:.0}% ({} {}): {}",
            o.prob * 100.0,
            ev.lord_pool_size,
            lord.name,
            short_mod_snippet(&o.mod_text)
        ),
        None => format!("Open {} ({})", slot.side.title, lord.name),
    };
    let short_side = if slot.side.is_prefix() { "" } else { " (S)" };
    CandidateMove {
        move_id: format!("desecrate_{}_open_{}", lord.key, slot.side.letter.to_ascii_lowercase()),
        short_name: format!("{} + {}{short_side}", lord.short_omen, slot.bone),
        action_label: format!("{omens}{} (Open {})", slot.bone, slot.side.title),
        badge: "DESECRATE".to_string(),
        target_slot: slot.slot.clone(),
        target_mod,
        cost_div,
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
    }
}

/// What the Well of Souls offers with a Lord's omen.
fn lord_options(lord: &Lord, ev: &ExactPoolEval) -> String {
    let (name, pool) = (lord.name, ev.lord_pool_size);
    let options: Vec<String> = ev.lord_option_texts.iter().map(|t| short_mod_snippet(t)).collect();
    let options = options.join(" | ");
    if ev.all_lord_options_shown && ev.normal_fill_slots == 0 {
        format!("100% guaranteed ({pool}/{pool} {name} options — all shown at Well): {options}")
    } else if ev.all_lord_options_shown {
        format!(
            "All {pool} {name} option(s) guaranteed + {} normal pool option(s) at Well: {options}",
            ev.normal_fill_slots
        )
    } else {
        let top_pct = ev.top_mod_odds.first().map_or(0.0, |o| o.prob * 100.0);
        format!(
            "Well shows {} of {pool} {name} options (top pick {top_pct:.0}%): {options}",
            WELL_CHOICES - ev.normal_fill_slots
        )
    }
}

/// A bone without a Lord's omen: the best of three from the ordinary and all Desecrated-only mods.
fn plain_bone(ctx: &MoveContext, slot: &BoneSlot) -> Option<CandidateMove> {
    let (side, bone) = (slot.side, slot.bone);
    let ev = ctx.best_at_well(side.key, None, "Unveil")?;
    let mut plan_steps = vec![
        format!("Apply {bone} into open {} (0% risk to existing mods)", slot.slot),
        "Unveil best of 3 options at Well of Souls".to_string(),
    ];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: format!("desecrate_open_{}", side.letter.to_ascii_lowercase()),
        short_name: if side.is_prefix() { bone.to_string() } else { format!("{bone} (S)") },
        action_label: match slot.omen {
            Some(omen) => format!("{omen} + {bone} (Open {})", side.title),
            None => format!("{bone} (0 Omen — Open {})", side.title),
        },
        badge: "DESECRATE".to_string(),
        target_slot: slot.slot.clone(),
        target_mod: format!("Open {} ({} mods)", side.title, ev.pool_size),
        cost_div: round_4dp(slot.cost_div),
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
    })
}

/// An Ancient bone (`min_ilvl 40` with Family Retention): higher-tier floor on `ilvl >= 40` open slots.
fn ancient_bone(ctx: &MoveContext, slot: &BoneSlot) -> Option<CandidateMove> {
    let (side, bone) = (slot.side, slot.bone);
    let ev = ctx.best_at_well_min_ilvl(side.key, 40, None, "Unveil")?;
    let mut plan_steps = vec![
        format!("Apply {bone} (min ilvl 40) into open {} (0% risk to existing mods)", slot.slot),
        "Unveil best of 3 options at Well of Souls".to_string(),
    ];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: format!("desecrate_ancient_open_{}", side.letter.to_ascii_lowercase()),
        short_name: if side.is_prefix() { bone.to_string() } else { format!("{bone} (S)") },
        action_label: match slot.omen {
            Some(omen) => format!("{omen} + {bone} (Open {}, min ilvl 40)", side.title),
            None => format!("{bone} (0 Omen — Open {}, min ilvl 40)", side.title),
        },
        badge: "DESECRATE".to_string(),
        target_slot: slot.slot.clone(),
        target_mod: format!("Open {} ({} mods, min i40)", side.title, ev.pool_size),
        cost_div: round_4dp(slot.cost_div),
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
    })
}

/// A Greater Exalted Orb on each open side: one mod from item level 35 up.
pub(super) fn greater_exalt(ctx: &MoveContext, warnings: &mut Vec<String>) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let no_room = ctx.sides().iter().all(|(side, _)| side.open_slots() == 0);
    if no_room || ctx.parsed.ilvl < 35 {
        return moves;
    }
    let Some(orb_div) = require_price_div(ctx.prices, "Greater Exalted Orb", warnings) else {
        return moves;
    };
    for (side, other) in ctx.sides() {
        if side.open_slots() == 0 {
            continue;
        }
        let omen = (other.open_slots() > 0).then(|| side.exaltation_omen());
        let omen_div = match omen {
            None => 0.0,
            Some(name) => match require_price_div(ctx.prices, name, warnings) {
                Some(div) => div,
                None => continue,
            },
        };
        let Some(ev) = ctx.draw_one(side.key, None, false, "Exalt") else {
            continue;
        };
        let slot = side.next_slot();
        let mut plan_steps = vec![format!("Slam Greater Exalted Orb into open {slot} (min ilvl 35)")];
        plan_steps.extend(format_top_odds_line(&ev));
        moves.push(CandidateMove {
            move_id: format!("exalt_open_{}", side.letter.to_ascii_lowercase()),
            short_name: format!("Gr. Exalt {}", side.letter),
            action_label: match omen {
                Some(omen) => format!("{omen} + Greater Exalted Orb ({slot})"),
                None => format!("Greater Exalted Orb (0 Omen — {slot})"),
            },
            badge: "EXALT".to_string(),
            target_slot: slot,
            target_mod: format!("Open {} ({} mods)", side.title, ev.pool_size),
            cost_div: round_4dp(orb_div + omen_div),
            is_zero_risk: true,
            outcomes: ev.outcomes,
            plan_steps,
            top_mod_odds: ev.top_mod_odds,
        });
    }
    moves
}
