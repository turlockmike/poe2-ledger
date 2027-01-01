//! Moves that fill a free slot or desecrate/re-desecrate via Bones, Exalted Orbs, Catalysing Exaltation,
//! Abyssal Echoes, Full-Side Necromancy, and Omen of Light — 100% derived from PoE2 1.0 rules & `poe2db_1_0.json`.

use super::prices::{require_price_div, round_4dp};
use super::rules::{
    has_max_quality_mod, is_unrevealed_mod, slot_ancient_bone_name, slot_bone_name, slot_num_label,
};
use super::{
    CandidateMove, CandidateOutcome, MoveContext, MoveGenMode, Side, format_top_odds_line,
    short_mod_snippet,
};
use crate::craft_advisor::pool_eval::{
    ExactPoolEval, TwoModSideMode, combine_both_sides_well_eval, evaluate_catalysed_exalt_move,
    evaluate_full_side_desecrate_move_ex, evaluate_full_side_lord_desecrate_move,
    evaluate_greater_exaltation_move, evaluate_lord_pool_move_ex, evaluate_well_with_echoes_move,
};
use crate::craft_advisor::synth::{
    catalyst_name_for_quality_kind, clear_catalyst_quality, detect_existing_catalyst_kind,
    remove_mod_and_add,
};
use poe2_craft_solver::estimates::expected_catalysts_for_quality_and_rarity;
use poe2_craft_solver::solver::CATALYST_SPECS;
use poe2_craft_solver::state::{CAT_JEWELLERY, CAT_QUIVER, CAT_WEAPON, SLOT_AMULET, SLOT_RING};
use poe2_craft_solver::{ParsedItem, WELL_CHOICES, parse_poe2_item};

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

impl BoneSlot<'_> {
    fn omen_short_prefix(&self) -> &'static str {
        match self.omen {
            Some(_) if self.side.is_prefix() => "Sinistral Necro + ",
            Some(_) => "Dextral Necro + ",
            None => "",
        }
    }
}

/// For each open side, the best of the three Lords and the plain bone (plus Echoes, Ancient, and
/// Ancient + Echoes variants in [`MoveGenMode::Full`]).
pub(super) fn desecrate_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
    warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let no_room = ctx.sides().iter().all(|(side, _)| side.open_slots() == 0);
    if no_room || ctx.has_veiled || ctx.parsed.mods.iter().any(|m| m.desecrated) {
        return moves;
    }
    let bone = slot_bone_name(ctx.category);
    let Some(bone_div) = require_price_div(ctx.prices, bone, warnings) else {
        return moves;
    };
    // PoE2 1.0 game rule: Lord Omens apply strictly to Weapons, Quivers & Jewellery (NEVER Armour/Focus/Shield/Buckler).
    let allows_lord_omens = matches!(ctx.category, CAT_JEWELLERY | CAT_WEAPON | CAT_QUIVER);

    let mut plain_ev_p: Option<ExactPoolEval> = None;
    let mut plain_ev_s: Option<ExactPoolEval> = None;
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
        // Evaluate `Omen of Abyssal Echoes` (2x3 Well choices) on open-slot Desecration in `Full`
        // and `DeterministicContinuation` modes.
        let echo_div_opt = mode
            .allows_rich_desecration()
            .then(|| ctx.prices.price_div("Omen of Abyssal Echoes"))
            .flatten();
        if allows_lord_omens {
            if mode == MoveGenMode::Full {
                // Emit all eligible primary (`Preserved`, `1x3`) Abyssal Lord Omens so Stage C
                // and Howard Policy Iteration (`eval.rs`) evaluate every Lord's multi-step
                // continuations honestly (e.g. Ulaman's 75% Hybrid Lightning+Chaos -> Void Flux
                // -> T1 +25% Chaos Res vs Amanamu's 60% Fire+Chaos).
                moves.extend(all_lords(ctx, &slot, 0, false, bone_div, omen_div, 0.0, warnings));
            } else {
                moves.extend(best_lord(ctx, &slot, 0, false, bone_div, omen_div, 0.0, warnings));
            }
            // Only emit `Lord Omen + Echoes` when `N > 3` (`evaluate_lord_pool_move_ex` returns
            // `None` whenever `N <= 3` since all Lord mods are already guaranteed on roll 1).
            if let Some(echo_div) = echo_div_opt {
                moves.extend(best_lord(
                    ctx, &slot, 0, true, bone_div, omen_div, echo_div, warnings,
                ));
            }
        }
        if let Some((mv, ev)) = plain_bone_with_eval(ctx, &slot) {
            if side.is_prefix() {
                plain_ev_p = Some(ev);
            } else {
                plain_ev_s = Some(ev);
            }
            moves.push(mv);
        }
        if let Some(echo_div) = echo_div_opt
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
                short_name: format!(
                    "{}Echoes + {bone}{}",
                    slot.omen_short_prefix(),
                    if side.is_prefix() { "" } else { " (S)" }
                ),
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
                ..Default::default()
            });
        }
        // Ancient bone (`min_ilvl 40`, Family Retention) is evaluated in BOTH `Full` and
        // `Continuation` modes so Policy Iteration discovers `Omen of Light + Annul -> Ancient Bone`
        // automatically alongside Exalt / Perfect Essence / Abyssal Lord Omens (while Ancient +
        // Echoes stays `Full`-only via `echo_div_opt`).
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
            if allows_lord_omens && mode.allows_rich_desecration() {
                // `Ancient` bone + Lord Omen (`min_ilvl 40`): only emitted when `normal_fill_slots > 0`
                // (`N < 3`, so the ordinary fill slot genuinely benefits from Ancient's ilvl-40 floor).
                moves.extend(best_lord(
                    ctx, &anc_slot, 40, false, anc_div, omen_div, 0.0, warnings,
                ));
            }
            moves.extend(ancient_bone(ctx, &anc_slot));
            if let Some(echo_div) = echo_div_opt
                && let Some(ev) = evaluate_well_with_echoes_move(
                    ctx.parsed,
                    ctx.item_text,
                    side.key,
                    40,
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
                    format!(
                        "Apply {anc_bone} (min ilvl 40) into open {} (0% risk to existing mods)",
                        anc_slot.slot
                    ),
                    "Activate Omen of Abyssal Echoes BEFORE opening Well of Souls (2x3 choices)"
                        .to_string(),
                ];
                plan_steps.extend(format_top_odds_line(&ev));
                moves.push(CandidateMove {
                    move_id: format!(
                        "desecrate_ancient_echoes_open_{}",
                        side.letter.to_ascii_lowercase()
                    ),
                    short_name: format!(
                        "{}Echoes + {anc_bone}{}",
                        anc_slot.omen_short_prefix(),
                        if side.is_prefix() { "" } else { " (S)" }
                    ),
                    action_label: match anc_slot.omen {
                        Some(omen) => format!(
                            "{omen} + {anc_bone} + Omen of Abyssal Echoes (Open {}, min ilvl 40)",
                            side.title
                        ),
                        None => format!(
                            "{anc_bone} + Omen of Abyssal Echoes (Open {}, min ilvl 40)",
                            side.title
                        ),
                    },
                    badge: "DESECRATE".to_string(),
                    target_slot: anc_slot.slot.clone(),
                    target_mod: format!(
                        "Open {} (2x3 Echoes, {} mods, min i40)",
                        side.title, ev.pool_size
                    ),
                    cost_div: round_4dp(anc_slot.cost_div + echo_div),
                    is_zero_risk: true,
                    outcomes: ev.outcomes,
                    plan_steps,
                    top_mod_odds: ev.top_mod_odds,
                    ..Default::default()
                });
            }
        }
    }

    // Bare 0-omen Bone when BOTH Prefix and Suffix have open slots (exact 50/50 side split per
    // PoE2 1.0 `BONE_PREFIX_CHANCE`): reuses the already-computed Prefix & Suffix plain Well evals
    // when available (<0.01ms), and still computes them independently if a Necromancy Omen price is
    // absent (0-omen Bone depends only on the bone itself, never on Sinistral/Dextral Necromancy).
    if ctx.prefixes.open_slots() > 0 && ctx.suffixes.open_slots() > 0 {
        let ev_p = plain_ev_p.or_else(|| ctx.best_at_well(ctx.prefixes.key, None, "Unveil"));
        let ev_s = plain_ev_s.or_else(|| ctx.best_at_well(ctx.suffixes.key, None, "Unveil"));
        if let (Some(ev_p), Some(ev_s)) = (ev_p.as_ref(), ev_s.as_ref())
            && let Some(ev) = combine_both_sides_well_eval(ev_p, ev_s)
        {
            let mut plan_steps = vec![
                format!("Apply {bone} with 0 Necromancy Omen (50/50 Prefix/Suffix, 0% risk to existing mods)"),
                "Unveil best of 3 options at Well of Souls".to_string(),
            ];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: "desecrate_open_both".to_string(),
                short_name: format!("{bone} (50/50 P/S)"),
                action_label: format!("{bone} (0 Omen — 50/50 Open Prefix/Suffix)"),
                badge: "DESECRATE".to_string(),
                target_slot: "P/S+".to_string(),
                target_mod: format!("Open P/S ({} mods)", ev.pool_size),
                cost_div: round_4dp(bone_div),
                is_zero_risk: true,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
                ..Default::default()
            });
        }
    }
    moves
}

