//! Moves that fill a free slot or desecrate/re-desecrate via Bones, Exalted Orbs, Catalysing Exaltation,
//! Abyssal Echoes, Full-Side Necromancy, and Omen of Light — 100% derived from PoE2 1.0 rules & `poe2db_1_0.json`.

use super::prices::{require_price_div, round_4dp};
use super::rules::{has_max_quality_mod, slot_ancient_bone_name, slot_bone_name, slot_num_label};
use super::{CandidateMove, MoveContext, Side, format_top_odds_line, short_mod_snippet};
use crate::craft_advisor::pool_eval::{
    ExactPoolEval, evaluate_catalysed_exalt_move, evaluate_full_side_desecrate_move,
    evaluate_lord_pool_move, evaluate_well_with_echoes_move,
};
use poe2_craft_solver::WELL_CHOICES;
use poe2_craft_solver::solver::CATALYST_SPECS;
use poe2_craft_solver::state::{CAT_JEWELLERY, CAT_QUIVER, CAT_WEAPON, SLOT_AMULET, SLOT_RING};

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
        // Also evaluate `Omen of Abyssal Echoes` (2x3 Well choices) on open-slot Desecration when priced.
        if let Some(echo_div) = ctx.prices.price_div("Omen of Abyssal Echoes")
            && let Some(ev) = evaluate_well_with_echoes_move(
                ctx.parsed,
                ctx.item_text,
                side.key,
                0,
                None,
                1.0,
                "Echo Unveil",
                ctx.pdb,
                ctx.model,
                ctx.overrides,
                ctx.root_div,
            )
        {
            let mut plan_steps = vec![
                format!("Apply {bone} into open {} (0% risk to existing mods)", slot.slot),
                "Activate Omen of Abyssal Echoes BEFORE opening Well of Souls (2x3 choices)".to_string(),
            ];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: format!("desecrate_echoes_open_{}", side.letter.to_ascii_lowercase()),
                short_name: format!("Echoes + {bone}{}", if side.is_prefix() { "" } else { " (S)" }),
                action_label: match slot.omen {
                    Some(omen) => format!("{omen} + {bone} + Omen of Abyssal Echoes (Open {})", side.title),
                    None => format!("{bone} + Omen of Abyssal Echoes (Open {})", side.title),
                },
                badge: "DESECRATE".to_string(),
                target_slot: slot.slot.clone(),
                target_mod: format!("Open {} (2x3 Echoes, {} mods)", side.title, ev.pool_size),
                cost_div: round_4dp(slot.cost_div + echo_div),
                is_zero_risk: true,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
            });
        }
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

/// Greater Exalted Orb (`min_ilvl 35`) and Perfect Exalted Orb (`min_ilvl 50`) on each open side.
pub(super) fn greater_exalt(ctx: &MoveContext, warnings: &mut Vec<String>) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let no_room = ctx.sides().iter().all(|(side, _)| side.open_slots() == 0);
    if no_room || ctx.parsed.ilvl < 35 {
        return moves;
    }
    let greater_div = require_price_div(ctx.prices, "Greater Exalted Orb", warnings);
    let perfect_div = if ctx.parsed.ilvl >= 50 {
        ctx.prices.price_div("Perfect Exalted Orb")
    } else {
        None
    };
    if greater_div.is_none() && perfect_div.is_none() {
        return moves;
    }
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
        let slot = side.next_slot();
        if let Some(orb_div) = greater_div
            && let Some(ev) = ctx.draw_one(side.key, None, false, "Exalt")
        {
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
                target_slot: slot.clone(),
                target_mod: format!("Open {} ({} mods)", side.title, ev.pool_size),
                cost_div: round_4dp(orb_div + omen_div),
                is_zero_risk: true,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
            });
        }
        if let Some(perf_div) = perfect_div
            && let Some(ev) = ctx.draw_one_min_ilvl(side.key, 50, None, false, "Perf Exalt")
        {
            let mut plan_steps = vec![format!("Slam Perfect Exalted Orb into open {slot} (min ilvl 50)")];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: format!("perfect_exalt_open_{}", side.letter.to_ascii_lowercase()),
                short_name: format!("Perf Exalt {}", side.letter),
                action_label: match omen {
                    Some(omen) => format!("{omen} + Perfect Exalted Orb ({slot}, min ilvl 50)"),
                    None => format!("Perfect Exalted Orb (0 Omen — {slot}, min ilvl 50)"),
                },
                badge: "EXALT".to_string(),
                target_slot: slot,
                target_mod: format!("Open {} ({} mods, min i50)", side.title, ev.pool_size),
                cost_div: round_4dp(perf_div + omen_div),
                is_zero_risk: true,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
            });
        }
    }
    moves
}

