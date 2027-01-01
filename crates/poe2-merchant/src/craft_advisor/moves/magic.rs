//! Data-driven Normal and Magic base crafting moves:
//! - Dual-grade Transmutation (`Greater i44` + `Perfect i70`, `Orb of Transmutation` fallback `< 44`)
//! - Dual-grade Augmentation (`Greater i44` + `Perfect i70`)
//! - Dual-grade Annul + Augmentation (`Greater i44` + `Perfect i70`, stay-Magic reroll)
//! - `Greater Essence` Magic->Rare from `poe2db_1_0.json`
//! - Dual-grade Regal (`Greater i35` + `Perfect i50`) using combined P+S `evaluate_combined_single_draw`
//!   plus optional `Omen of Sinistral / Dextral Coronation`
//! - `Orb of Alchemy` (Patch 0.5/1.0 Normal & Magic -> 4-mod Rare) plus optional
//!   `Omen of Sinistral / Dextral Alchemy`
//!
//! Zero hardcoded slot/mod lists or essence names: every pool and essence option is derived directly
//! from `poe2db_1_0.json`, live prices, and the learned `LocalFactorModel`.

use super::magic_grades::{alchemy_moves, min_ilvl_changes_any_side};
use super::prices::round_4dp;
use super::rules::slot_num_label;
use super::{
    CandidateMove, CandidateOutcome, MoveContext, MoveGenMode, format_top_odds_line,
    short_mod_snippet,
};
use crate::craft_advisor::pool_eval::{
    evaluate_combined_single_draw, evaluate_replacement_move, render_poe2db_midroll_text,
};
use crate::craft_advisor::synth::{
    refresh_local_item_headers, remove_mod_and_add_with_side, set_item_rarity_and_base,
};
use std::collections::HashSet;

/// Emit legal, data-driven crafting moves for Normal and Magic items.
pub(super) fn normal_or_magic_with_mode(
    ctx: &MoveContext,
    mode: MoveGenMode,
    _warnings: &mut Vec<String>,
) -> Vec<CandidateMove> {
    let parsed = ctx.parsed;
    if parsed.corrupted || parsed.rarity.eq_ignore_ascii_case("Unique") || ctx.pdb.is_empty() {
        return Vec::new();
    }
    let is_normal = parsed.rarity.eq_ignore_ascii_case("Normal");
    let is_magic = parsed.rarity.eq_ignore_ascii_case("Magic");
    if !is_normal && !is_magic {
        return Vec::new();
    }

    let mut moves = Vec::new();
    if is_normal {
        moves.extend(transmute_grades(ctx, mode));
        moves.extend(alchemy_moves(ctx, mode));
        return moves;
    }

    // 0-mod or 1-mod Magic: offer Dual-Grade Augmentation on open side(s).
    if parsed.mods.len() < 2 {
        moves.extend(augment_grades(ctx, mode));
    }

    // In `Continuation` mode, put core progression (`Greater Essence`, `Regal`, `Alchemy`) BEFORE
    // expensive `Annul + Augment` resets so Bellman outcome budgets never let 14-outcome `Annul`
    // starve `Regal` on low/mid-value Magic states. Keep legacy order in `Full` mode.
    if mode.is_continuation() {
        moves.extend(greater_essence_moves(ctx, mode));
        moves.extend(regal_grades(ctx, mode));
        moves.extend(alchemy_moves(ctx, mode));
        moves.extend(annul_and_augment_grades(ctx, mode));
    } else {
        moves.extend(annul_and_augment_grades(ctx, mode));
        moves.extend(greater_essence_moves(ctx, mode));
        moves.extend(regal_grades(ctx, mode));
        moves.extend(alchemy_moves(ctx, mode));
    }
    moves
}