/// All eligible Abyssal Lords for `slot` (`min_ilvl == 0 && !use_echoes` in `MoveGenMode::Full`),
/// sorted deterministically by 1-step net EV descending so Stage C outcome budgeting and Bellman
/// lookahead prioritize the strongest Lords first without discarding a Lord whose downstream
/// continuation (e.g. `Void Flux` on Ulaman's 75% Hybrid Ele+Chaos Res) dominates 1-step EV.
#[allow(clippy::too_many_arguments)]
fn all_lords(
    ctx: &MoveContext,
    slot: &BoneSlot,
    min_ilvl: u8,
    use_echoes: bool,
    bone_div: f64,
    side_omen_div: f64,
    echo_div: f64,
    warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let mut scored: Vec<(f64, CandidateMove)> = Vec::with_capacity(LORDS.len());
    for lord in &LORDS {
        let Some(omen_div) = (if min_ilvl == 0 && !use_echoes {
            require_price_div(ctx.prices, lord.omen, warnings)
        } else {
            ctx.prices.price_div(lord.omen)
        }) else {
            continue;
        };
        let cost_div = round_4dp(omen_div + bone_div + side_omen_div + echo_div);
        let Some(ev) = evaluate_lord_pool_move_ex(
            ctx.parsed,
            ctx.item_text,
            slot.side.key,
            lord.key,
            lord.name,
            min_ilvl,
            use_echoes,
            None,
            1.0,
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        ) else {
            continue;
        };
        if min_ilvl > 0 && ev.normal_fill_slots == 0 {
            continue;
        }
        let net_div = ev.local_ev_div - cost_div;
        scored.push((net_div, lord_bone(slot, lord, min_ilvl, use_echoes, cost_div, ev)));
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.move_id.cmp(&b.1.move_id)));
    scored.into_iter().map(|(_, mv)| mv).collect()
}

/// The Lord whose mods are worth the most after costs (`min_ilvl`: `0` for Preserved, `40` for
/// Ancient; `use_echoes`: `true` evaluates `Omen of Abyssal Echoes` strictly for `N > 3` pools).
#[allow(clippy::too_many_arguments)]
fn best_lord(
    ctx: &MoveContext,
    slot: &BoneSlot,
    min_ilvl: u8,
    use_echoes: bool,
    bone_div: f64,
    side_omen_div: f64,
    echo_div: f64,
    warnings: &mut Vec<String>,
) -> Option<CandidateMove> {
    let mut best: Option<(f64, CandidateMove)> = None;
    for lord in &LORDS {
        let Some(omen_div) = (if min_ilvl == 0 && !use_echoes {
            require_price_div(ctx.prices, lord.omen, warnings)
        } else {
            ctx.prices.price_div(lord.omen)
        }) else {
            continue;
        };
        let cost_div = round_4dp(omen_div + bone_div + side_omen_div + echo_div);
        let Some(ev) = evaluate_lord_pool_move_ex(
            ctx.parsed,
            ctx.item_text,
            slot.side.key,
            lord.key,
            lord.name,
            min_ilvl,
            use_echoes,
            None,
            1.0,
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        ) else {
            continue;
        };
        // Ancient bone (`min_ilvl >= 40`) only improves the ordinary fill slots when `N < 3`;
        // when `N >= 3` all 3 choices are Lord mods so Preserved strictly dominates Ancient.
        if min_ilvl > 0 && ev.normal_fill_slots == 0 {
            continue;
        }
        let net_div = ev.local_ev_div - cost_div;
        if best.as_ref().is_none_or(|(best_net, _)| net_div > *best_net) {
            best = Some((net_div, lord_bone(slot, lord, min_ilvl, use_echoes, cost_div, ev)));
        }
    }
    best.map(|(_, mv)| mv)
}

fn lord_bone(
    slot: &BoneSlot,
    lord: &Lord,
    min_ilvl: u8,
    use_echoes: bool,
    cost_div: f64,
    ev: ExactPoolEval,
) -> CandidateMove {
    let omens = match slot.omen {
        Some(side_omen) => format!("{side_omen} + {} + ", lord.omen),
        None => format!("{} + ", lord.omen),
    };
    let mut plan_steps = vec![format!(
        "Activate {omens}apply {} into open {}",
        slot.bone, slot.slot
    )];
    if use_echoes {
        plan_steps.push(
            "Activate Omen of Abyssal Echoes BEFORE opening Well of Souls (2x3 Lord reroll)"
                .to_string(),
        );
    }
    plan_steps.push(lord_options(lord, &ev));
    plan_steps.extend(format_top_odds_line(&ev));
    let target_mod = match ev.top_mod_odds.first() {
        Some(o) => format!(
            "{:.0}% ({} {}{}): {}",
            o.prob * 100.0,
            ev.lord_pool_size,
            lord.name,
            if use_echoes { ", 2x3 Echoes" } else { "" },
            short_mod_snippet(&o.mod_text)
        ),
        None => format!("Open {} ({})", slot.side.title, lord.name),
    };
    let short_side = if slot.side.is_prefix() { "" } else { " (S)" };
    let variant_id = match (min_ilvl > 0, use_echoes) {
        (false, false) => "",
        (true, false) => "_ancient",
        (false, true) => "_echoes",
        (true, true) => "_ancient_echoes",
    };
    let echo_short = if use_echoes { "Echoes + " } else { "" };
    let echo_action = if use_echoes {
        " + Omen of Abyssal Echoes"
    } else {
        ""
    };
    let ilvl_note = if min_ilvl > 0 {
        format!(", min ilvl {min_ilvl}")
    } else {
        String::new()
    };
    CandidateMove {
        move_id: format!(
            "desecrate_{}{variant_id}_open_{}",
            lord.key,
            slot.side.letter.to_ascii_lowercase()
        ),
        short_name: format!(
            "{}{echo_short}{} + {}{short_side}",
            slot.omen_short_prefix(),
            lord.short_omen,
            slot.bone
        ),
        action_label: format!(
            "{omens}{}{echo_action} (Open {}{ilvl_note})",
            slot.bone, slot.side.title
        ),
        badge: "DESECRATE".to_string(),
        target_slot: slot.slot.clone(),
        target_mod,
        cost_div,
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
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
fn plain_bone_with_eval(ctx: &MoveContext, slot: &BoneSlot) -> Option<(CandidateMove, ExactPoolEval)> {
    let (side, bone) = (slot.side, slot.bone);
    let ev = ctx.best_at_well(side.key, None, "Unveil")?;
    let mut plan_steps = vec![
        format!("Apply {bone} into open {} (0% risk to existing mods)", slot.slot),
        "Unveil best of 3 options at Well of Souls".to_string(),
    ];
    plan_steps.extend(format_top_odds_line(&ev));
    let mv = CandidateMove {
        move_id: format!("desecrate_open_{}", side.letter.to_ascii_lowercase()),
        short_name: format!(
            "{}{bone}{}",
            slot.omen_short_prefix(),
            if side.is_prefix() { "" } else { " (S)" }
        ),
        action_label: match slot.omen {
            Some(omen) => format!("{omen} + {bone} (Open {})", side.title),
            None => format!("{bone} (0 Omen — Open {})", side.title),
        },
        badge: "DESECRATE".to_string(),
        target_slot: slot.slot.clone(),
        target_mod: format!("Open {} ({} mods)", side.title, ev.pool_size),
        cost_div: round_4dp(slot.cost_div),
        is_zero_risk: true,
        outcomes: ev.outcomes.clone(),
        plan_steps,
        top_mod_odds: ev.top_mod_odds.clone(),
        ..Default::default()
    };
    Some((mv, ev))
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
        short_name: format!(
            "{}{bone}{}",
            slot.omen_short_prefix(),
            if side.is_prefix() { "" } else { " (S)" }
        ),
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
        ..Default::default()
    })
}