/// Data-driven `Omen of Catalysing Exaltation` on Rings & Amulets with an open slot: picks the
/// highest net-EV catalyst from `CATALYST_SPECS` using `poe2db_1_0.json` `catalyst_mask` tags +
/// live `SolverPrices` (`CATALYST_WEIGHT` estimate). Zero hardcoded mod lists!
pub(super) fn catalysed_exalt(ctx: &MoveContext, warnings: &mut Vec<String>) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    if !matches!(ctx.slot_id, SLOT_RING | SLOT_AMULET) || ctx.parsed.ilvl < 35 {
        return moves;
    }
    let Some(cat_omen_div) = ctx.prices.price_div("Omen of Catalysing Exaltation") else {
        return moves;
    };
    let greater_div = ctx.prices.price_div("Greater Exalted Orb");
    let perfect_div = if ctx.parsed.ilvl >= 50 {
        ctx.prices.price_div("Perfect Exalted Orb")
    } else {
        None
    };
    if greater_div.is_none() && perfect_div.is_none() {
        return moves;
    }

    let is_breach = ctx.parsed.base_type.to_ascii_lowercase().contains("breach ring");
    let has_mq20 = has_max_quality_mod(ctx.parsed);
    let max_q: u8 = if is_breach && has_mq20 {
        60
    } else if is_breach || has_mq20 {
        40
    } else {
        20
    };
    let target_q = ctx.parsed.quality.max(20).min(max_q);

    for (side, other) in ctx.sides() {
        if side.open_slots() == 0 {
            continue;
        }
        let side_omen = (other.open_slots() > 0).then(|| side.exaltation_omen());
        let side_omen_div = match side_omen {
            None => 0.0,
            Some(name) => match require_price_div(ctx.prices, name, warnings) {
                Some(div) => div,
                None => continue,
            },
        };
        let slot = side.next_slot();

        // Find the best (catalyst, exalt tier) pair purely by `poe2db` tags + live market prices.
        let mut best: Option<(f64, CandidateMove)> = None;
        for &(tag_bit, cat_name) in CATALYST_SPECS {
            let Some(cat_unit_div) = ctx.prices.price_div(cat_name) else {
                continue;
            };
            // On rare jewellery, budget worst-case `target_q` catalysts (1% quality per catalyst)
            // because `Omen of Catalysing Exaltation` consumes the item's quality on slam.
            let cat_cost = f64::from(target_q) * cat_unit_div;
            for (orb_name, min_ilvl, orb_div_opt, short_orb) in [
                ("Greater Exalted Orb", 35u8, greater_div, "Gr. Exalt"),
                ("Perfect Exalted Orb", 50u8, perfect_div, "Perf Exalt"),
            ] {
                let Some(orb_div) = orb_div_opt else {
                    continue;
                };
                let Some(ev) = evaluate_catalysed_exalt_move(
                    ctx.parsed,
                    ctx.item_text,
                    side.key,
                    min_ilvl,
                    tag_bit,
                    target_q,
                    "Cat Exalt",
                    ctx.pdb,
                    ctx.model,
                    ctx.overrides,
                    ctx.root_div,
                ) else {
                    continue;
                };
                let cost_div = round_4dp(cat_cost + cat_omen_div + side_omen_div + orb_div);
                let net_div = ev.local_ev_div - cost_div;
                if best.as_ref().is_none_or(|(bnet, _)| net_div > *bnet) {
                    let mut plan_steps = vec![
                        format!("Apply ~{target_q}x {cat_name} to Q{target_q}% (consumed on slam)"),
                        match side_omen {
                            Some(so) => format!(
                                "Activate {so} + Omen of Catalysing Exaltation + {orb_name} into open {slot}"
                            ),
                            None => format!(
                                "Activate Omen of Catalysing Exaltation + {orb_name} into open {slot} (0 side omen)"
                            ),
                        },
                    ];
                    plan_steps.extend(format_top_odds_line(&ev));
                    let action_label = match side_omen {
                        Some(so) => format!(
                            "Q{target_q}% {cat_name} + {so} + Catalysing Exaltation + {orb_name} ({slot})"
                        ),
                        None => format!(
                            "Q{target_q}% {cat_name} + Catalysing Exaltation + {orb_name} ({slot})"
                        ),
                    };
                    let mv = CandidateMove {
                        move_id: format!("catalysed_exalt_open_{}", side.letter.to_ascii_lowercase()),
                        short_name: format!("Cat {short_orb} {}", side.letter),
                        action_label,
                        badge: "EXALT".to_string(),
                        target_slot: slot.clone(),
                        target_mod: format!("Q{target_q}% {cat_name} ({} mods)", ev.pool_size),
                        cost_div,
                        is_zero_risk: true,
                        outcomes: ev.outcomes,
                        plan_steps,
                        top_mod_odds: ev.top_mod_odds,
                    };
                    best = Some((net_div, mv));
                }
            }
        }
        if let Some((_, mv)) = best {
            moves.push(mv);
        }
    }
    moves
}

