//! Pure game-rule, data-driven orb-grade selection and Alchemy / Open-Slot Exalt move helpers
//! (`craft_advisor::moves::magic_grades`).
//!
//! Uses PoE2 1.0's exact Family Retention law directly on `poe2db_1_0.json` to detect when a
//! `min_ilvl` threshold (`Greater` / `Perfect`) actually removes any rollable lower-tier modifier
//! versus plain (`min_ilvl = 0`). When a base's rollable pool is single-tier (e.g. Jewels where
//! every mod is `ilvl 1`), plain `Orb of Transmutation` / `Orb of Augmentation` / `Regal Orb` /
//! `Exalted Orb` produce the 100% bit-identical mod pool at 5x-200x lower cost, so dominated
//! higher-cost grades are skipped automatically with zero slot hardcoding.

#![forbid(unsafe_code)]

use super::prices::{require_price_div, round_4dp};
use super::{CandidateMove, MoveContext, MoveGenMode, Side, format_top_odds_line};
use crate::craft_advisor::pool_eval::{evaluate_alchemy_move, held_groups};
use poe2_craft_solver::{ParsedItem, Poe2Db, shares_group};

/// True iff applying `min_ilvl` (with PoE2 1.0 Family Retention) can filter `parsed`'s eligible
/// unblocked pool on `side` compared to `min_ilvl == 0`.
///
/// Returns `false` strictly when EVERY unblocked family on `side` has `max_roll < min_ilvl`
/// AND only a single rollable tier level (`min_roll == max_roll`), so Family Retention activates
/// on 100% of families and returns the bit-identical pool as `min_ilvl == 0` (e.g. Jewels where
/// every mod is `ilvl 1`, or low-ilvl bases with `parsed.ilvl < min_ilvl`).
pub(super) fn min_ilvl_changes_pool(
    parsed: &ParsedItem,
    side: &str,
    min_ilvl: u8,
    pdb: &Poe2Db,
) -> bool {
    if min_ilvl == 0 {
        return false;
    }
    let Some(slot) = pdb.slot_db(&parsed.slot_key) else {
        return false;
    };
    let fams = if side.eq_ignore_ascii_case("prefix") {
        &slot.prefix
    } else if side.eq_ignore_ascii_case("suffix") {
        &slot.suffix
    } else {
        return false;
    };
    let blocked = held_groups(parsed, None, pdb);
    let mut side_max_roll = 0u8;
    for fam in fams {
        if blocked.iter().any(|h| shares_group(h, &fam.family)) {
            continue;
        }
        let mut min_roll = u8::MAX;
        let mut max_roll = 0u8;
        let mut any = false;
        for t in &fam.tiers {
            if t.ilvl <= parsed.ilvl && (t.weight > 0 || !t.weight_known) {
                min_roll = min_roll.min(t.ilvl);
                max_roll = max_roll.max(t.ilvl);
                any = true;
            }
        }
        if any {
            side_max_roll = side_max_roll.max(max_roll);
            if min_roll < min_ilvl.min(max_roll) {
                return true;
            }
        }
    }
    side_max_roll >= min_ilvl
}

/// True iff `min_ilvl` changes the rollable pool on at least one of the allowed sides.
pub(super) fn min_ilvl_changes_any_side(
    parsed: &ParsedItem,
    allow_p: bool,
    allow_s: bool,
    min_ilvl: u8,
    pdb: &Poe2Db,
) -> bool {
    (allow_p && min_ilvl_changes_pool(parsed, "prefix", min_ilvl, pdb))
        || (allow_s && min_ilvl_changes_pool(parsed, "suffix", min_ilvl, pdb))
}