/// Greater Exalted Orb (`min_ilvl 35`) and, in [`MoveGenMode::Full`], Perfect Exalted Orb
/// (`min_ilvl 50`) on each open side.
pub(super) fn greater_exalt_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
    warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let no_room = ctx.sides().iter().all(|(side, _)| side.open_slots() == 0);
    if no_room || ctx.parsed.ilvl < 35 {
        return moves;
    }
    let greater_div = require_price_div(ctx.prices, "Greater Exalted Orb", warnings);
    let perfect_div = if mode == MoveGenMode::Full && ctx.parsed.ilvl >= 50 {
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
        let side_short = if side.is_prefix() { "Sinistral" } else { "Dextral" };
        if let Some(orb_div) = greater_div
            && let Some(ev) = ctx.draw_one(side.key, None, false, "Exalt")
        {
            let mut plan_steps = vec![format!("Slam Greater Exalted Orb into open {slot} (min ilvl 35)")];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: format!("exalt_open_{}", side.letter.to_ascii_lowercase()),
                short_name: match omen {
                    Some(_) => format!("{side_short} + Gr. Exalt ({})", side.letter),
                    None => format!("Greater Exalt ({})", side.letter),
                },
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
                ..Default::default()
            });
        }
        if let Some(perf_div) = perfect_div
            && let Some(ev) = ctx.draw_one_min_ilvl(side.key, 50, None, false, "Perf Exalt")
        {
            let mut plan_steps = vec![format!("Slam Perfect Exalted Orb into open {slot} (min ilvl 50)")];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: format!("perfect_exalt_open_{}", side.letter.to_ascii_lowercase()),
                short_name: match omen {
                    Some(_) => format!("{side_short} + Perf. Exalt ({})", side.letter),
                    None => format!("Perfect Exalt ({})", side.letter),
                },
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
                ..Default::default()
            });
        }
    }
    moves
}

/// Shared PoE2 1.0 jewellery Catalyst quality context for `Omen of Catalysing Exaltation`
/// (single-mod AND stacked `Omen of Greater Exaltation` 2-mod slams):
/// tracks `prev_q`, `target_q`, prior catalyst kind/unit price, and the Q0%-stripped item state
/// when `prev_q > 0` so both moves evaluate Branch A (leave Q0%) vs Branch B (restore prior Q)
/// identically with zero duplicated logic.
struct JewelleryQualityContext {
    rarity: String,
    prev_q: u8,
    target_q: u8,
    cur_pred: f64,
    existing_cat_name: Option<&'static str>,
    prev_cat_unit_div: Option<(&'static str, f64)>,
    q0_state: Option<(String, ParsedItem, f64, f64)>,
}

impl JewelleryQualityContext {
    fn from_ctx(ctx: &MoveContext) -> Self {
        let is_breach = ctx.parsed.base_type.to_ascii_lowercase().contains("breach ring");
        let has_mq20 = has_max_quality_mod(ctx.parsed);
        let max_q: u8 = if is_breach && has_mq20 {
            60
        } else if is_breach || has_mq20 {
            40
        } else {
            20
        };
        let prev_q = ctx.parsed.quality;
        let target_q = prev_q.max(20).min(max_q);
        let existing_kind = detect_existing_catalyst_kind(ctx.item_text);
        let existing_cat_name: Option<&'static str> = existing_kind
            .as_deref()
            .and_then(catalyst_name_for_quality_kind);
        let prev_cat_unit_div: Option<(&'static str, f64)> = existing_cat_name
            .and_then(|name| ctx.prices.price_div(name).map(|unit| (name, unit)));
        let epd = ctx.prices.effective_epd();
        let cur_pred = ctx.model.predict_item_local_scalar(
            ctx.overrides,
            &ctx.parsed.slot_key,
            &ctx.parsed.base_type,
            ctx.item_text,
            ctx.parsed,
            epd,
        );

        let q0_state: Option<(String, ParsedItem, f64, f64)> = if prev_q > 0 {
            let q0_text = clear_catalyst_quality(ctx.item_text, ctx.parsed);
            let mut q0_parsed = parse_poe2_item(&q0_text, ctx.pdb).unwrap_or_else(|_| {
                let mut fallback = ctx.parsed.clone();
                fallback.quality = 0;
                for m in &mut fallback.mods {
                    m.quality_inc_pct = 0;
                }
                fallback
            });
            if q0_parsed.mods.len() == ctx.parsed.mods.len() {
                for (qm, cm) in q0_parsed.mods.iter_mut().zip(ctx.parsed.mods.iter()) {
                    if qm.family.is_empty() && !cm.family.is_empty() {
                        qm.family = cm.family.clone();
                    }
                    if qm.tier == 0 {
                        qm.tier = cm.tier;
                    }
                    if qm.ilvl == 0 {
                        qm.ilvl = cm.ilvl;
                    }
                }
            }
            let q0_pred = ctx.model.predict_item_local_scalar(
                ctx.overrides,
                &q0_parsed.slot_key,
                &q0_parsed.base_type,
                &q0_text,
                &q0_parsed,
                epd,
            );
            let q0_root_div = if q0_pred > 0.0 && cur_pred > 0.0 {
                ctx.root_div * (q0_pred / cur_pred).clamp(0.1, 1.0)
            } else {
                ctx.root_div
            };
            Some((q0_text, q0_parsed, q0_root_div, q0_pred))
        } else {
            None
        };

        Self {
            rarity: ctx.parsed.rarity.clone(),
            prev_q,
            target_q,
            cur_pred,
            existing_cat_name,
            prev_cat_unit_div,
            q0_state,
        }
    }

    fn input_catalysts(&self, cat_name: &str) -> u32 {
        let missing_q = if self.existing_cat_name == Some(cat_name) {
            self.target_q.saturating_sub(self.prev_q)
        } else {
            self.target_q
        };
        expected_catalysts_for_quality_and_rarity(missing_q, &self.rarity)
    }

    fn restore_prev_catalysts(&self) -> u32 {
        expected_catalysts_for_quality_and_rarity(self.prev_q, &self.rarity)
    }

    /// Score a candidate catalyst move's outcomes using the exact full hybrid `LocalFactorModel`
    /// (GBDT + Additive + CompBracket) when trained on this slot, falling back cleanly to
    /// `ev.local_ev_div` when cold-start/empty. Purely data-driven, zero hardcoded catalyst lists.
    fn eval_ev_div(
        &self,
        ctx: &MoveContext,
        base_root_div: f64,
        base_pred: f64,
        ev: &ExactPoolEval,
    ) -> f64 {
        if !(base_pred.is_finite() && base_pred > 0.0) {
            return ev.local_ev_div;
        }
        let scale = if base_root_div.is_finite() && base_root_div > 0.0 {
            (base_root_div / base_pred).clamp(0.01, 4.0)
        } else {
            1.0
        };
        let epd = ctx.prices.effective_epd();
        let prob_sum: f64 = ev
            .outcomes
            .iter()
            .map(|o| if o.prob.is_finite() && o.prob > 0.0 { o.prob } else { 0.0 })
            .sum();
        if prob_sum <= 1e-9 {
            return ev.local_ev_div;
        }
        let mut gross = 0.0_f64;
        for out in &ev.outcomes {
            let p = if out.prob.is_finite() && out.prob > 0.0 {
                out.prob / prob_sum
            } else {
                0.0
            };
            if p <= 0.0 {
                continue;
            }
            let val = if let Some(fixed) = out.fixed_value_div {
                fixed.max(0.0)
            } else if let Some(super::OutcomeAlgebra::RemoveModFactor { removed_factor }) =
                out.algebra
            {
                let f = if removed_factor.is_finite() {
                    removed_factor.clamp(0.5, 25.0)
                } else {
                    1.0
                };
                (base_root_div / f).min(base_root_div * 1.15).max(0.0)
            } else if let Some(ref txt) = out.synthesized_text {
                match parse_poe2_item(txt, ctx.pdb) {
                    Ok(p_out) => {
                        let pred = ctx.model.predict_item_local_scalar(
                            ctx.overrides,
                            &p_out.slot_key,
                            &p_out.base_type,
                            txt,
                            &p_out,
                            epd,
                        );
                        if pred.is_finite() && pred > 0.0 {
                            (pred * scale - out.extra_cost_div).max(0.0)
                        } else {
                            return ev.local_ev_div;
                        }
                    }
                    Err(_) => return ev.local_ev_div,
                }
            } else {
                base_root_div.max(0.0)
            };
            gross += p * val;
        }
        if gross.is_finite() && gross > 0.0 {
            gross
        } else {
            ev.local_ev_div
        }
    }

    fn apply_step_text(&self, cat_name: &str, input_cats: u32) -> String {
        if input_cats == 0 {
            format!("Use existing Q{}% {cat_name} (consumed to Q0% on slam)", self.target_q)
        } else if self.existing_cat_name == Some(cat_name) {
            format!(
                "Apply ~{input_cats}x {cat_name} to top up to Q{}% (consumed to Q0% on slam)",
                self.target_q
            )
        } else if self.prev_q > 0 {
            format!(
                "Apply ~{input_cats}x {cat_name} to Q{}% (overwrites existing Q{}%, consumed to Q0% on slam)",
                self.target_q, self.prev_q
            )
        } else {
            format!("Apply ~{input_cats}x {cat_name} to Q{}% (consumed on slam)", self.target_q)
        }
    }
}

/// Legal side-targeting configurations for `Omen of Greater Exaltation` (`p_open + s_open >= 2`).
struct TwoModConfig {
    mode: TwoModSideMode,
    side_omen: Option<&'static str>,
    side_omen_div: f64,
    id_suffix: &'static str,
    target_slot: String,
    mode_tag: &'static str,
    side_desc: &'static str,
}

fn legal_two_mod_configs(ctx: &MoveContext) -> Vec<TwoModConfig> {
    let p_open = ctx.prefixes.open_slots();
    let s_open = ctx.suffixes.open_slots();
    if p_open + s_open < 2 {
        return Vec::new();
    }
    let p_cnt = ctx.prefixes.count();
    let s_cnt = ctx.suffixes.count();
    let mut configs = Vec::with_capacity(3);

    // 1. Plain (0 side omen)
    if p_open >= 2 && s_open == 0 {
        configs.push(TwoModConfig {
            mode: TwoModSideMode::TwoPrefix,
            side_omen: None,
            side_omen_div: 0.0,
            id_suffix: "2p",
            target_slot: format!("P{}+P{}", p_cnt + 1, p_cnt + 2),
            mode_tag: "2P",
            side_desc: "2 Open Prefixes",
        });
    } else if s_open >= 2 && p_open == 0 {
        configs.push(TwoModConfig {
            mode: TwoModSideMode::TwoSuffix,
            side_omen: None,
            side_omen_div: 0.0,
            id_suffix: "2s",
            target_slot: format!("S{}+S{}", s_cnt + 1, s_cnt + 2),
            mode_tag: "2S",
            side_desc: "2 Open Suffixes",
        });
    } else if p_open == 1 && s_open == 1 {
        configs.push(TwoModConfig {
            mode: TwoModSideMode::OnePrefixOneSuffix,
            side_omen: None,
            side_omen_div: 0.0,
            id_suffix: "ps",
            target_slot: format!("{}+{}", ctx.prefixes.next_slot(), ctx.suffixes.next_slot()),
            mode_tag: "P+S",
            side_desc: "1P + 1S",
        });
    } else {
        configs.push(TwoModConfig {
            mode: TwoModSideMode::Mixed { p_open, s_open },
            side_omen: None,
            side_omen_div: 0.0,
            id_suffix: "mixed",
            target_slot: format!("{p_open}P/{s_open}S"),
            mode_tag: "2x",
            side_desc: "2 Open Slots",
        });
    }

    // 2. Forced 2P via `Omen of Sinistral Exaltation` when both sides have open slots & p_open >= 2
    if p_open >= 2
        && s_open >= 1
        && let Some(omen_div) = ctx.prices.price_div("Omen of Sinistral Exaltation")
    {
        configs.push(TwoModConfig {
            mode: TwoModSideMode::TwoPrefix,
            side_omen: Some("Omen of Sinistral Exaltation"),
            side_omen_div: omen_div,
            id_suffix: "sin_2p",
            target_slot: format!("P{}+P{}", p_cnt + 1, p_cnt + 2),
            mode_tag: "2P",
            side_desc: "2 Open Prefixes",
        });
    }

    // 3. Forced 2S via `Omen of Dextral Exaltation` when both sides have open slots & s_open >= 2
    if s_open >= 2
        && p_open >= 1
        && let Some(omen_div) = ctx.prices.price_div("Omen of Dextral Exaltation")
    {
        configs.push(TwoModConfig {
            mode: TwoModSideMode::TwoSuffix,
            side_omen: Some("Omen of Dextral Exaltation"),
            side_omen_div: omen_div,
            id_suffix: "dex_2s",
            target_slot: format!("S{}+S{}", s_cnt + 1, s_cnt + 2),
            mode_tag: "2S",
            side_desc: "2 Open Suffixes",
        });
    }

    configs
}

/// `Omen of Greater Exaltation` + `Greater/Perfect Exalted Orb` (adds TWO modifiers in one slam)
/// on any Rare item with `p_open + s_open >= 2` and `ilvl >= 35` (`>= 50` for Perfect in `Full` mode).
pub(super) fn greater_exaltation_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
    _warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    if ctx.parsed.ilvl < 35 {
        return moves;
    }
    let configs = legal_two_mod_configs(ctx);
    if configs.is_empty() {
        return moves;
    }
    let Some(ge_omen_div) = ctx.prices.price_div("Omen of Greater Exaltation") else {
        return moves;
    };
    let greater_div = ctx.prices.price_div("Greater Exalted Orb");
    let perfect_div = if mode == MoveGenMode::Full && ctx.parsed.ilvl >= 50 {
        ctx.prices.price_div("Perfect Exalted Orb")
    } else {
        None
    };
    if greater_div.is_none() && perfect_div.is_none() {
        return moves;
    }