/// Full-side `Omen of Sinistral / Dextral Necromancy` + Bone on a `3/3` full side with unfractured
/// mod(s) and no existing Desecrated mod on the item (100% deterministic when 2/3 mods on that side
/// are Fractured!).
pub(super) fn full_side_desecrate(ctx: &MoveContext, warnings: &mut Vec<String>) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    if ctx.parsed.mods.iter().any(|m| m.desecrated) {
        return moves;
    }
    let bone = slot_bone_name(ctx.category);
    let Some(bone_div) = ctx.prices.price_div(bone) else {
        return moves;
    };
    for (side, _) in ctx.sides() {
        if side.open_slots() > 0 || side.unfractured.is_empty() {
            continue;
        }
        let removals_with_seen: Vec<(usize, f64, bool)> = side
            .unfractured
            .iter()
            .copied()
            .map(|i| {
                let (f, seen) = ctx.mod_factor_with_seen(i);
                (i, f, seen)
            })
            .collect();
        // Only propose full-side replacement when at least one unfractured mod on this side is weak.
        let has_weak = removals_with_seen.iter().any(|&(i, f, seen)| {
            let tier = ctx.parsed.mods[i].tier;
            f <= 1.25 && (tier == 0 || tier >= 2 || (seen && f <= 1.05))
        });
        if !has_weak {
            continue;
        }
        let removals: Vec<(usize, f64)> = removals_with_seen.into_iter().map(|(i, f, _)| (i, f)).collect();
        let omen = side.necromancy_omen();
        let Some(omen_div) = require_price_div(ctx.prices, omen, warnings) else {
            continue;
        };
        let Some(ev) = evaluate_full_side_desecrate_move(
            ctx.parsed,
            ctx.item_text,
            side.key,
            0,
            &removals,
            "Full-Side Unveil",
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        ) else {
            continue;
        };
        let n = removals.len();
        let target_slot = if n == 1 {
            slot_num_label(ctx.parsed, removals[0].0)
        } else {
            format!("RAND_{}", side.letter)
        };
        let target_mod = if n == 1 {
            short_mod_snippet(&ctx.parsed.mods[removals[0].0].text)
        } else {
            format!("1 of {n} unfractured {}es", side.title)
        };
        let mut plan_steps = vec![
            format!("Activate {omen} + apply {bone} (replaces {target_mod} with veiled {})", side.title),
            "Unveil best of 3 options at Well of Souls".to_string(),
        ];
        plan_steps.extend(format_top_odds_line(&ev));
        moves.push(CandidateMove {
            move_id: format!("desecrate_full_{}", side.letter.to_ascii_lowercase()),
            short_name: format!("{} + {bone}", if side.is_prefix() { "Sinistral Necro" } else { "Dextral Necro" }),
            action_label: format!("{omen} + {bone} (Full {} -> replaces {target_mod})", side.title),
            badge: "DESECRATE".to_string(),
            target_slot,
            target_mod,
            cost_div: round_4dp(bone_div + omen_div),
            is_zero_risk: n == 1 && removals[0].1 <= 1.15,
            outcomes: ev.outcomes,
            plan_steps,
            top_mod_odds: ev.top_mod_odds,
        });
    }
    moves
}