/// Patch 0.5/1.0 `Orb of Alchemy` (Normal or Magic -> 4-mod Rare) plus optional
/// `Omen of Sinistral / Dextral Alchemy` strictly when the item's side cap exceeds `2`
/// (skips no-op `3P/1S` and `1P/3S` omens on `2P/2S` items such as Jewels).
pub(super) fn alchemy_moves(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
    let Some(alch_div) = ctx.prices.price_div("Orb of Alchemy") else {
        return Vec::new();
    };
    let mut moves = Vec::new();

    if let Some(ev) = evaluate_alchemy_move(
        ctx.parsed,
        ctx.item_text,
        None,
        "Alchemy",
        ctx.pdb,
        ctx.model,
        ctx.overrides,
        ctx.root_div,
    ) {
        let mut plan_steps = vec![format!(
            "Apply Orb of Alchemy ({} -> 4-mod Rare, preserves any Fractured mods)",
            ctx.parsed.rarity
        )];
        plan_steps.extend(format_top_odds_line(&ev));
        moves.push(CandidateMove {
            move_id: "magic_alchemy".to_string(),
            short_name: "Orb of Alchemy".to_string(),
            action_label: format!("Orb of Alchemy ({} -> 4-mod Rare)", ctx.parsed.rarity),
            badge: "ALCHEMY".to_string(),
            target_slot: "2P/2S".to_string(),
            target_mod: format!("{} -> 4-mod Rare ({} mods)", ctx.parsed.rarity, ev.pool_size),
            cost_div: round_4dp(alch_div),
            is_zero_risk: false,
            outcomes: ev.outcomes,
            plan_steps,
            top_mod_odds: ev.top_mod_odds,
            ..Default::default()
        });
    }

    if mode == MoveGenMode::Full {
        let mut rare_view = ctx.parsed.clone();
        rare_view.rarity = "Rare".to_string();
        let (max_p, max_s) = rare_view.max_prefix_suffix_caps();
        for (omen_name, side, move_id, short_name, slot_lbl, legal) in [
            (
                "Omen of Sinistral Alchemy",
                "prefix",
                "magic_alchemy_sinistral",
                "Sinistral Alchemy",
                "3P/1S",
                max_p > 2,
            ),
            (
                "Omen of Dextral Alchemy",
                "suffix",
                "magic_alchemy_dextral",
                "Dextral Alchemy",
                "1P/3S",
                max_s > 2,
            ),
        ] {
            if !legal {
                continue;
            }
            let Some(omen_div) = ctx.prices.price_div(omen_name) else {
                continue;
            };
            let Some(ev) = evaluate_alchemy_move(
                ctx.parsed,
                ctx.item_text,
                Some(side),
                "Alchemy",
                ctx.pdb,
                ctx.model,
                ctx.overrides,
                ctx.root_div,
            ) else {
                continue;
            };
            let mut plan_steps = vec![format!(
                "Activate {omen_name} + apply Orb of Alchemy ({} -> {slot_lbl} Rare)",
                ctx.parsed.rarity
            )];
            plan_steps.extend(format_top_odds_line(&ev));
            moves.push(CandidateMove {
                move_id: move_id.to_string(),
                short_name: short_name.to_string(),
                action_label: format!(
                    "{omen_name} + Orb of Alchemy ({} -> {slot_lbl} Rare)",
                    ctx.parsed.rarity
                ),
                badge: "ALCHEMY".to_string(),
                target_slot: slot_lbl.to_string(),
                target_mod: format!("{slot_lbl} Rare ({} mods)", ev.pool_size),
                cost_div: round_4dp(alch_div + omen_div),
                is_zero_risk: false,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
                ..Default::default()
            });
        }
    }

    moves
}