fn transmute_grades(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let g_chg = ctx.parsed.ilvl >= 44 && min_ilvl_changes_any_side(ctx.parsed, true, true, 44, ctx.pdb);
    let p_chg = ctx.parsed.ilvl >= 70 && min_ilvl_changes_any_side(ctx.parsed, true, true, 70, ctx.pdb);
    if !g_chg {
        let mut emitted = false;
        if let Some(mv) = transmute_one(ctx, "Orb of Transmutation", 0, "magic_transmute", "Transmute") {
            moves.push(mv);
            emitted = true;
        }
        if !emitted && ctx.parsed.ilvl >= 44
            && let Some(mv) = transmute_one(ctx, "Greater Orb of Transmutation", 44, "magic_transmute_greater", "Gr. Transmute")
        {
            moves.push(mv);
        }
        if p_chg && let Some(mv) = transmute_one(ctx, "Perfect Orb of Transmutation", 70, "magic_transmute_perfect", "Perf. Transmute") {
            moves.push(mv);
        }
        return moves;
    }
    let mut emitted_any = false;
    if p_chg && let Some(mv) = transmute_one(ctx, "Perfect Orb of Transmutation", 70, "magic_transmute", "Perf. Transmute") {
        moves.push(mv);
        emitted_any = true;
    }
    if ctx.parsed.ilvl >= 44 && (mode == MoveGenMode::Full || !emitted_any)
        && let Some(mv) = transmute_one(ctx, "Greater Orb of Transmutation", 44, "magic_transmute_greater", "Gr. Transmute")
    {
        moves.push(mv);
    }
    moves
}

fn transmute_one(
    ctx: &MoveContext,
    orb_name: &str,
    min_ilvl: u8,
    move_id: &str,
    short_name: &str,
) -> Option<CandidateMove> {
    let cost_div = round_4dp(ctx.prices.price_div(orb_name)?);
    let mut ev = evaluate_combined_single_draw(
        ctx.parsed,
        ctx.item_text,
        true,
        true,
        min_ilvl,
        "Transmute",
        ctx.pdb,
        ctx.model,
        ctx.overrides,
        ctx.root_div,
    )?;
    for o in &mut ev.outcomes {
        o.algebra = None;
        if let Some(ref txt) = o.synthesized_text {
            let magic_txt = set_item_rarity_and_base(
                txt,
                "Magic",
                &ctx.parsed.base_type,
            );
            o.synthesized_text = Some(refresh_local_item_headers(&magic_txt, ctx.parsed));
        }
    }
    let mut plan_steps = vec![if min_ilvl > 0 {
        format!("Apply {orb_name} (min ilvl {min_ilvl} with Family Retention)")
    } else {
        format!("Apply {orb_name} (Normal -> Magic)")
    }];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: move_id.to_string(),
        short_name: short_name.to_string(),
        action_label: if min_ilvl > 0 {
            format!("{orb_name} (min ilvl {min_ilvl}, Normal -> Magic)")
        } else {
            format!("{orb_name} (Normal -> Magic)")
        },
        badge: "MAGIC".to_string(),
        target_slot: "P1/S1".to_string(),
        target_mod: format!("Normal -> Magic ({} mods)", ev.pool_size),
        cost_div,
        is_zero_risk: false,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
    })
}

fn augment_grades(ctx: &MoveContext, _mode: MoveGenMode) -> Vec<CandidateMove> {
    let p_open = ctx.prefixes.count() == 0;
    let s_open = ctx.suffixes.count() == 0;
    if !p_open && !s_open {
        return Vec::new();
    }
    let g_chg = ctx.parsed.ilvl >= 44 && min_ilvl_changes_any_side(ctx.parsed, p_open, s_open, 44, ctx.pdb);
    let p_chg = ctx.parsed.ilvl >= 70 && min_ilvl_changes_any_side(ctx.parsed, p_open, s_open, 70, ctx.pdb);
    let mut moves = Vec::new();
    if !g_chg {
        let mut emitted = false;
        if let Some(mv) = augment_one(ctx, "Orb of Augmentation", 0, "magic_augment") {
            moves.push(mv);
            emitted = true;
        }
        if !emitted && ctx.parsed.ilvl >= 44
            && let Some(mv) = augment_one(ctx, "Greater Orb of Augmentation", 44, "magic_augment_greater")
        {
            moves.push(mv);
        }
        if p_chg && let Some(mv) = augment_one(ctx, "Perfect Orb of Augmentation", 70, "magic_augment_perfect") {
            moves.push(mv);
        }
        return moves;
    }
    if p_chg && let Some(mv) = augment_one(ctx, "Perfect Orb of Augmentation", 70, "magic_augment") {
        moves.push(mv);
    }
    if ctx.parsed.ilvl >= 44
        && let Some(mv) = augment_one(ctx, "Greater Orb of Augmentation", 44, "magic_augment_greater")
    {
        moves.push(mv);
    }
    moves
}