/// `Omen of Light` + `Orb of Annulment` + Bone: deterministically removes a weak revealed
/// `Desecrated` mod at `0%` risk to all other mods and re-unveils that side at the Well of Souls.
/// Critical on already-Fractured items where Forgemarks are illegal!
pub(super) fn omen_of_light(ctx: &MoveContext, _warnings: &mut Vec<String>) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let Some(desec_idx) = ctx
        .parsed
        .mods
        .iter()
        .position(|m| m.desecrated && !m.fractured)
    else {
        return moves;
    };
    let (factor, seen) = ctx.mod_factor_with_seen(desec_idx);
    let tier = ctx.parsed.mods[desec_idx].tier;
    let is_weak = factor <= 1.25 && (tier == 0 || tier >= 2 || (seen && factor <= 1.05));
    if !is_weak {
        return moves;
    }
    let Some(light_div) = ctx.prices.price_div("Omen of Light") else {
        return moves;
    };
    let annul_div = ctx.prices.price_div("Orb of Annulment").unwrap_or(0.0);
    let bone = slot_bone_name(ctx.category);
    let Some(bone_div) = ctx.prices.price_div(bone) else {
        return moves;
    };
    let side_key = ctx.parsed.mods[desec_idx].side.as_str();
    let other_open = if side_key == "prefix" {
        ctx.suffixes.open_slots() > 0
    } else {
        ctx.prefixes.open_slots() > 0
    };
    let side_omen = if other_open {
        Some(if side_key == "prefix" {
            "Omen of Sinistral Necromancy"
        } else {
            "Omen of Dextral Necromancy"
        })
    } else {
        None
    };
    let side_omen_div = match side_omen {
        Some(o) => match ctx.prices.price_div(o) {
            Some(d) => d,
            None => return moves,
        },
        None => 0.0,
    };
    let Some(ev) = ctx.best_at_well(side_key, Some((desec_idx, factor)), "Re-Unveil") else {
        return moves;
    };
    let slot = slot_num_label(ctx.parsed, desec_idx);
    let snippet = short_mod_snippet(&ctx.parsed.mods[desec_idx].text);
    let mut plan_steps = vec![
        format!("Activate Omen of Light + Orb of Annulment (100% removes Desecrated {slot}: {snippet})"),
        match side_omen {
            Some(o) => format!("Activate {o} + apply {bone} and re-unveil at Well of Souls"),
            None => format!("Apply {bone} into open {slot} and re-unveil at Well of Souls"),
        },
    ];
    plan_steps.extend(format_top_odds_line(&ev));
    moves.push(CandidateMove {
        move_id: "omen_of_light_redesecrate".to_string(),
        short_name: "Omen of Light".to_string(),
        action_label: format!("Omen of Light + Annul + {bone} on Desecrated {slot} ({snippet})"),
        badge: "LIGHT".to_string(),
        target_slot: slot,
        target_mod: snippet,
        cost_div: round_4dp(light_div + annul_div + bone_div + side_omen_div),
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
    });
    moves
}
