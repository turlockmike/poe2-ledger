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

use super::prices::round_4dp;
use super::rules::slot_num_label;
use super::{
    CandidateMove, CandidateOutcome, MoveContext, MoveGenMode, format_top_odds_line,
    short_mod_snippet,
};
use crate::craft_advisor::pool_eval::{
    Desecrated, best_drawn, build_scored_pool, evaluate_alchemy_move,
    evaluate_combined_single_draw, evaluate_replacement_move, render_poe2db_midroll_text,
};
use crate::craft_advisor::synth::{remove_mod_and_add, set_item_rarity};
use poe2_craft_solver::estimates::SIDE_BY_WEIGHT;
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

    // 1-mod or 2-mod Magic with >= 1 unfractured mod: offer Dual-Grade Orb of Annulment +
    // Augmentation to reroll weak Magic mods while keeping the base Magic.
    moves.extend(annul_and_augment_grades(ctx, mode));

    // Any Magic item: offer the best data-driven Greater Essence (Magic -> Rare, deterministic!),
    // Dual-Grade Regal (combined P+S pool + optional Coronation Omens), and Patch 0.5/1.0 Alchemy
    // when the Magic item does not hold a strong unfractured keeper.
    moves.extend(best_greater_essence(ctx));
    moves.extend(regal_grades(ctx, mode));
    let has_strong_unfrac_keeper = parsed
        .mods
        .iter()
        .enumerate()
        .any(|(i, m)| !m.fractured && (m.tier == 1 || ctx.mod_factor(i) >= 1.25));
    if !has_strong_unfrac_keeper {
        moves.extend(alchemy_moves(ctx, mode));
    }
    moves
}

fn transmute_grades(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let mut emitted_any = false;

    if ctx.parsed.ilvl >= 70
        && let Some(mv) = transmute_one(ctx, "Perfect Orb of Transmutation", 70, "magic_transmute", "Perf. Transmute")
    {
        moves.push(mv);
        emitted_any = true;
    }
    if ctx.parsed.ilvl >= 44
        && (mode == MoveGenMode::Full || !emitted_any)
        && let Some(mv) = transmute_one(
            ctx,
            "Greater Orb of Transmutation",
            44,
            "magic_transmute_greater",
            "Gr. Transmute",
        )
    {
        moves.push(mv);
        emitted_any = true;
    }
    if !emitted_any
        && ctx.parsed.ilvl < 44
        && let Some(mv) = transmute_one(ctx, "Orb of Transmutation", 0, "magic_transmute", "Transmute")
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
    let mut pool = build_scored_pool(
        ctx.parsed,
        "prefix",
        min_ilvl,
        Desecrated::None,
        None,
        ctx.pdb,
        ctx.model,
        ctx.overrides,
        ctx.root_div,
    );
    pool.extend(build_scored_pool(
        ctx.parsed,
        "suffix",
        min_ilvl,
        Desecrated::None,
        None,
        ctx.pdb,
        ctx.model,
        ctx.overrides,
        ctx.root_div,
    ));
    if pool.is_empty() {
        return None;
    }
    let (dist, _draw) = best_drawn(pool, 1);
    let top_n = dist.len().min(6);
    let top_mod_odds: Vec<_> = dist
        .iter()
        .take(top_n)
        .map(|(m, p)| crate::craft_advisor::pool_eval::ModOddsEntry {
            mod_text: m.text.clone(),
            prob: round_4dp(*p),
            est_value_div: round_4dp(m.est_value_div),
            is_lord: false,
        })
        .collect();
    let (best, best_p) = dist.first()?;
    let mut hit_mass = 0.0f64;
    let mut hit_count = 0usize;
    for (m, p) in &dist {
        if hit_count == 0 || (m.est_value_div >= ctx.root_div * 1.15 && hit_mass + p <= 0.25) {
            hit_mass += p;
            hit_count += 1;
        } else {
            break;
        }
    }
    let hit_p = hit_mass.max(*best_p).clamp(0.0001, 1.0);
    let miss_p = (1.0 - hit_p).max(0.0);
    let hit_text = set_item_rarity(
        &remove_mod_and_add(
            ctx.item_text,
            ctx.parsed,
            None,
            Some(&best.text),
            false,
            false,
            false,
        ),
        "Magic",
    );
    let mut outcomes = vec![CandidateOutcome {
        label: format!("Transmute {}", short_mod_snippet(&best.text)),
        prob: hit_p,
        is_hit: true,
        synthesized_text: Some(hit_text),
        extra_cost_div: 0.0,
        fixed_value_div: None,
        algebra: None,
    }];
    if miss_p > 1e-4
        && let Some((worst, _)) = dist.last()
    {
        let miss_text = set_item_rarity(
            &remove_mod_and_add(
                ctx.item_text,
                ctx.parsed,
                None,
                Some(&worst.text),
                false,
                false,
                false,
            ),
            "Magic",
        );
        outcomes.push(CandidateOutcome {
            label: format!("Miss {}", short_mod_snippet(&worst.text)),
            prob: miss_p,
            is_hit: false,
            synthesized_text: Some(miss_text),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        });
    }
    let top_parts: Vec<String> = top_mod_odds
        .iter()
        .take(4)
        .map(|o| format!("{} ({:.1}%)", short_mod_snippet(&o.mod_text), o.prob * 100.0))
        .collect();
    Some(CandidateMove {
        move_id: move_id.to_string(),
        short_name: short_name.to_string(),
        action_label: format!("{orb_name} (min ilvl {min_ilvl}, Normal -> Magic)"),
        badge: "MAGIC".to_string(),
        target_slot: "P1/S1".to_string(),
        target_mod: format!("Normal -> Magic ({} mods)", dist.len()),
        cost_div,
        is_zero_risk: false,
        outcomes,
        plan_steps: vec![
            format!("Apply {orb_name} (min ilvl {min_ilvl} with Family Retention)"),
            format!(
                "Estimated odds ({} mods; assumes {}): {}",
                dist.len(),
                SIDE_BY_WEIGHT.name,
                top_parts.join(" · ")
            ),
        ],
        top_mod_odds,
    })
}