fn augment_one(
    ctx: &MoveContext,
    orb_name: &str,
    min_ilvl: u8,
    move_id: &str,
) -> Option<CandidateMove> {
    let p_open = ctx.prefixes.count() == 0;
    let s_open = ctx.suffixes.count() == 0;
    if !p_open && !s_open {
        return None;
    }
    let cost_div = round_4dp(ctx.prices.price_div(orb_name)?);

    // 0-mod Magic (e.g. immediately after Annul on 1-mod Magic): both sides open -> combined pool.
    if p_open && s_open {
        let ev = evaluate_combined_single_draw(
            ctx.parsed,
            ctx.item_text,
            true,
            true,
            min_ilvl,
            "Augment",
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        )?;
        let mut plan_steps = vec![if min_ilvl > 0 {
            format!("Apply {orb_name} into open P1/S1 (min ilvl {min_ilvl} with Family Retention)")
        } else {
            format!("Apply {orb_name} into open P1/S1")
        }];
        plan_steps.extend(format_top_odds_line(&ev));
        return Some(CandidateMove {
            move_id: move_id.to_string(),
            short_name: if min_ilvl >= 70 { "Perf. Augment" } else if min_ilvl >= 44 { "Gr. Augment" } else { "Augment" }.to_string(),
            action_label: if min_ilvl > 0 {
                format!("{orb_name} into open P1/S1 (min ilvl {min_ilvl})")
            } else {
                format!("{orb_name} into open P1/S1")
            },
            badge: "MAGIC".to_string(),
            target_slot: "P1/S1".to_string(),
            target_mod: format!("0-mod Magic ({} mods)", ev.pool_size),
            cost_div,
            is_zero_risk: true,
            outcomes: ev.outcomes,
            plan_steps,
            top_mod_odds: ev.top_mod_odds,
            ..Default::default()
        });
    }

    let open_side = if p_open {
        &ctx.prefixes
    } else {
        &ctx.suffixes
    };
    let ev = ctx.draw_one_min_ilvl(open_side.key, min_ilvl, None, false, "Augment")?;
    let slot = open_side.next_slot();
    let mut plan_steps = vec![if min_ilvl > 0 {
        format!("Apply {orb_name} into open {slot} (min ilvl {min_ilvl} with Family Retention)")
    } else {
        format!("Apply {orb_name} into open {slot}")
    }];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: move_id.to_string(),
        short_name: if min_ilvl >= 70 {
            format!("Perf. Augment {}", open_side.letter)
        } else if min_ilvl >= 44 {
            format!("Gr. Augment {}", open_side.letter)
        } else {
            format!("Augment {}", open_side.letter)
        },
        action_label: if min_ilvl > 0 {
            format!("{orb_name} into open {slot} (min ilvl {min_ilvl})")
        } else {
            format!("{orb_name} into open {slot}")
        },
        badge: "MAGIC".to_string(),
        target_slot: slot,
        target_mod: format!("Open {} ({} mods)", open_side.title, ev.pool_size),
        cost_div,
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
    })
}

fn annul_and_augment_grades(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let g_chg = ctx.parsed.ilvl >= 44 && min_ilvl_changes_any_side(ctx.parsed, true, true, 44, ctx.pdb);
    let p_chg = ctx.parsed.ilvl >= 70 && min_ilvl_changes_any_side(ctx.parsed, true, true, 70, ctx.pdb);
    if !g_chg {
        let mut emitted = false;
        if let Some(mv) = annul_and_augment_one(ctx, "Orb of Augmentation", 0, "Aug", "magic_annul_augment") {
            moves.push(mv);
            emitted = true;
        }
        if !emitted && ctx.parsed.ilvl >= 44
            && let Some(mv) = annul_and_augment_one(ctx, "Greater Orb of Augmentation", 44, "Gr. Aug", "magic_annul_augment_greater")
        {
            moves.push(mv);
        }
        if p_chg && let Some(mv) = annul_and_augment_one(ctx, "Perfect Orb of Augmentation", 70, "Perf. Aug", "magic_annul_augment_perfect") {
            moves.push(mv);
        }
        return moves;
    }
    let mut emitted_any = false;
    if p_chg && let Some(mv) = annul_and_augment_one(ctx, "Perfect Orb of Augmentation", 70, "Perf. Aug", "magic_annul_augment") {
        moves.push(mv);
        emitted_any = true;
    }
    if ctx.parsed.ilvl >= 44 && (mode == MoveGenMode::Full || !emitted_any)
        && let Some(mv) = annul_and_augment_one(ctx, "Greater Orb of Augmentation", 44, "Gr. Aug", "magic_annul_augment_greater")
    {
        moves.push(mv);
    }
    moves
}