    for cfg in &configs {
        let side_short = match cfg.side_omen {
            Some("Omen of Sinistral Exaltation") => Some("Sinistral"),
            Some("Omen of Dextral Exaltation") => Some("Dextral"),
            _ => None,
        };
        for (orb_name, min_ilvl, orb_div_opt, id_pfx, verb, is_perfect) in [
            ("Greater Exalted Orb", 35u8, greater_div, "greater_exaltation", "2x Exalt", false),
            (
                "Perfect Exalted Orb",
                50u8,
                perfect_div,
                "perfect_greater_exaltation",
                "2x Perf Exalt",
                true,
            ),
        ] {
            let Some(orb_div) = orb_div_opt else {
                continue;
            };
            let Some(ev) = evaluate_greater_exaltation_move(
                ctx.parsed,
                ctx.item_text,
                cfg.mode,
                min_ilvl,
                None,
                verb,
                ctx.pdb,
                ctx.model,
                ctx.overrides,
                ctx.root_div,
            ) else {
                continue;
            };
            let short_name = match (side_short, is_perfect) {
                (Some(ss), false) => format!("{ss} + Gr. Exaltation ({})", cfg.mode_tag),
                (Some(ss), true) => format!("{ss} + Gr. Exaltation + Perf. Exalt"),
                (None, false) => format!("Gr. Exaltation + Gr. Exalt ({})", cfg.mode_tag),
                (None, true) => format!("Gr. Exaltation + Perf. Exalt ({})", cfg.mode_tag),
            };
            let action_label = match cfg.side_omen {
                Some(so) => format!(
                    "{so} + Omen of Greater Exaltation + {orb_name} ({}: {})",
                    cfg.mode_tag, cfg.target_slot
                ),
                None => format!(
                    "Omen of Greater Exaltation + {orb_name} ({}: {})",
                    cfg.mode_tag, cfg.target_slot
                ),
            };
            let mut plan_steps = vec![match cfg.side_omen {
                Some(so) => format!(
                    "Activate {so} + Omen of Greater Exaltation + {orb_name} (adds 2 mods into {}, min ilvl {min_ilvl})",
                    cfg.target_slot
                ),
                None => format!(
                    "Activate Omen of Greater Exaltation + {orb_name} (adds 2 mods into {}, min ilvl {min_ilvl})",
                    cfg.target_slot
                ),
            }];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: format!("{id_pfx}_{}", cfg.id_suffix),
                short_name,
                action_label,
                badge: "EXALT".to_string(),
                target_slot: cfg.target_slot.clone(),
                target_mod: format!("{} ({} mods, min i{min_ilvl})", cfg.side_desc, ev.pool_size),
                cost_div: round_4dp(ge_omen_div + cfg.side_omen_div + orb_div),
                is_zero_risk: true,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
                ..Default::default()
            });
        }
    }
    moves
}

