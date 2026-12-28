//! Data-driven Normal and Magic base crafting moves (`Perfect Transmutation`, `Perfect Augmentation`,
//! `Orb of Annulment` + `Perfect Augmentation` stay-Magic reroll, `Greater Essence` Magic->Rare
//! from `poe2db_1_0.json`, and `Perfect Regal Orb`).
//!
//! Zero hardcoded slot/mod lists or essence names: every pool and essence option is derived directly
//! from `poe2db_1_0.json`, live prices, and the learned `LocalFactorModel`.

use super::prices::round_4dp;
use super::rules::slot_num_label;
use super::{CandidateMove, CandidateOutcome, MoveContext, format_top_odds_line, short_mod_snippet};
use crate::craft_advisor::pool_eval::{
    Desecrated, best_drawn, build_scored_pool, evaluate_replacement_move, render_poe2db_midroll_text,
};
use crate::craft_advisor::synth::{remove_mod_and_add, set_item_rarity};
use poe2_craft_solver::estimates::SIDE_BY_WEIGHT;
use std::collections::HashSet;

/// Emit legal, data-driven crafting moves for Normal and Magic items.
pub(super) fn normal_or_magic(ctx: &MoveContext, _warnings: &mut Vec<String>) -> Vec<CandidateMove> {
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
        if let Some(mv) = transmute(ctx) {
            moves.push(mv);
        }
        return moves;
    }

    // 0-mod or 1-mod Magic: offer Perfect/Greater Augmentation on open side(s).
    if parsed.mods.len() < 2
        && let Some(mv) = augment(ctx)
    {
        moves.push(mv);
    }

    // 1-mod or 2-mod Magic with >= 1 unfractured mod: offer Orb of Annulment + Perfect/Greater
    // Augmentation to reroll weak Magic mods while keeping the base Magic (exact poe2db pool!).
    if let Some(mv) = annul_and_augment(ctx) {
        moves.push(mv);
    }

    // Any Magic item: offer the best data-driven Greater Essence (Magic -> Rare, deterministic!)
    // and Perfect Regal Orb (min_ilvl 50, Magic -> Rare).
    moves.extend(best_greater_essence(ctx));
    if let Some(mv) = regal(ctx) {
        moves.push(mv);
    }
    moves
}