fn build_open_exalt_move(
    ctx: &MoveContext,
    side: &Side,
    omen: Option<&'static str>,
    omen_div: f64,
    orb_spec: (&'static str, u8, f64, &'static str, &'static str),
) -> Option<CandidateMove> {
    let (orb_name, min_ilvl, orb_div, id_pfx, verb) = orb_spec;
    let ev = ctx.draw_one_min_ilvl(side.key, min_ilvl, None, false, verb)?;
    let slot = side.next_slot();
    let side_short = if side.is_prefix() { "Sinistral" } else { "Dextral" };
    let orb_short = match min_ilvl {
        0 => "Exalt",
        50 => "Perf. Exalt",
        _ => "Gr. Exalt",
    };
    let short_name = match (omen, min_ilvl) {
        (Some(_), _) => format!("{side_short} + {orb_short} ({})", side.letter),
        (None, 0) => format!("Exalt ({})", side.letter),
        (None, 50) => format!("Perfect Exalt ({})", side.letter),
        (None, _) => format!("Greater Exalt ({})", side.letter),
    };
    let ilvl_tag = if min_ilvl >= 50 { ", min ilvl 50" } else { "" };
    let action_label = match omen {
        Some(om) => format!("{om} + {orb_name} ({slot}{ilvl_tag})"),
        None => format!("{orb_name} (0 Omen — {slot}{ilvl_tag})"),
    };
    let step_line = if min_ilvl > 0 {
        format!("Slam {orb_name} into open {slot} (min ilvl {min_ilvl})")
    } else {
        format!("Slam {orb_name} into open {slot}")
    };
    let mut plan_steps = vec![step_line];
    plan_steps.extend(format_top_odds_line(&ev));
    let target_mod = if min_ilvl >= 50 {
        format!("Open {} ({} mods, min i50)", side.title, ev.pool_size)
    } else {
        format!("Open {} ({} mods)", side.title, ev.pool_size)
    };
    Some(CandidateMove {
        move_id: format!("{id_pfx}_{}", side.letter.to_ascii_lowercase()),
        short_name,
        action_label,
        badge: "EXALT".to_string(),
        target_slot: slot,
        target_mod,
        cost_div: round_4dp(orb_div + omen_div),
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
    })
}

/// Resolve the base (`Exalted Orb` or `Greater Exalted Orb`) and optional `Full`-mode
/// `Perfect Exalted Orb` specs for `Omen of Greater Exaltation` using pure `min_ilvl_changes_pool`.
pub(super) fn resolve_exaltation_orbs(
    ctx: &MoveContext,
    mode: MoveGenMode,
) -> ((&'static str, u8, Option<f64>), Option<f64>) {
    let allow_p = ctx.prefixes.open_slots() > 0;
    let allow_s = ctx.suffixes.open_slots() > 0;
    let greater_changes = ctx.parsed.ilvl >= 35
        && min_ilvl_changes_any_side(ctx.parsed, allow_p, allow_s, 35, ctx.pdb);
    let perfect_changes = mode == MoveGenMode::Full
        && ctx.parsed.ilvl >= 50
        && min_ilvl_changes_any_side(ctx.parsed, allow_p, allow_s, 50, ctx.pdb);
    let base = if !greater_changes
        && let Some(plain_div) = ctx.prices.price_div("Exalted Orb")
    {
        ("Exalted Orb", 0u8, Some(plain_div))
    } else if ctx.parsed.ilvl >= 35 {
        ("Greater Exalted Orb", 35u8, ctx.prices.price_div("Greater Exalted Orb"))
    } else {
        ("Exalted Orb", 0u8, ctx.prices.price_div("Exalted Orb"))
    };
    let perfect_div = if perfect_changes {
        ctx.prices.price_div("Perfect Exalted Orb")
    } else {
        None
    };
    (base, perfect_div)
}

/// Open-slot Exalted Orb moves (`Exalted Orb` when `min_ilvl 35` does not change the pool or
/// `ilvl < 35`; `Greater Exalted Orb` + optional `Full`-mode `Perfect Exalted Orb` on tiered gear).
pub(super) fn open_slot_exalt_moves(
    ctx: &MoveContext,
    mode: MoveGenMode,
    warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let no_room = ctx.sides().iter().all(|(side, _)| side.open_slots() == 0);
    if no_room {
        return moves;
    }
    let any_greater_changes = ctx.parsed.ilvl >= 35
        && ctx.sides().iter().any(|(side, _)| {
            side.open_slots() > 0 && min_ilvl_changes_pool(ctx.parsed, side.key, 35, ctx.pdb)
        });
    let greater_div = if any_greater_changes {
        require_price_div(ctx.prices, "Greater Exalted Orb", warnings)
    } else if ctx.parsed.ilvl >= 35 {
        ctx.prices.price_div("Greater Exalted Orb")
    } else {
        None
    };
    let plain_div = ctx.prices.price_div("Exalted Orb");
    let perfect_div = if mode == MoveGenMode::Full && ctx.parsed.ilvl >= 50 {
        ctx.prices.price_div("Perfect Exalted Orb")
    } else {
        None
    };
    if plain_div.is_none() && greater_div.is_none() && perfect_div.is_none() {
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
        let greater_changes =
            ctx.parsed.ilvl >= 35 && min_ilvl_changes_pool(ctx.parsed, side.key, 35, ctx.pdb);
        let perfect_changes = mode == MoveGenMode::Full
            && ctx.parsed.ilvl >= 50
            && min_ilvl_changes_pool(ctx.parsed, side.key, 50, ctx.pdb);

        if !greater_changes {
            if let Some(orb_div) = plain_div
                && let Some(mv) = build_open_exalt_move(
                    ctx,
                    side,
                    omen,
                    omen_div,
                    ("Exalted Orb", 0, orb_div, "exalt_open", "Exalt"),
                )
            {
                moves.push(mv);
            } else if let Some(orb_div) = greater_div
                && let Some(mv) = build_open_exalt_move(
                    ctx,
                    side,
                    omen,
                    omen_div,
                    ("Greater Exalted Orb", 35, orb_div, "exalt_open", "Exalt"),
                )
            {
                moves.push(mv);
            }
        } else if let Some(orb_div) = greater_div
            && let Some(mv) = build_open_exalt_move(
                ctx,
                side,
                omen,
                omen_div,
                ("Greater Exalted Orb", 35, orb_div, "exalt_open", "Exalt"),
            )
        {
            moves.push(mv);
        }

        if perfect_changes
            && let Some(perf_div) = perfect_div
            && let Some(mv) = build_open_exalt_move(
                ctx,
                side,
                omen,
                omen_div,
                ("Perfect Exalted Orb", 50, perf_div, "perfect_exalt_open", "Perf Exalt"),
            )
        {
            moves.push(mv);
        }
    }
    moves
}