/// Stacked `Omen of Catalysing Exaltation + Omen of Greater Exaltation + Greater/Perfect Exalted Orb`
/// on Rings & Amulets with `p_open + s_open >= 2`: consumes Jewellery Quality ONCE (`1x` catalyst
/// charge) and boosts BOTH added modifiers with `catalyst_weight_multiplier(target_q)`, reusing the
/// exact Q0%-strip vs restore-prior-quality math from [`catalysed_exalt`].
pub(super) fn catalysed_greater_exaltation(
    ctx: &MoveContext,
    _warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    if !matches!(ctx.slot_id, SLOT_RING | SLOT_AMULET) || ctx.parsed.ilvl < 35 {
        return moves;
    }
    let configs = legal_two_mod_configs(ctx);
    if configs.is_empty() {
        return moves;
    }
    let Some(cat_omen_div) = ctx.prices.price_div("Omen of Catalysing Exaltation") else {
        return moves;
    };
    let Some(ge_omen_div) = ctx.prices.price_div("Omen of Greater Exaltation") else {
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

    let jq = JewelleryQualityContext::from_ctx(ctx);

    for cfg in &configs {
        let side_short = match cfg.side_omen {
            Some("Omen of Sinistral Exaltation") => Some("Sinistral"),
            Some("Omen of Dextral Exaltation") => Some("Dextral"),
            _ => None,
        };
        for (orb_name, min_ilvl, orb_div_opt, id_pfx, is_perfect) in [
            (
                "Greater Exalted Orb",
                35u8,
                greater_div,
                "catalysed_greater_exaltation",
                false,
            ),
            (
                "Perfect Exalted Orb",
                50u8,
                perfect_div,
                "catalysed_perfect_greater_exaltation",
                true,
            ),
        ] {
            let Some(orb_div) = orb_div_opt else {
                continue;
            };
            let mut best: Option<(f64, CandidateMove)> = None;
            for &(tag_bit, cat_name) in CATALYST_SPECS {
                let Some(cat_unit_div) = ctx.prices.price_div(cat_name) else {
                    continue;
                };
                let input_cats = jq.input_catalysts(cat_name);
                let cat_cost = f64::from(input_cats) * cat_unit_div;
                let cat_short = cat_name.strip_suffix(" Catalyst").unwrap_or(cat_name);
                let base_cost =
                    round_4dp(cat_cost + cat_omen_div + ge_omen_div + cfg.side_omen_div + orb_div);

                let (ev, cost_div, net_div, is_zero_risk, restored_prev): (
                    ExactPoolEval,
                    f64,
                    f64,
                    bool,
                    Option<&'static str>,
                ) = if let Some((ref q0_text, ref q0_parsed, q0_root_div, q0_pred)) = jq.q0_state {
                    let Some(mut ev_a) = evaluate_greater_exaltation_move(
                        q0_parsed,
                        q0_text,
                        cfg.mode,
                        min_ilvl,
                        Some((tag_bit, jq.target_q)),
                        "Cat 2x Exalt",
                        ctx.pdb,
                        ctx.model,
                        ctx.overrides,
                        q0_root_div,
                    ) else {
                        continue;
                    };
                    for out in &mut ev_a.outcomes {
                        out.algebra = None;
                    }
                    let net_a = jq.eval_ev_div(ctx, q0_root_div, q0_pred, &ev_a) - base_cost;

                    let branch_b = jq.prev_cat_unit_div.and_then(|(prev_cat, prev_unit_div)| {
                        let ev_b = evaluate_greater_exaltation_move(
                            ctx.parsed,
                            ctx.item_text,
                            cfg.mode,
                            min_ilvl,
                            Some((tag_bit, jq.target_q)),
                            "Cat 2x Exalt",
                            ctx.pdb,
                            ctx.model,
                            ctx.overrides,
                            ctx.root_div,
                        )?;
                        let restored_cost = round_4dp(
                            base_cost + f64::from(jq.restore_prev_catalysts()) * prev_unit_div,
                        );
                        let net_b =
                            jq.eval_ev_div(ctx, ctx.root_div, jq.cur_pred, &ev_b) - restored_cost;
                        Some((ev_b, restored_cost, net_b, prev_cat))
                    });

                    if let Some((ev_b, restored_cost, net_b, prev_cat)) = branch_b
                        && net_b > net_a
                    {
                        (ev_b, restored_cost, net_b, true, Some(prev_cat))
                    } else {
                        (ev_a, base_cost, net_a, false, None)
                    }
                } else {
                    let Some(ev_0) = evaluate_greater_exaltation_move(
                        ctx.parsed,
                        ctx.item_text,
                        cfg.mode,
                        min_ilvl,
                        Some((tag_bit, jq.target_q)),
                        "Cat 2x Exalt",
                        ctx.pdb,
                        ctx.model,
                        ctx.overrides,
                        ctx.root_div,
                    ) else {
                        continue;
                    };
                    let net_0 = jq.eval_ev_div(ctx, ctx.root_div, jq.cur_pred, &ev_0) - base_cost;
                    (ev_0, base_cost, net_0, true, None)
                };

                if best.as_ref().is_none_or(|(bnet, _)| net_div > *bnet) {
                    let mut plan_steps = vec![
                        jq.apply_step_text(cat_name, input_cats),
                        match cfg.side_omen {
                            Some(so) => format!(
                                "Activate {so} + Omen of Catalysing Exaltation + Omen of Greater Exaltation + {orb_name} (boosts BOTH mods in {})",
                                cfg.target_slot
                            ),
                            None => format!(
                                "Activate Omen of Catalysing Exaltation + Omen of Greater Exaltation + {orb_name} (boosts BOTH mods in {})",
                                cfg.target_slot
                            ),
                        },
                    ];
                    if let Some(prev_cat) = restored_prev {
                        plan_steps.push(format!(
                            "Re-apply ~{}x {prev_cat} to restore Q{}% after slam",
                            jq.restore_prev_catalysts(),
                            jq.prev_q
                        ));
                    } else if jq.prev_q > 0 {
                        plan_steps.push(format!(
                            "Existing Q{}% quality is consumed to Q0% on slam (not re-applied)",
                            jq.prev_q
                        ));
                    }
                    plan_steps.extend(format_top_odds_line(&ev));
                    let action_label = match cfg.side_omen {
                        Some(so) => format!(
                            "Q{}% {cat_name} + {so} + Catalysing Exaltation + Greater Exaltation + {orb_name} ({})",
                            jq.target_q, cfg.target_slot
                        ),
                        None => format!(
                            "Q{}% {cat_name} + Catalysing Exaltation + Greater Exaltation + {orb_name} ({})",
                            jq.target_q, cfg.target_slot
                        ),
                    };
                    let orb_tag = if is_perfect { " + Perf. Exalt" } else { "" };
                    let short_name = match side_short {
                        Some(ss) => {
                            format!("{ss} + {cat_short} Cat. + Catalysing + Gr. Exaltation{orb_tag}")
                        }
                        None => format!("{cat_short} Cat. + Catalysing + Gr. Exaltation{orb_tag}"),
                    };
                    let target_mod = match restored_prev {
                        Some(prev_cat) => {
                            let prev_short = prev_cat.strip_suffix(" Catalyst").unwrap_or(prev_cat);
                            format!(
                                "Q{}% {cat_name} x2 mods (1x Q, +re-apply {prev_short})",
                                jq.target_q
                            )
                        }
                        None => format!("Q{}% {cat_name} x2 mods (consumes Q once)", jq.target_q),
                    };
                    best = Some((
                        net_div,
                        CandidateMove {
                            move_id: format!("{id_pfx}_{}", cfg.id_suffix),
                            short_name,
                            action_label,
                            badge: "EXALT".to_string(),
                            target_slot: cfg.target_slot.clone(),
                            target_mod,
                            cost_div,
                            is_zero_risk,
                            outcomes: ev.outcomes,
                            plan_steps,
                            top_mod_odds: ev.top_mod_odds,
                            ..Default::default()
                        },
                    ));
                }
            }
            if let Some((_, mv)) = best {
                moves.push(mv);
            }
        }
    }
    moves
}

/// Data-driven `Omen of Catalysing Exaltation` on Rings & Amulets with an open slot: picks the
/// highest net-EV catalyst from `CATALYST_SPECS` using `poe2db_1_0.json` `catalyst_mask` tags +
/// live `SolverPrices` (`CATALYST_WEIGHT` estimate). Zero hardcoded mod lists!
///
/// Enforces PoE2 1.0 quality-consumption rules:
/// - `Omen of Catalysing Exaltation` consumes ALL jewellery quality down to `0%` on slam.
/// - Applying a different catalyst kind overwrites existing quality to `0%` first; same kind
///   only charges `target_q.saturating_sub(parsed.quality)` extra catalysts.
/// - When `parsed.quality > 0`, compares leaving the item at `Q0%` after slam (Branch A) vs
///   re-applying `parsed.quality` of the prior catalyst afterwards (Branch B) and picks the
///   higher net-EV branch honestly.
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

    let jq = JewelleryQualityContext::from_ctx(ctx);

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
        let side_short = if side.is_prefix() { "Sinistral" } else { "Dextral" };

        // Emit the best catalyst separately for Greater Exalted Orb (min i35) and Perfect Exalted
        // Orb (min i50), ranked purely by `poe2db` tags + full hybrid model EV + live market prices.
        for (orb_name, min_ilvl, orb_div_opt, id_pfx, short_orb) in [
            (
                "Greater Exalted Orb",
                35u8,
                greater_div,
                "catalysed_exalt_open",
                "Gr. Exalt",
            ),
            (
                "Perfect Exalted Orb",
                50u8,
                perfect_div,
                "catalysed_perfect_exalt_open",
                "Perf. Exalt",
            ),
        ] {
            let Some(orb_div) = orb_div_opt else {
                continue;
            };
            let mut best: Option<(f64, CandidateMove)> = None;
            for &(tag_bit, cat_name) in CATALYST_SPECS {
                let Some(cat_unit_div) = ctx.prices.price_div(cat_name) else {
                    continue;
                };
                // Same catalyst kind only charges the missing quality delta; switching kinds resets to 0%.
                let input_cats = jq.input_catalysts(cat_name);
                let cat_cost = f64::from(input_cats) * cat_unit_div;
                let cat_short = cat_name.strip_suffix(" Catalyst").unwrap_or(cat_name);
                let base_cost = round_4dp(cat_cost + cat_omen_div + side_omen_div + orb_div);

                let (ev, cost_div, net_div, is_zero_risk, restored_prev): (
                    ExactPoolEval,
                    f64,
                    f64,
                    bool,
                    Option<&'static str>,
                ) = if let Some((ref q0_text, ref q0_parsed, q0_root_div, q0_pred)) = jq.q0_state {
                    let Some(mut ev_a) = evaluate_catalysed_exalt_move(
                        q0_parsed,
                        q0_text,
                        side.key,
                        min_ilvl,
                        tag_bit,
                        jq.target_q,
                        "Cat Exalt",
                        ctx.pdb,
                        ctx.model,
                        ctx.overrides,
                        q0_root_div,
                    ) else {
                        continue;
                    };
                    // Branch A loses `prev_q` quality -> clear algebraic root-reuse so Stage C
                    // prices every Q0% outcome honestly from its synthesized Q0% item text.
                    for out in &mut ev_a.outcomes {
                        out.algebra = None;
                    }
                    let net_a = jq.eval_ev_div(ctx, q0_root_div, q0_pred, &ev_a) - base_cost;

                    let branch_b = jq.prev_cat_unit_div.and_then(|(prev_cat, prev_unit_div)| {
                        let ev_b = evaluate_catalysed_exalt_move(
                            ctx.parsed,
                            ctx.item_text,
                            side.key,
                            min_ilvl,
                            tag_bit,
                            jq.target_q,
                            "Cat Exalt",
                            ctx.pdb,
                            ctx.model,
                            ctx.overrides,
                            ctx.root_div,
                        )?;
                        let restored_cost = round_4dp(
                            base_cost + f64::from(jq.restore_prev_catalysts()) * prev_unit_div,
                        );
                        let net_b =
                            jq.eval_ev_div(ctx, ctx.root_div, jq.cur_pred, &ev_b) - restored_cost;
                        Some((ev_b, restored_cost, net_b, prev_cat))
                    });

                    if let Some((ev_b, restored_cost, net_b, prev_cat)) = branch_b
                        && net_b > net_a
                    {
                        (ev_b, restored_cost, net_b, true, Some(prev_cat))
                    } else {
                        (ev_a, base_cost, net_a, false, None)
                    }
                } else {
                    let Some(ev_0) = evaluate_catalysed_exalt_move(
                        ctx.parsed,
                        ctx.item_text,
                        side.key,
                        min_ilvl,
                        tag_bit,
                        jq.target_q,
                        "Cat Exalt",
                        ctx.pdb,
                        ctx.model,
                        ctx.overrides,
                        ctx.root_div,
                    ) else {
                        continue;
                    };
                    let net_0 = jq.eval_ev_div(ctx, ctx.root_div, jq.cur_pred, &ev_0) - base_cost;
                    (ev_0, base_cost, net_0, true, None)
                };

                if best.as_ref().is_none_or(|(bnet, _)| net_div > *bnet) {
                    let mut plan_steps = vec![
                        jq.apply_step_text(cat_name, input_cats),
                        match side_omen {
                            Some(so) => format!(
                                "Activate {so} + Omen of Catalysing Exaltation + {orb_name} into open {slot}"
                            ),
                            None => format!(
                                "Activate Omen of Catalysing Exaltation + {orb_name} into open {slot} (0 side omen)"
                            ),
                        },
                    ];
                    if let Some(prev_cat) = restored_prev {
                        plan_steps.push(format!(
                            "Re-apply ~{}x {prev_cat} to restore Q{}% after slam",
                            jq.restore_prev_catalysts(),
                            jq.prev_q
                        ));
                    } else if jq.prev_q > 0 {
                        plan_steps.push(format!(
                            "Existing Q{}% quality is consumed to Q0% on slam (not re-applied)",
                            jq.prev_q
                        ));
                    }
                    plan_steps.extend(format_top_odds_line(&ev));
                    let action_label = match side_omen {
                        Some(so) => format!(
                            "Q{}% {cat_name} + {so} + Catalysing Exaltation + {orb_name} ({slot})",
                            jq.target_q
                        ),
                        None => format!(
                            "Q{}% {cat_name} + Catalysing Exaltation + {orb_name} ({slot})",
                            jq.target_q
                        ),
                    };
                    let short_name = match side_omen {
                        Some(_) => {
                            format!("{side_short} + {cat_short} Cat. + Catalysing + {short_orb}")
                        }
                        None => {
                            format!("{cat_short} Cat. + Catalysing + {short_orb} ({})", side.letter)
                        }
                    };
                    let target_mod = match restored_prev {
                        Some(prev_cat) => {
                            let prev_short = prev_cat.strip_suffix(" Catalyst").unwrap_or(prev_cat);
                            format!(
                                "Q{}% {cat_name} (consumes Q, +re-apply {prev_short})",
                                jq.target_q
                            )
                        }
                        None => format!("Q{}% {cat_name} (consumes Q)", jq.target_q),
                    };
                    let mv = CandidateMove {
                        move_id: format!("{id_pfx}_{}", side.letter.to_ascii_lowercase()),
                        short_name,
                        action_label,
                        badge: "EXALT".to_string(),
                        target_slot: slot.clone(),
                        target_mod,
                        cost_div,
                        is_zero_risk,
                        outcomes: ev.outcomes,
                        plan_steps,
                        top_mod_odds: ev.top_mod_odds,
                        ..Default::default()
                    };
                    best = Some((net_div, mv));
                }
            }
            if let Some((_, mv)) = best {
                moves.push(mv);
            }
        }
    }
    moves
}