/// Evaluate `Orb of Annulment` + `Perfect/Greater Orb of Augmentation` on any uncorrupted Magic
/// item with `>= 1` unfractured modifier (`1P/0S`, `0P/1S`, or `1P/1S`), keeping the base Magic.
fn annul_and_augment_one(
    ctx: &MoveContext,
    aug_name: &str,
    min_ilvl: u8,
    aug_short: &str,
    move_id: &str,
) -> Option<CandidateMove> {
    let unfrac: Vec<(usize, f64)> = ctx
        .parsed
        .mods
        .iter()
        .enumerate()
        .filter(|(_, m)| !m.fractured)
        .map(|(i, _)| (i, ctx.mod_factor(i)))
        .collect();
    if unfrac.is_empty() {
        return None;
    }
    let annul_div = ctx.prices.price_div("Orb of Annulment")?;
    let aug_div = ctx.prices.price_div(aug_name)?;
    let cost_div = round_4dp(annul_div + aug_div);
    let nb_floor = ctx.pricing.is_normal_base_floor().then_some(ctx.pricing.fair_div);
    if crate::craft_advisor::outcome_pricing::is_dominated_normal_base_annul_aug(ctx.parsed, nb_floor, cost_div, min_ilvl, ctx.prices) {
        return None;
    }

    let ev = evaluate_replacement_move(
        ctx.parsed, ctx.item_text, &unfrac, min_ilvl, "Annul+Aug", ctx.pdb, ctx.model, ctx.overrides, ctx.root_div,
    )?;

    let (target_slot, target_mod, action_label, annul_step, aug_step) = if unfrac.len() == 1 {
        let idx = unfrac[0].0;
        let slot = slot_num_label(ctx.parsed, idx);
        let snippet = short_mod_snippet(&ctx.parsed.mods[idx].text);
        let annul_step = if ctx.parsed.mods.len() >= 2 {
            format!(
                "Apply Orb of Annulment (100% removes unfractured {slot}: {snippet}, 0% risk to Fractured mod)"
            )
        } else {
            format!("Apply Orb of Annulment (100% removes {slot}: {snippet} -> 0-mod Magic)")
        };
        let aug_step =
            format!("Apply {aug_name} (min ilvl {min_ilvl} with Family Retention, stays Magic)");
        (
            slot.clone(),
            format!("Reroll {snippet} ({} mods)", ev.pool_size),
            format!("Orb of Annulment + {aug_name} (reroll {slot}, stays Magic, min ilvl {min_ilvl})"),
            annul_step,
            aug_step,
        )
    } else {
        (
            "P1/S1".to_string(),
            format!("50/50 Annul + {aug_short} ({} mods)", ev.pool_size),
            format!("Orb of Annulment + {aug_name} (50/50 P1/S1, stays Magic, min ilvl {min_ilvl})"),
            "Apply Orb of Annulment (50% removes P1 / 50% removes S1, stays Magic)".to_string(),
            format!(
                "Apply {aug_name} into newly opened side (min ilvl {min_ilvl} with Family Retention)"
            ),
        )
    };

    let mut plan_steps = vec![annul_step, aug_step];
    plan_steps.extend(format_top_odds_line(&ev));

    Some(CandidateMove {
        move_id: move_id.to_string(),
        short_name: format!("Annul + {aug_short}"),
        action_label,
        badge: "ANNUL".to_string(),
        target_slot,
        target_mod,
        cost_div,
        is_zero_risk: false,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
    })
}