fn transmute(ctx: &MoveContext) -> Option<CandidateMove> {
    let (orb_name, min_ilvl) = if ctx.prices.price_div("Perfect Orb of Transmutation").is_some() {
        ("Perfect Orb of Transmutation", 70u8)
    } else if ctx.prices.price_div("Greater Orb of Transmutation").is_some() {
        ("Greater Orb of Transmutation", 44u8)
    } else {
        return None;
    };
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
        &remove_mod_and_add(ctx.item_text, ctx.parsed, None, Some(&best.text), false, false, false),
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
        move_id: "magic_transmute".to_string(),
        short_name: if min_ilvl >= 70 {
            "Perf. Transmute".to_string()
        } else {
            "Gr. Transmute".to_string()
        },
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

fn augment(ctx: &MoveContext) -> Option<CandidateMove> {
    let p_open = ctx.prefixes.count() == 0;
    let s_open = ctx.suffixes.count() == 0;
    if !p_open && !s_open {
        return None;
    }
    let (orb_name, min_ilvl) = if ctx.prices.price_div("Perfect Orb of Augmentation").is_some() {
        ("Perfect Orb of Augmentation", 70u8)
    } else if ctx.prices.price_div("Greater Orb of Augmentation").is_some() {
        ("Greater Orb of Augmentation", 44u8)
    } else {
        return None;
    };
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
            move_id: "magic_augment".to_string(),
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

    let open_side = if p_open { &ctx.prefixes } else { &ctx.suffixes };
    let ev = ctx.draw_one_min_ilvl(open_side.key, min_ilvl, None, false, "Augment")?;
    let slot = open_side.next_slot();
    let mut plan_steps = vec![format!(
        "Apply {orb_name} into open {slot} (min ilvl {min_ilvl} with Family Retention)"
    )];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: "magic_augment".to_string(),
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

/// Evaluate `Orb of Annulment` + `Perfect/Greater Orb of Augmentation` on any uncorrupted Magic
/// item with `>= 1` unfractured modifier (`1P/0S`, `0P/1S`, or `1P/1S`), keeping the base Magic:
/// - `1` unfractured mod: Annul removes it (`100%`) -> `0`-mod Magic (or keeps the 1 fractured
///   mod on 2-mod Magic), then Augment (`min_ilvl 70/44`, Family Retention) rolls a fresh mod.
/// - `2` unfractured mods (`1P/1S`): Annul removes `P1` (`50%`) or `S1` (`50%`) -> `1`-mod Magic,
///   then Augment (`min_ilvl 70/44`, Family Retention) rolls a fresh mod into the newly opened side.
fn annul_and_augment(ctx: &MoveContext) -> Option<CandidateMove> {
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
    let (aug_name, min_ilvl, aug_short) =
        if ctx.prices.price_div("Perfect Orb of Augmentation").is_some() {
            ("Perfect Orb of Augmentation", 70u8, "Perf. Aug")
        } else if ctx.prices.price_div("Greater Orb of Augmentation").is_some() {
            ("Greater Orb of Augmentation", 44u8, "Gr. Aug")
        } else {
            return None;
        };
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
        move_id: "magic_annul_augment".to_string(),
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
        let dedup_key = format!("{}|{}", ess.name.to_ascii_lowercase(), mid_text.to_ascii_lowercase());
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
                    format!("Apply {} to upgrade Magic -> Rare with guaranteed {snippet}", ess.name),
                    "Consumes the 1/1 Crafted mod slot (0% risk to existing Magic mods)".to_string(),
                ],
                top_mod_odds: Vec::new(),
            };
            best = Some((net, mv));
        }
    }
    best.map(|(_, mv)| mv)
}

fn regal(ctx: &MoveContext) -> Option<CandidateMove> {
    let (orb_name, min_ilvl) = if ctx.prices.price_div("Perfect Regal Orb").is_some() {
        ("Perfect Regal Orb", 50u8)
    } else if ctx.prices.price_div("Greater Regal Orb").is_some() {
        ("Greater Regal Orb", 35u8)
    } else {
        return None;
    };
    let cost_div = round_4dp(ctx.prices.price_div(orb_name)?);
    // Evaluate best open side (or combined P+S) and upgrade synthesized text to Rare.
    let mut best_eval = None;
    let mut best_side_label = "P/S";
    for (side, _) in ctx.sides() {
        if side.open_slots() == 0 {
            continue;
        }
        if let Some(ev) = ctx.draw_one_min_ilvl(side.key, min_ilvl, None, false, "Regal")
            && best_eval
                .as_ref()
                .is_none_or(|b: &crate::craft_advisor::pool_eval::ExactPoolEval| ev.local_ev_div > b.local_ev_div)
        {
            best_eval = Some(ev);
            best_side_label = side.letter;
        }
    }
    let mut ev = best_eval?;
    for o in &mut ev.outcomes {
        if let Some(ref txt) = o.synthesized_text {
            o.synthesized_text = Some(set_item_rarity(txt, "Rare"));
        }
    }
    let mut plan_steps = vec![format!(
        "Apply {orb_name} (Magic -> Rare, min ilvl {min_ilvl} with Family Retention)"
    )];
    plan_steps.extend(format_top_odds_line(&ev));
    Some(CandidateMove {
        move_id: "magic_regal".to_string(),
        short_name: if min_ilvl >= 50 {
            "Perf. Regal".to_string()
        } else {
            "Gr. Regal".to_string()
        },
        action_label: format!("{orb_name} (Magic -> Rare, min ilvl {min_ilvl})"),
        badge: "REGAL".to_string(),
        target_slot: format!("{best_side_label}+"),
        target_mod: format!("Magic -> Rare ({} mods)", ev.pool_size),
        cost_div,
        is_zero_risk: true,
        outcomes: ev.outcomes,
        plan_steps,
        top_mod_odds: ev.top_mod_odds,
    })
}