/// Full-side `Omen of Sinistral / Dextral Necromancy` + Bone on a `3/3` full side with unfractured
/// mod(s) and no existing Desecrated mod on the item (100% deterministic when 2/3 mods on that side
/// are Fractured!).
///
/// In [`MoveGenMode::Full`], evaluates all 4 legal PoE2 1.0 variants when priced:
/// 1. `desecrate_full_{p|s}` (`Preserved`, `min_ilvl 0`, `1x3`)
/// 2. `desecrate_ancient_full_{p|s}` (`Ancient`, `min_ilvl 40`, `1x3`, when `ilvl >= 40`)
/// 3. `desecrate_echoes_full_{p|s}` (`Preserved + Echoes`, `min_ilvl 0`, `2x3`)
/// 4. `desecrate_ancient_echoes_full_{p|s}` (`Ancient + Echoes`, `min_ilvl 40`, `2x3`, when `ilvl >= 40`)
pub(super) fn full_side_desecrate_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
    warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    if ctx.has_veiled || ctx.parsed.mods.iter().any(|m| m.desecrated) {
        return moves;
    }
    let bone = slot_bone_name(ctx.category);
    let Some(bone_div) = ctx.prices.price_div(bone) else {
        return moves;
    };
    // PoE2 1.0 game rule: Lord Omens apply strictly to Preserved/Ancient Jawbone & Collarbone
    // (Weapons, Quivers & Jewellery — NEVER Ribs/Armour/Focus/Shield/Buckler, Craniums, or Gnawed).
    let allows_lord_omens = matches!(ctx.category, CAT_JEWELLERY | CAT_WEAPON | CAT_QUIVER);
    let rich_desec = mode.allows_rich_desecration();
    let echo_div_opt = if rich_desec {
        ctx.prices.price_div("Omen of Abyssal Echoes")
    } else {
        None
    };
    let anc_opt = if rich_desec && ctx.parsed.ilvl >= 40 {
        slot_ancient_bone_name(ctx.category)
            .and_then(|ab| ctx.prices.price_div(ab).map(|d| (ab, d)))
    } else {
        None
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
        let has_weak = removals_with_seen
            .iter()
            .any(|&(i, f, seen)| MoveContext::is_weak_mod_factor(ctx.parsed.mods[i].tier, f, seen));
        if !has_weak {
            continue;
        }
        let removals: Vec<(usize, f64)> =
            removals_with_seen.into_iter().map(|(i, f, _)| (i, f)).collect();
        let omen = side.necromancy_omen();
        let Some(omen_div) = require_price_div(ctx.prices, omen, warnings) else {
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
        let is_zero_risk = n == 1 && removals[0].1 <= 1.15;
        let necro_short = if side.is_prefix() { "Sinistral Necro" } else { "Dextral Necro" };
        let side_l = side.letter.to_ascii_lowercase();

        // 1. Preserved bone (1x3) — emitted in both Full and Continuation modes
        if let Some(ev) = evaluate_full_side_desecrate_move_ex(
            ctx.parsed,
            ctx.item_text,
            side.key,
            0,
            &removals,
            false,
            "Full-Side Unveil",
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        ) {
            let mut plan_steps = vec![
                format!("Activate {omen} + apply {bone} (replaces {target_mod} with veiled {})", side.title),
                "Unveil best of 3 options at Well of Souls".to_string(),
            ];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: format!("desecrate_full_{side_l}"),
                short_name: format!("{necro_short} + {bone}"),
                action_label: format!("{omen} + {bone} (Full {} -> replaces {target_mod})", side.title),
                badge: "DESECRATE".to_string(),
                target_slot: target_slot.clone(),
                target_mod: target_mod.clone(),
                cost_div: round_4dp(bone_div + omen_div),
                is_zero_risk,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
                ..Default::default()
            });
        }

        if !rich_desec {
            continue;
        }

        // 1b. Preserved Jawbone/Collarbone + Abyssal Lord Omen (best of Amanamu / Kurgal / Ulaman)
        if allows_lord_omens {
            let mut best_lord_full: Option<(f64, CandidateMove)> = None;
            for lord in &LORDS {
                let Some(lord_omen_div) = ctx.prices.price_div(lord.omen) else {
                    continue;
                };
                let cost_div = round_4dp(lord_omen_div + bone_div + omen_div);
                let Some(ev) = evaluate_full_side_lord_desecrate_move(
                    ctx.parsed,
                    ctx.item_text,
                    side.key,
                    lord.key,
                    lord.name,
                    &removals,
                    "Full-Side Lord Unveil",
                    ctx.pdb,
                    ctx.model,
                    ctx.overrides,
                    ctx.root_div,
                ) else {
                    continue;
                };
                let net_div = ev.local_ev_div - cost_div;
                if best_lord_full
                    .as_ref()
                    .is_none_or(|(best_net, _)| net_div > *best_net)
                {
                    let mut plan_steps = vec![
                        format!(
                            "Activate {omen} + {} + apply {bone} (replaces {target_mod} with veiled {})",
                            lord.omen, side.title
                        ),
                        lord_options(lord, &ev),
                    ];
                    plan_steps.extend(format_top_odds_line(&ev));
                    let lord_target_mod = match ev.top_mod_odds.first() {
                        Some(o) => format!(
                            "{:.0}% ({} {}): {} -> replaces {target_mod}",
                            o.prob * 100.0,
                            ev.lord_pool_size,
                            lord.name,
                            short_mod_snippet(&o.mod_text)
                        ),
                        None => format!("{} ({target_mod})", lord.name),
                    };
                    let mv = CandidateMove {
                        move_id: format!("desecrate_{}_full_{side_l}", lord.key),
                        short_name: format!("{necro_short} + {} + {bone}", lord.short_omen),
                        action_label: format!(
                            "{omen} + {} + {bone} (Full {} -> replaces {target_mod})",
                            lord.omen, side.title
                        ),
                        badge: "DESECRATE".to_string(),
                        target_slot: target_slot.clone(),
                        target_mod: lord_target_mod,
                        cost_div,
                        is_zero_risk,
                        outcomes: ev.outcomes,
                        plan_steps,
                        top_mod_odds: ev.top_mod_odds,
                        ..Default::default()
                    };
                    best_lord_full = Some((net_div, mv));
                }
            }
            if let Some((_, mv)) = best_lord_full {
                moves.push(mv);
            }
        }

        // 2. Ancient bone (min_ilvl 40, 1x3)
        if let Some((anc_bone, anc_div)) = anc_opt
            && let Some(ev) = evaluate_full_side_desecrate_move_ex(
                ctx.parsed,
                ctx.item_text,
                side.key,
                40,
                &removals,
                false,
                "Full-Side Unveil",
                ctx.pdb,
                ctx.model,
                ctx.overrides,
                ctx.root_div,
            )
        {
            let mut plan_steps = vec![
                format!(
                    "Activate {omen} + apply {anc_bone} (min ilvl 40; replaces {target_mod} with veiled {})",
                    side.title
                ),
                "Unveil best of 3 options at Well of Souls".to_string(),
            ];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: format!("desecrate_ancient_full_{side_l}"),
                short_name: format!("{necro_short} + {anc_bone}"),
                action_label: format!(
                    "{omen} + {anc_bone} (Full {}, min ilvl 40 -> replaces {target_mod})",
                    side.title
                ),
                badge: "DESECRATE".to_string(),
                target_slot: target_slot.clone(),
                target_mod: target_mod.clone(),
                cost_div: round_4dp(anc_div + omen_div),
                is_zero_risk,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
                ..Default::default()
            });
        }

        // 3. Preserved bone + Omen of Abyssal Echoes (2x3)
        if let Some(echo_div) = echo_div_opt
            && let Some(ev) = evaluate_full_side_desecrate_move_ex(
                ctx.parsed,
                ctx.item_text,
                side.key,
                0,
                &removals,
                true,
                "Full-Side Echo Unveil",
                ctx.pdb,
                ctx.model,
                ctx.overrides,
                ctx.root_div,
            )
        {
            let mut plan_steps = vec![
                format!(
                    "Activate {omen} + apply {bone} (replaces {target_mod} with veiled {})",
                    side.title
                ),
                "Activate Omen of Abyssal Echoes BEFORE opening Well of Souls (2x3 choices)".to_string(),
            ];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: format!("desecrate_echoes_full_{side_l}"),
                short_name: format!("{necro_short} + Echoes + {bone}"),
                action_label: format!(
                    "{omen} + {bone} + Omen of Abyssal Echoes (Full {} -> replaces {target_mod})",
                    side.title
                ),
                badge: "DESECRATE".to_string(),
                target_slot: target_slot.clone(),
                target_mod: target_mod.clone(),
                cost_div: round_4dp(bone_div + omen_div + echo_div),
                is_zero_risk,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
                ..Default::default()
            });
        }

        // 4. Ancient bone + Omen of Abyssal Echoes (min_ilvl 40, 2x3)
        if let (Some((anc_bone, anc_div)), Some(echo_div)) = (anc_opt, echo_div_opt)
            && let Some(ev) = evaluate_full_side_desecrate_move_ex(
                ctx.parsed,
                ctx.item_text,
                side.key,
                40,
                &removals,
                true,
                "Full-Side Echo Unveil",
                ctx.pdb,
                ctx.model,
                ctx.overrides,
                ctx.root_div,
            )
        {
            let mut plan_steps = vec![
                format!(
                    "Activate {omen} + apply {anc_bone} (min ilvl 40; replaces {target_mod} with veiled {})",
                    side.title
                ),
                "Activate Omen of Abyssal Echoes BEFORE opening Well of Souls (2x3 choices)".to_string(),
            ];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: format!("desecrate_ancient_echoes_full_{side_l}"),
                short_name: format!("{necro_short} + Echoes + {anc_bone}"),
                action_label: format!(
                    "{omen} + {anc_bone} + Omen of Abyssal Echoes (Full {}, min ilvl 40 -> replaces {target_mod})",
                    side.title
                ),
                badge: "DESECRATE".to_string(),
                target_slot,
                target_mod,
                cost_div: round_4dp(anc_div + omen_div + echo_div),
                is_zero_risk,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
                ..Default::default()
            });
        }
    }
    moves
}