fn greater_essence_slug(name: &str) -> String {
    let trimmed = name
        .strip_prefix("Greater Essence of the ")
        .or_else(|| name.strip_prefix("Greater Essence of "))
        .unwrap_or(name)
        .trim();
    let mut out = String::with_capacity(trimmed.len());
    let mut last_us = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_us = false;
        } else if !last_us && !out.is_empty() {
            out.push('_');
            last_us = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "other".to_string()
    } else {
        out
    }
}

/// Enumerate all legal, priced Greater Essences eligible for `parsed.slot_key` (Magic -> Rare,
/// deterministic `{ Crafted }` mod), deduplicate distinct mod families, rank purely by data-driven
/// 1-step net EV (`LocalFactorModel` + `ModelOverridesFile` minus live essence cost), and emit the
/// top-K distinct options (`6` in `Full`, `4` in `Continuation`) with unique `move_id`s so Bellman
/// Policy Iteration evaluates downstream continuations on ALL of them (not just the 1-step winner!).
fn greater_essence_moves(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
    const MAX_GREATER_ESSENCES_FULL: usize = 6;
    const MAX_GREATER_ESSENCES_CONT: usize = 4;

    if ctx.is_crafted_full {
        return Vec::new();
    }
    let Some(slot_db) = ctx.pdb.slot_db(&ctx.parsed.slot_key) else {
        return Vec::new();
    };
    if slot_db.essence.is_empty() {
        return Vec::new();
    }
    let (rare_max_p, rare_max_s) = ctx.meta.max_ps();
    let held: Vec<String> = ctx
        .parsed
        .mods
        .iter()
        .filter(|m| !m.family.is_empty())
        .map(|m| m.family.clone())
        .collect();
    let ex_per_div = ctx.prices.effective_epd().max(1.0);

    let mut seen_exact: HashSet<String> = HashSet::new();
    let mut best_by_family: std::collections::HashMap<String, (f64, String, CandidateMove)> =
        std::collections::HashMap::new();

    for ess in &slot_db.essence {
        if !ess.name.starts_with("Greater Essence") {
            continue;
        }
        let is_prefix = ess.side.eq_ignore_ascii_case("prefix");
        let is_suffix = ess.side.eq_ignore_ascii_case("suffix");
        if (!is_prefix && !is_suffix)
            || (is_prefix && ctx.prefixes.count() >= rare_max_p)
            || (is_suffix && ctx.suffixes.count() >= rare_max_s)
        {
            continue;
        }
        if !ess.family.is_empty()
            && held
                .iter()
                .any(|h| poe2_craft_solver::shares_group(h, &ess.family))
        {
            continue;
        }
        let Some(cost_div) = ctx.prices.price_div(&ess.name) else {
            continue;
        };
        let mid_text = render_poe2db_midroll_text(&ess.text);
        if mid_text.is_empty() {
            continue;
        }
        let dedup_key = format!(
            "{}|{}",
            ess.name.to_ascii_lowercase(),
            mid_text.to_ascii_lowercase()
        );
        if !seen_exact.insert(dedup_key) {
            continue;
        }
        let upgraded_raw = remove_mod_and_add_with_side(
            ctx.item_text,
            ctx.parsed,
            None,
            Some(&mid_text),
            Some(&ess.side),
            true,
            false,
            false,
        );
        let upgraded = set_item_rarity_and_base(&upgraded_raw, "Rare", &ctx.parsed.base_type);
        let Ok(up_parsed) = poe2_craft_solver::parse_poe2_item(&upgraded, ctx.pdb) else {
            continue;
        };
        let pred_div = ctx.model.predict_item_local_scalar(
            ctx.overrides,
            &up_parsed.slot_key,
            &up_parsed.base_type,
            &upgraded,
            &up_parsed,
            ex_per_div,
        );
        let net = pred_div - cost_div;
        let fam_key = if !ess.family.is_empty() {
            format!(
                "{}|{}",
                ess.side.to_ascii_lowercase(),
                ess.family.to_ascii_lowercase()
            )
        } else {
            format!(
                "{}|{}",
                ess.side.to_ascii_lowercase(),
                ess.name.to_ascii_lowercase()
            )
        };
        let replace = best_by_family
            .get(&fam_key)
            .is_none_or(|(bn, prev_name, _)| {
                net > *bn + 1e-9 || ((net - *bn).abs() <= 1e-9 && ess.name < *prev_name)
            });
        if replace {
            let snippet = short_mod_snippet(&mid_text);
            let slot_lbl = if is_prefix {
                ctx.prefixes.next_slot()
            } else {
                ctx.suffixes.next_slot()
            };
            let slug = greater_essence_slug(&ess.name);
            let mv = CandidateMove {
                move_id: format!("magic_greater_essence_{slug}"),
                short_name: ess.name.replace("Greater Essence of ", "Gr. "),
                action_label: format!("{} -> guaranteed {} (Magic -> Rare)", ess.name, snippet),
                badge: "ESSENCE".to_string(),
                target_slot: slot_lbl,
                target_mod: snippet.clone(),
                cost_div: round_4dp(cost_div),
                is_zero_risk: true,
                outcomes: vec![CandidateOutcome::certain(
                    format!("Guaranteed {snippet} (Magic -> Rare)"),
                    Some(upgraded),
                )],
                plan_steps: vec![
                    format!(
                        "Apply {} to upgrade Magic -> Rare with guaranteed {snippet}",
                        ess.name
                    ),
                    "Consumes the 1/1 Crafted mod slot (0% risk to existing Magic mods)".to_string(),
                ],
                top_mod_odds: Vec::new(),
                ..Default::default()
            };
            best_by_family.insert(fam_key, (net, ess.name.clone(), mv));
        }
    }

    let mut ranked: Vec<(f64, String, CandidateMove)> = best_by_family.into_values().collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let limit = if mode == MoveGenMode::Full {
        MAX_GREATER_ESSENCES_FULL
    } else {
        MAX_GREATER_ESSENCES_CONT
    };
    ranked.truncate(limit);
    ranked.into_iter().map(|(_, _, mv)| mv).collect()
}