fn augment_grades(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let mut emitted_any = false;
    if ctx.parsed.ilvl >= 70
        && let Some(mv) = augment_one(ctx, "Perfect Orb of Augmentation", 70, "magic_augment")
    {
        moves.push(mv);
        emitted_any = true;
    }
    if ctx.parsed.ilvl >= 44
        && (mode == MoveGenMode::Full || !emitted_any)
        && let Some(mv) =
            augment_one(ctx, "Greater Orb of Augmentation", 44, "magic_augment_greater")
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
        let mut pool = build_scored_pool(
            ctx.parsed,
            "prefix",
            min_ilvl,
            Desecrated::None,
            None,
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        );
        pool.extend(build_scored_pool(
            ctx.parsed,
            "suffix",
            min_ilvl,
            Desecrated::None,
            None,
            ctx.pdb,
            ctx.model,
            ctx.overrides,
            ctx.root_div,
        ));
        if pool.is_empty() {
            return None;
        }
        let (dist, _draw) = best_drawn(pool, 1);
        let top_n = dist.len().min(6);
        let top_mod_odds: Vec<_> = dist
            .iter()
            .take(top_n)
            .map(|(m, p)| crate::craft_advisor::pool_eval::ModOddsEntry {
                mod_text: m.text.clone(),
                prob: round_4dp(*p),
                est_value_div: round_4dp(m.est_value_div),
                is_lord: false,
            })
            .collect();
        let (best, best_p) = dist.first()?;
        let mut hit_mass = 0.0f64;
        let mut hit_count = 0usize;
        for (m, p) in &dist {
            if hit_count == 0 || (m.est_value_div >= ctx.root_div * 1.15 && hit_mass + p <= 0.25) {
                hit_mass += p;
                hit_count += 1;
            } else {
                break;
            }
        }
        let hit_p = hit_mass.max(*best_p).clamp(0.0001, 1.0);
        let miss_p = (1.0 - hit_p).max(0.0);
        let hit_text = remove_mod_and_add(
            ctx.item_text,
            ctx.parsed,
            None,
            Some(&best.text),
            false,
            false,
            false,
        );
        let mut outcomes = vec![CandidateOutcome {
            label: format!("Augment {}", short_mod_snippet(&best.text)),
            prob: hit_p,
            is_hit: true,
            synthesized_text: Some(hit_text),
            extra_cost_div: 0.0,
            fixed_value_div: None,
            algebra: None,
        }];
        if miss_p > 1e-4
            && let Some((worst, _)) = dist.last()
        {
            let miss_text = remove_mod_and_add(
                ctx.item_text,
                ctx.parsed,
                None,
                Some(&worst.text),
                false,
                false,
                false,
            );
            outcomes.push(CandidateOutcome {
                label: format!("Miss {}", short_mod_snippet(&worst.text)),
                prob: miss_p,
                is_hit: false,
                synthesized_text: Some(miss_text),
                extra_cost_div: 0.0,
                fixed_value_div: None,
                algebra: None,
            });
        }
        let top_parts: Vec<String> = top_mod_odds
            .iter()
            .take(4)
            .map(|o| format!("{} ({:.1}%)", short_mod_snippet(&o.mod_text), o.prob * 100.0))
            .collect();
        return Some(CandidateMove {
            move_id: move_id.to_string(),
            short_name: if min_ilvl >= 70 {
                "Perf. Augment".to_string()
            } else {
                "Gr. Augment".to_string()
            },
            action_label: format!("{orb_name} into open P1/S1 (min ilvl {min_ilvl})"),
            badge: "MAGIC".to_string(),
            target_slot: "P1/S1".to_string(),
            target_mod: format!("0-mod Magic ({} mods)", dist.len()),
            cost_div,
            is_zero_risk: true,
            outcomes,
            plan_steps: vec![
                format!("Apply {orb_name} into open P1/S1 (min ilvl {min_ilvl} with Family Retention)"),
                format!(
                    "Estimated odds ({} mods; assumes {}): {}",
                    dist.len(),
                    SIDE_BY_WEIGHT.name,
                    top_parts.join(" · ")
                ),
            ],
            top_mod_odds,
        });
    }

    let open_side = if p_open {
        &ctx.prefixes
    } else {
        &ctx.suffixes
    };
    let ev = ctx.draw_one_min_ilvl(open_side.key, min_ilvl, None, false, "Augment")?;
    let slot = open_side.next_slot();
    let mut plan_steps = vec![format!(
        "Apply {orb_name} into open {slot} (min ilvl {min_ilvl} with Family Retention)"
    )];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: move_id.to_string(),
        short_name: if min_ilvl >= 70 {
            format!("Perf. Augment {}", open_side.letter)
        } else {
            format!("Gr. Augment {}", open_side.letter)
        },
        action_label: format!("{orb_name} into open {slot} (min ilvl {min_ilvl})"),
        badge: "MAGIC".to_string(),
        target_slot: slot,
        target_mod: format!("Open {} ({} mods)", open_side.title, ev.pool_size),
        cost_div,
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
    })
}