/// `Omen of Light` + `Orb of Annulment`:
/// 1. Standalone **`omen_of_light_annul`** (in [`MoveGenMode::Full`]): deterministic `100%` single
///    outcome that removes the revealed `Desecrated` mod, clears `desecrated`, and opens that slot
///    so Policy Iteration evaluates every legal follow-up (`Exalt`, `Perfect Essence`, `Ancient Bone`,
///    `Abyssal Lord Omen`) automatically!
/// 2. Bundled **`omen_of_light_redesecrate`** (`Omen of Light + Annul + Preserved Bone (1x3)`):
///    deterministically removes a weak revealed `Desecrated` mod at `0%` risk to all other mods and
///    re-unveils that side at the Well of Souls. Critical on already-Fractured items where Forgemarks
///    are illegal!
pub(super) fn omen_of_light_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
    _warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    if !ctx.is_rare || ctx.parsed.corrupted || ctx.has_veiled {
        return moves;
    }
    let Some(desec_idx) = ctx
        .parsed
        .mods
        .iter()
        .position(|m| m.desecrated && !m.fractured && !is_unrevealed_mod(m))
    else {
        return moves;
    };
    let light_div_opt = ctx.prices.price_div("Omen of Light");
    let (factor, seen) = ctx.mod_factor_with_seen(desec_idx);
    let tier = ctx.parsed.mods[desec_idx].tier;
    let side_key = ctx.parsed.mods[desec_idx].side.as_str();
    let side_title = if side_key == "prefix" { "Prefix" } else { "Suffix" };
    let (same_side, other_side) = if side_key == "prefix" {
        (&ctx.prefixes, &ctx.suffixes)
    } else {
        (&ctx.suffixes, &ctx.prefixes)
    };
    let slot = slot_num_label(ctx.parsed, desec_idx);
    let snippet = short_mod_snippet(&ctx.parsed.mods[desec_idx].text);

    // 1. Standalone deterministic `Omen of Light + Orb of Annulment` continuation setup (`Full` mode).
    if mode == MoveGenMode::Full
        && let Some(light_div) = light_div_opt
        && let Some(annul_div) = ctx.prices.price_div("Orb of Annulment")
    {
        let opened_text = remove_mod_and_add(
            ctx.item_text,
            ctx.parsed,
            Some(desec_idx),
            None,
            false,
            false,
            false,
        );
        moves.push(CandidateMove {
            move_id: "omen_of_light_annul".to_string(),
            short_name: "Omen of Light (Annul)".to_string(),
            action_label: format!(
                "Omen of Light + Orb of Annulment (100% removes Desecrated {slot}: {snippet} -> open {side_title})"
            ),
            badge: "LIGHT".to_string(),
            target_slot: slot.clone(),
            target_mod: snippet.clone(),
            cost_div: round_4dp(light_div + annul_div),
            is_zero_risk: factor <= 1.15,
            outcomes: vec![CandidateOutcome::certain(
                format!("Omen of Light removes Desecrated {snippet} (open {side_title})"),
                Some(opened_text),
            )],
            plan_steps: vec![format!(
                "Activate Omen of Light + Orb of Annulment (100% removes Desecrated {slot}: {snippet}; clears Desecrated tag and opens {side_title})"
            )],
            top_mod_odds: Vec::new(),
            ..Default::default()
        });
    }

    // 2. Bundled `Annul Desecrated + Preserved Bone (1x3)` on weak revealed Desecrated mods.
    //    When the Desecrated mod is the lone unfractured mod on its side (`same_side.unfractured.len() == 1`),
    //    `Omen of Sinistral/Dextral Annulment` (or 0-omen plain `Orb of Annulment` if the opposite side has
    //    no unfractured mods) achieves the EXACT 100%-identical removal! Pick whichever deterministic
    //    removal is strictly cheaper so we NEVER pay 20d for `Omen of Light` when a 9d Sinistral Annul suffices.
    let is_weak = MoveContext::is_weak_mod_factor(tier, factor, seen);
    if !is_weak {
        return moves;
    }
    let Some(annul_div) = ctx.prices.price_div("Orb of Annulment") else {
        return moves;
    };
    let lone_unfrac_on_side =
        same_side.unfractured.len() == 1 && same_side.unfractured[0] == desec_idx;
    let deterministic_side_annul: Option<(Option<&'static str>, f64)> = if lone_unfrac_on_side {
        if other_side.unfractured.is_empty() {
            Some((None, 0.0))
        } else {
            let side_annul_omen = if side_key == "prefix" {
                "Omen of Sinistral Annulment"
            } else {
                "Omen of Dextral Annulment"
            };
            ctx.prices
                .price_div(side_annul_omen)
                .map(|d| (Some(side_annul_omen), d))
        }
    } else {
        None
    };
    let (use_side_annul, remove_omen_opt, remove_omen_div) =
        match (deterministic_side_annul, light_div_opt) {
            (Some((sa_omen, sa_div)), Some(l_div)) if sa_div < l_div => (true, sa_omen, sa_div),
            (Some((sa_omen, sa_div)), None) => (true, sa_omen, sa_div),
            (_, Some(l_div)) => (false, Some("Omen of Light"), l_div),
            (None, None) => return moves,
        };

    let bone = slot_bone_name(ctx.category);
    let Some(bone_div) = ctx.prices.price_div(bone) else {
        return moves;
    };
    let other_open = other_side.open_slots() > 0;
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
    let remove_step = match remove_omen_opt {
        Some(om) => format!(
            "Activate {om} + Orb of Annulment (100% removes Desecrated {slot}: {snippet})"
        ),
        None => format!(
            "Apply Orb of Annulment directly (0 Omen — 100% removes sole unfractured Desecrated {slot}: {snippet})"
        ),
    };
    let mut plan_steps = vec![
        remove_step,
        match side_omen {
            Some(o) => format!("Activate {o} + apply {bone} and re-unveil at Well of Souls"),
            None => format!("Apply {bone} into open {slot} and re-unveil at Well of Souls"),
        },
    ];
    plan_steps.extend(format_top_odds_line(&ev));
    let remove_short = if use_side_annul {
        match remove_omen_opt {
            Some("Omen of Sinistral Annulment") => "Sinistral Annul",
            Some("Omen of Dextral Annulment") => "Dextral Annul",
            _ => "Annul",
        }
    } else {
        "Omen of Light"
    };
    let short_name = match side_omen {
        Some("Omen of Sinistral Necromancy") => {
            format!("{remove_short} + Re-Desecrate (Sinistral Necro)")
        }
        Some("Omen of Dextral Necromancy") => {
            format!("{remove_short} + Re-Desecrate (Dextral Necro)")
        }
        _ => format!("{remove_short} + Re-Desecrate"),
    };
    let remove_action_pfx = match remove_omen_opt {
        Some(om) => format!("{om} + Annul"),
        None => "Orb of Annulment".to_string(),
    };
    let action_label = match side_omen {
        Some(o) => format!("{remove_action_pfx} + {o} + {bone} on Desecrated {slot} ({snippet})"),
        None => format!("{remove_action_pfx} + {bone} on Desecrated {slot} ({snippet})"),
    };
    let (move_id, badge) = if use_side_annul {
        ("annul_desec_redesecrate".to_string(), "ANNUL".to_string())
    } else {
        ("omen_of_light_redesecrate".to_string(), "LIGHT".to_string())
    };
    moves.push(CandidateMove {
        move_id,
        short_name,
        action_label,
        badge,
        target_slot: slot,
        target_mod: snippet,
        cost_div: round_4dp(remove_omen_div + annul_div + bone_div + side_omen_div),
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
    });
    moves
}