fn regal_grades(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
    let (rare_max_p, rare_max_s) = ctx.meta.max_ps();
    let allow_p = ctx.prefixes.count() < rare_max_p;
    let allow_s = ctx.suffixes.count() < rare_max_s;
    if !allow_p && !allow_s {
        return Vec::new();
    }

    let g_chg = ctx.parsed.ilvl >= 35 && min_ilvl_changes_any_side(ctx.parsed, allow_p, allow_s, 35, ctx.pdb);
    let p_chg = ctx.parsed.ilvl >= 50 && min_ilvl_changes_any_side(ctx.parsed, allow_p, allow_s, 50, ctx.pdb);
    let mut moves = Vec::new();
    let mut primary_orb: Option<(&'static str, u8, f64)> = None;

    if !g_chg {
        if let Some(orb_div) = ctx.prices.price_div("Regal Orb")
            && let Some(mv) = regal_one(ctx, "Regal Orb", 0, orb_div, allow_p, allow_s, None, "magic_regal", "Regal")
        {
            moves.push(mv);
            primary_orb = Some(("Regal Orb", 0, orb_div));
        }
        if primary_orb.is_none() && ctx.parsed.ilvl >= 35
            && let Some(orb_div) = ctx.prices.price_div("Greater Regal Orb")
            && let Some(mv) = regal_one(ctx, "Greater Regal Orb", 35, orb_div, allow_p, allow_s, None, "magic_regal_greater", "Gr. Regal")
        {
            moves.push(mv);
            primary_orb = Some(("Greater Regal Orb", 35, orb_div));
        }
        if p_chg && let Some(orb_div) = ctx.prices.price_div("Perfect Regal Orb")
            && let Some(mv) = regal_one(ctx, "Perfect Regal Orb", 50, orb_div, allow_p, allow_s, None, "magic_regal_perfect", "Perf. Regal")
        {
            moves.push(mv);
        }
    } else {
        if p_chg && let Some(orb_div) = ctx.prices.price_div("Perfect Regal Orb")
            && let Some(mv) = regal_one(ctx, "Perfect Regal Orb", 50, orb_div, allow_p, allow_s, None, "magic_regal", "Perf. Regal")
        {
            moves.push(mv);
            primary_orb = Some(("Perfect Regal Orb", 50, orb_div));
        }
        if ctx.parsed.ilvl >= 35 && let Some(orb_div) = ctx.prices.price_div("Greater Regal Orb")
            && let Some(mv) = regal_one(ctx, "Greater Regal Orb", 35, orb_div, allow_p, allow_s, None, "magic_regal_greater", "Gr. Regal")
        {
            moves.push(mv);
            if primary_orb.is_none() {
                primary_orb = Some(("Greater Regal Orb", 35, orb_div));
            }
        }
    }

    // Optional drop-disabled 0.3 Coronation Omens (`price_div` only -> 0 warnings if unpriced).
    if mode == MoveGenMode::Full
        && let Some((orb_name, min_ilvl, orb_div)) = primary_orb
    {
        if allow_p
            && allow_s
            && let Some(omen_div) = ctx.prices.price_div("Omen of Sinistral Coronation")
            && let Some(mv) = regal_one(
                ctx,
                orb_name,
                min_ilvl,
                orb_div + omen_div,
                true,
                false,
                Some("Omen of Sinistral Coronation"),
                "magic_regal_sinistral",
                "Sinistral Coronation + Regal",
            )
        {
            moves.push(mv);
        }
        if allow_p
            && allow_s
            && let Some(omen_div) = ctx.prices.price_div("Omen of Dextral Coronation")
            && let Some(mv) = regal_one(
                ctx,
                orb_name,
                min_ilvl,
                orb_div + omen_div,
                false,
                true,
                Some("Omen of Dextral Coronation"),
                "magic_regal_dextral",
                "Dextral Coronation + Regal",
            )
        {
            moves.push(mv);
        }
    }

    moves
}

#[allow(clippy::too_many_arguments)]
fn regal_one(
    ctx: &MoveContext,
    orb_name: &str,
    min_ilvl: u8,
    total_cost_div: f64,
    allow_p: bool,
    allow_s: bool,
    omen_name: Option<&str>,
    move_id: &str,
    short_name: &str,
) -> Option<CandidateMove> {
    let mut ev = evaluate_combined_single_draw(
        ctx.parsed,
        ctx.item_text,
        allow_p,
        allow_s,
        min_ilvl,
        "Regal",
        ctx.pdb,
        ctx.model,
        ctx.overrides,
        ctx.root_div,
    )?;
    for o in &mut ev.outcomes {
        o.algebra = None;
        if let Some(ref txt) = o.synthesized_text {
            o.synthesized_text = Some(set_item_rarity_and_base(
                txt,
                "Rare",
                &ctx.parsed.base_type,
            ));
        }
    }
    let target_slot = match (allow_p, allow_s) {
        (true, true) => "P/S+".to_string(),
        (true, false) => "P+".to_string(),
        (false, true) => "S+".to_string(),
        (false, false) => return None,
    };
    let ilvl_note = if min_ilvl > 0 { format!(", min ilvl {min_ilvl}") } else { String::new() };
    let action_label = match omen_name {
        Some(om) => format!("{om} + {orb_name} (Magic -> Rare{ilvl_note})"),
        None => format!("{orb_name} (Magic -> Rare{ilvl_note})"),
    };
    let mut plan_steps = vec![match (omen_name, min_ilvl > 0) {
        (Some(om), true) => format!("Activate {om} + apply {orb_name} (Magic -> Rare, min ilvl {min_ilvl} with Family Retention)"),
        (Some(om), false) => format!("Activate {om} + apply {orb_name} (Magic -> Rare)"),
        (None, true) => format!("Apply {orb_name} (Magic -> Rare, min ilvl {min_ilvl} with Family Retention)"),
        (None, false) => format!("Apply {orb_name} (Magic -> Rare)"),
    }];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: move_id.to_string(),
        short_name: short_name.to_string(),
        action_label,
        badge: "REGAL".to_string(),
        target_slot,
        target_mod: format!("Magic -> Rare ({} mods)", ev.pool_size),
        cost_div: round_4dp(total_cost_div),
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
        ..Default::default()
    })
}