fn annul_and_augment_grades(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
    let mut moves = Vec::new();
    let mut emitted_any = false;
    if ctx.parsed.ilvl >= 70
        && let Some(mv) = annul_and_augment_one(
            ctx,
            "Perfect Orb of Augmentation",
            70,
            "Perf. Aug",
            "magic_annul_augment",
        )
    {
        moves.push(mv);
        emitted_any = true;
    }
    if ctx.parsed.ilvl >= 44
        && (mode == MoveGenMode::Full || !emitted_any)
        && let Some(mv) = annul_and_augment_one(
            ctx,
            "Greater Orb of Augmentation",
            44,
            "Gr. Aug",
            "magic_annul_augment_greater",
        )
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

    let ev = evaluate_replacement_move(
        ctx.parsed,
        ctx.item_text,
        &unfrac,
        min_ilvl,
        "Annul+Aug",
        ctx.pdb,
        ctx.model,
        ctx.overrides,
        ctx.root_div,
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
    })
}

/// Evaluate every priced Greater Essence eligible for `parsed.slot_key` (Magic -> Rare, deterministic
/// `{ Crafted }` mod) using `LocalFactorModel` + `ModelOverridesFile` and emit the highest-net option.
fn best_greater_essence(ctx: &MoveContext) -> Option<CandidateMove> {
    if ctx.is_crafted_full {
        return None;
    }
    let slot_db = ctx.pdb.slot_db(&ctx.parsed.slot_key)?;
    if slot_db.essence.is_empty() {
        return None;
    }
    let held: HashSet<String> = ctx
        .parsed
        .mods
        .iter()
        .filter(|m| !m.family.is_empty())
        .map(|m| m.family.to_ascii_lowercase())
        .collect();
    let ex_per_div = ctx.prices.effective_epd().max(1.0);

    let mut seen: HashSet<String> = HashSet::new();
    let mut best: Option<(f64, CandidateMove)> = None;

    for ess in &slot_db.essence {
        if !ess.name.starts_with("Greater Essence") {
            continue;
        }
        if !ess.family.is_empty() && held.contains(&ess.family.to_ascii_lowercase()) {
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
        if !seen.insert(dedup_key) {
            continue;
        }
        let upgraded_raw = remove_mod_and_add(
            ctx.item_text,
            ctx.parsed,
            None,
            Some(&mid_text),
            true,
            false,
            false,
        );
        let upgraded = set_item_rarity(&upgraded_raw, "Rare");
        let Ok(up_parsed) = poe2_craft_solver::parse_poe2_item(&upgraded, ctx.pdb) else {
            continue;
        };
        let pred = ctx.model.predict_item_local(
            ctx.overrides,
            &up_parsed.slot_key,
            &up_parsed.base_type,
            &upgraded,
            &up_parsed,
            ex_per_div,
        );
        let net = pred.price_div - cost_div;
        let is_better = best.as_ref().is_none_or(|(bn, _)| net > *bn);
        if is_better {
            let snippet = short_mod_snippet(&mid_text);
            let slot_lbl = if ess.side.eq_ignore_ascii_case("prefix") {
                ctx.prefixes.next_slot()
            } else {
                ctx.suffixes.next_slot()
            };
            let mv = CandidateMove {
                move_id: "magic_greater_essence".to_string(),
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
            };
            best = Some((net, mv));
        }
    }
    best.map(|(_, mv)| mv)
}

fn regal_grades(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
    let (rare_max_p, rare_max_s) = ctx.meta.max_ps();
    let allow_p = ctx.prefixes.count() < rare_max_p;
    let allow_s = ctx.suffixes.count() < rare_max_s;
    if !allow_p && !allow_s {
        return Vec::new();
    }

    let mut moves = Vec::new();
    let mut emitted_any = false;
    let mut primary_orb: Option<(&'static str, u8, f64)> = None;

    if ctx.parsed.ilvl >= 50
        && let Some(orb_div) = ctx.prices.price_div("Perfect Regal Orb")
        && let Some(mv) = regal_one(
            ctx,
            "Perfect Regal Orb",
            50,
            orb_div,
            allow_p,
            allow_s,
            None,
            "magic_regal",
            "Perf. Regal",
        )
    {
        moves.push(mv);
        emitted_any = true;
        primary_orb = Some(("Perfect Regal Orb", 50, orb_div));
    }
    if ctx.parsed.ilvl >= 35
        && (mode == MoveGenMode::Full || !emitted_any)
        && let Some(orb_div) = ctx.prices.price_div("Greater Regal Orb")
        && let Some(mv) = regal_one(
            ctx,
            "Greater Regal Orb",
            35,
            orb_div,
            allow_p,
            allow_s,
            None,
            "magic_regal_greater",
            "Gr. Regal",
        )
    {
        moves.push(mv);
        if primary_orb.is_none() {
            primary_orb = Some(("Greater Regal Orb", 35, orb_div));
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
        if let Some(ref txt) = o.synthesized_text {
            o.synthesized_text = Some(set_item_rarity(txt, "Rare"));
        }
    }
    let target_slot = match (allow_p, allow_s) {
        (true, true) => "P/S+".to_string(),
        (true, false) => "P+".to_string(),
        (false, true) => "S+".to_string(),
        (false, false) => return None,
    };
    let action_label = match omen_name {
        Some(om) => format!("{om} + {orb_name} (Magic -> Rare, min ilvl {min_ilvl})"),
        None => format!("{orb_name} (Magic -> Rare, min ilvl {min_ilvl})"),
    };
    let mut plan_steps = vec![match omen_name {
        Some(om) => format!(
            "Activate {om} + apply {orb_name} (Magic -> Rare, min ilvl {min_ilvl} with Family Retention)"
        ),
        None => format!("Apply {orb_name} (Magic -> Rare, min ilvl {min_ilvl} with Family Retention)"),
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
    })
}

/// Patch 0.5/1.0 `Orb of Alchemy` (Normal or Magic without strong unfractured keeper -> 4-mod Rare)
/// plus optional `Omen of Sinistral / Dextral Alchemy` (`price_div` only -> 0 warnings if unpriced).
fn alchemy_moves(ctx: &MoveContext, mode: MoveGenMode) -> Vec<CandidateMove> {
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
        });
    }

    if mode == MoveGenMode::Full {
        for (omen_name, side, move_id, short_name, slot_lbl) in [
            (
                "Omen of Sinistral Alchemy",
                "prefix",
                "magic_alchemy_sinistral",
                "Sinistral Alchemy",
                "3P/1S",
            ),
            (
                "Omen of Dextral Alchemy",
                "suffix",
                "magic_alchemy_dextral",
                "Dextral Alchemy",
                "1P/3S",
            ),
        ] {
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
                action_label: format!("{omen_name} + Orb of Alchemy ({} -> {slot_lbl} Rare)", ctx.parsed.rarity),
                badge: "ALCHEMY".to_string(),
                target_slot: slot_lbl.to_string(),
                target_mod: format!("{slot_lbl} Rare ({} mods)", ev.pool_size),
                cost_div: round_4dp(alch_div + omen_div),
                is_zero_risk: false,
                outcomes: ev.outcomes,
                plan_steps,
                top_mod_odds: ev.top_mod_odds,
            });
        }
    }

    moves
}
